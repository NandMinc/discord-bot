//! Finding songs: YouTube through the `yt-dlp` program, Spotify through its public embed page (no account or key;
//! Spotify's API needs a Premium owner). Nobody is ever signed in to either.

use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tokio::process::Command;
use tokio::sync::Semaphore;

use super::{Hit, MAX_PER_LINK, Request, Song, Source, Track, best_match, is_asked, is_same, names};

/// How long one `yt-dlp` run may take.
const TIMEOUT: Duration = Duration::from_secs(45);
/// The longest wait for YouTube to make a song available.
const MAX_WAIT: u64 = 30;
/// The only environment variables `yt-dlp` gets: never the bot's token or keys. CI reads this list and checks that
/// `yt-dlp` can work with nothing else (test.yml).
const PASSED_ON: [&str; 15] = [
    "PATH",
    "PYTHONPATH",
    "DENO_DIR",
    "DENO_NO_UPDATE_CHECK",
    "LANG",
    "SSL_CERT_FILE", // where the image keeps its certificates: without it every connection fails
    "SSL_CERT_DIR",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
];
/// Opus first (Discord's own format), then AAC. A plain download only: not live streams.
const FORMAT: &str = "bestaudio[protocol=https][acodec=opus]/bestaudio[protocol=https][ext=m4a]";

/// What a `/play` found.
#[derive(Debug)]
pub struct Found {
    pub songs: Vec<Song>,
    /// The album's or playlist's name.
    pub name: Option<String>,
}

/// Where to download one song's sound.
#[derive(Debug, Clone)]
pub struct Audio {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub size: Option<u64>,
    /// How much to turn it up, in dB, to be about as loud as other songs (`loudness.rs`).
    pub gain: f64,
}

pub struct Lookup {
    /// The `yt-dlp` command and its first arguments (`YTDLP`).
    program: Vec<String>,
    http: reqwest::Client,
    /// Two at once at most: each run takes a lot of memory for a small container.
    slots: Semaphore,
}

impl Lookup {
    pub fn new(program: Vec<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("HTTP client");
        Self {
            program,
            http,
            slots: Semaphore::new(2),
        }
    }

    /// The songs a request means. `Err` is the reply.
    pub async fn find(&self, request: &Request) -> Result<Found, String> {
        let found = match request {
            Request::Video(id) => Found {
                songs: vec![self.video(id).await?.song],
                name: None,
            },
            Request::Song(title) => {
                let song = match self.song_id(title).await {
                    Some(id) => self.video(&id).await.ok().map(|track| track.song),
                    None => None,
                };
                let songs = match song {
                    Some(song) => vec![song],
                    None => self.search(title).await?.into_iter().take(1).map(from_hit).collect(),
                };
                Found { songs, name: None }
            }
            Request::Search(text) => {
                let (hits, id) = tokio::join!(self.search(text), self.song_id(text));
                let top = hits.as_ref().ok().and_then(|hits| hits.first());
                let track = match id {
                    Some(id) => self.video(&id).await.ok(),
                    None => None,
                };
                let songs = match track.filter(|track| is_asked(track, text, top)) {
                    Some(track) => vec![track.song],
                    None => hits?.into_iter().take(1).map(from_hit).collect(),
                };
                Found { songs, name: None }
            }
            Request::Playlist(id) => {
                let last = MAX_PER_LINK.to_string();
                let url = format!("https://www.youtube.com/playlist?list={id}");
                let json = self.ytdlp(&["--flat-playlist", "--playlist-end", &last], &url).await?;
                Found {
                    songs: hits(&json).into_iter().map(from_hit).collect(),
                    name: text(&json["title"]),
                }
            }
            Request::Spotify { kind, id } => self.spotify(kind, id).await?,
        };
        if found.songs.is_empty() {
            return Err("I couldn't find any songs there.".into());
        }
        Ok(found)
    }

    /// Where to get a song's sound (YouTube's addresses expire after some hours). It can be downloaded at once: this
    /// waits the few seconds YouTube may ask for first.
    pub async fn audio(&self, song: &Song) -> Result<Audio, String> {
        let json = match &song.source {
            Source::Video(id) => self.sound(id).await?,
            Source::Match => match self.album_version(song).await {
                Some(json) => json,
                None => {
                    let hits = self.search(&song.search_text()).await?;
                    let best = best_match(&hits, song.secs).ok_or("It isn't on YouTube.")?;
                    self.sound(&best.id).await?
                }
            },
        };
        let audio = audio(&json).ok_or("YouTube gave no sound for it.")?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        tokio::time::sleep(wait(&json, now)).await;
        Ok(audio)
    }

    async fn sound(&self, id: &str) -> Result<Value, String> {
        self.ytdlp(&["--no-playlist", "-f", FORMAT], &watch(id)).await
    }

    /// The sound of a Spotify song's album version, if YouTube Music's first answer is that very song.
    async fn album_version(&self, song: &Song) -> Option<Value> {
        let id = self.song_id(&song.search_text()).await?;
        let json = self.sound(&id).await.ok()?;
        is_same(&track(&json)?, song).then_some(json)
    }

    /// One video, with its artist where YouTube Music knows it.
    async fn video(&self, id: &str) -> Result<Track, String> {
        let json = self.ytdlp(&["--no-playlist"], &watch(id)).await?;
        track(&json).ok_or_else(|| "I can't play that one (is it a live stream?).".into())
    }

    /// The song YouTube Music finds for a title. `None` on any trouble: plain YouTube is there too.
    async fn song_id(&self, title: &str) -> Option<String> {
        let mut url = reqwest::Url::parse("https://music.youtube.com/search").ok()?;
        url.query_pairs_mut().append_pair("q", title);
        url.set_fragment(Some("songs"));
        let args = ["--flat-playlist", "--playlist-end", "1"];
        let json = self.ytdlp(&args, url.as_str()).await.ok()?;
        Some(hits(&json).into_iter().next()?.id)
    }

    async fn search(&self, words: &str) -> Result<Vec<Hit>, String> {
        let json = self.ytdlp(&["--flat-playlist"], &format!("ytsearch5:{words}")).await?;
        Ok(hits(&json))
    }

    /// Runs `yt-dlp` on one target and returns its JSON. `Err` is safe to show; the full error is logged.
    async fn ytdlp(&self, args: &[&str], target: &str) -> Result<Value, String> {
        let _slot = self.slots.acquire().await.map_err(|e| e.to_string())?;
        let (program, first) = self.program.split_first().ok_or("yt-dlp isn't set up.")?;
        let run = Command::new(program)
            .args(first)
            .args(["--ignore-config", "--no-warnings", "--no-progress", "-J"])
            .args(args)
            .args(["--", target]) // after --, nothing is read as an option
            .env_clear()
            .envs(
                PASSED_ON
                    .iter()
                    .filter_map(|name| Some((name, std::env::var_os(name)?))),
            )
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = match tokio::time::timeout(TIMEOUT, run).await {
            Err(_) => return Err("YouTube took too long to answer.".into()),
            Ok(Err(e)) => {
                eprintln!("music: couldn't run yt-dlp: {e}");
                return Err("Music isn't set up on this bot: it needs yt-dlp.".into());
            }
            Ok(Ok(output)) => output,
        };
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            eprintln!("music: yt-dlp on {target}: {}", error.trim());
            return Err(explain(&error).into());
        }
        serde_json::from_slice(&output.stdout).map_err(|e| {
            eprintln!("music: yt-dlp's answer on {target}: {e}");
            "YouTube's answer made no sense.".into()
        })
    }

    async fn spotify(&self, kind: &str, id: &str) -> Result<Found, String> {
        let page = async {
            let url = format!("https://open.spotify.com/embed/{kind}/{id}");
            self.http.get(url).send().await?.error_for_status()?.text().await
        };
        let page = page.await.map_err(|e| {
            eprintln!("music: Spotify: {e}");
            "Spotify didn't answer.".to_owned()
        })?;
        embed(&page).ok_or_else(|| "I can't read that on Spotify. Is it private, or deleted?".into())
    }
}

fn watch(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// A non-empty string, its odd spaces made plain (Spotify puts non-breaking ones between artists).
fn text(value: &Value) -> Option<String> {
    let text = value.as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

fn from_hit(hit: Hit) -> Song {
    let (title, artist) = names(&hit.title, hit.channel.as_deref());
    Song {
        title,
        artist,
        secs: hit.secs,
        source: Source::Video(hit.id),
    }
}

/// A video looked up by itself. Where YouTube Music knows it as a song, it says who it's by.
fn track(json: &Value) -> Option<Track> {
    let mut song = from_hit(hit(json)?);
    let artists = json["artists"].as_array().map_or(&[][..], Vec::as_slice);
    let artists = artists.iter().filter_map(text).collect::<Vec<_>>().join(", ");
    if !artists.is_empty() {
        song.title = text(&json["track"]).unwrap_or(song.title);
        song.artist = Some(artists);
    }
    let album = text(&json["album"]);
    Some(Track { song, album })
}

/// The videos in a search or playlist. Live streams, channels and deleted videos are left out.
fn hits(json: &Value) -> Vec<Hit> {
    let entries = json["entries"].as_array().map_or(&[][..], Vec::as_slice);
    entries.iter().filter_map(hit).collect()
}

fn hit(entry: &Value) -> Option<Hit> {
    let id = entry["id"].as_str().filter(|id| id.len() == 11)?;
    if matches!(entry["live_status"].as_str(), Some("is_live" | "is_upcoming")) {
        return None;
    }
    let title = text(&entry["title"])?;
    if title == "[Private video]" || title == "[Deleted video]" {
        return None;
    }
    Some(Hit {
        id: id.into(),
        title,
        channel: text(&entry["channel"]),
        secs: entry["duration"].as_f64().map(|s| s as u64),
    })
}

fn audio(json: &Value) -> Option<Audio> {
    let headers = json["http_headers"].as_object();
    Some(Audio {
        url: json["url"].as_str()?.into(),
        headers: headers
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect(),
        size: json["filesize"].as_u64(),
        gain: 0.0, // not measured yet
    })
}

/// How long until YouTube hands over the sound, `now` in Unix seconds. Music videos are refused (403) for the
/// length of an ad, about 5 s after the lookup; `yt-dlp` says until when.
fn wait(json: &Value, now: u64) -> Duration {
    // One more second, since both times are cut to whole seconds.
    let until = json["available_at"].as_f64().map_or(0, |at| at as u64 + 1);
    Duration::from_secs(until.saturating_sub(now).min(MAX_WAIT))
}

/// `yt-dlp`'s error in plain words.
fn explain(error: &str) -> &'static str {
    let error = error.to_lowercase();
    if error.contains("not a bot") {
        "YouTube is blocking the bot right now."
    } else if error.contains("confirm your age") || error.contains("age-restricted") {
        "YouTube wants a signed-in adult for that one."
    } else if error.contains("private") {
        "That's private on YouTube."
    } else if error.contains("unavailable") || error.contains("not available") || error.contains("does not exist") {
        "That isn't available on YouTube here."
    } else if error.contains("live event") || error.contains("requested format") {
        "I can't play live streams."
    } else {
        "YouTube wouldn't give me that one."
    }
}

/// The songs on a Spotify embed page, from the JSON the page carries for its own script.
fn embed(page: &str) -> Option<Found> {
    let (_, rest) = page.split_once("id=\"__NEXT_DATA__\"")?;
    let (_, rest) = rest.split_once('>')?;
    let (json, _) = rest.split_once("</script>")?;
    let json: Value = serde_json::from_str(json).ok()?;
    let entity = json.pointer("/props/pageProps/state/data/entity")?;

    let secs = |v: &Value| v["duration"].as_u64().filter(|ms| *ms > 0).map(|ms| ms / 1000);
    if let Some(list) = entity["trackList"].as_array() {
        let songs = list.iter().take(MAX_PER_LINK).filter_map(|track| {
            Some(Song {
                title: text(&track["title"])?,
                artist: text(&track["subtitle"]),
                secs: secs(track),
                source: Source::Match,
            })
        });
        return Some(Found {
            songs: songs.collect(),
            name: text(&entity["name"]),
        });
    }
    let artists = entity["artists"].as_array().map_or(&[][..], Vec::as_slice);
    let artists: Vec<String> = artists.iter().filter_map(|a| text(&a["name"])).collect();
    Some(Found {
        songs: vec![Song {
            title: text(&entity["name"])?,
            artist: (!artists.is_empty()).then(|| artists.join(", ")),
            secs: secs(entity),
            source: Source::Match,
        }],
        name: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(entity: Value) -> String {
        let data = json!({"props": {"pageProps": {"state": {"data": {"entity": entity}}}}});
        format!(r#"<html><script id="__NEXT_DATA__" type="application/json">{data}</script></html>"#)
    }

    #[test]
    fn reads_a_spotify_song() {
        let found = embed(&page(json!({
            "type": "track", "name": "Under Pressure", "duration": 248440,
            "artists": [{"name": "Queen"}, {"name": "David Bowie"}]
        })))
        .unwrap();
        assert_eq!(found.name, None);
        assert_eq!(found.songs[0].search_text(), "Queen, David Bowie - Under Pressure");
        assert_eq!(found.songs[0].secs, Some(248));
    }

    #[test]
    fn reads_a_spotify_album() {
        let found = embed(&page(json!({
            "type": "album", "name": "Global Warming", "duration": 0,
            "trackList": [
                {"title": "Global Warming", "subtitle": "Pitbull,\u{a0}Sensato", "duration": 85400},
                {"title": "", "subtitle": "x", "duration": 1}
            ]
        })))
        .unwrap();
        assert_eq!(found.name.as_deref(), Some("Global Warming"));
        assert_eq!(found.songs.len(), 1, "a nameless song is left out");
        assert_eq!(found.songs[0].artist.as_deref(), Some("Pitbull, Sensato"));
    }

    #[test]
    fn a_missing_spotify_page_is_none() {
        assert!(embed("<html></html>").is_none());
        let gone =
            r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"status":404}}}</script>"#;
        assert!(embed(gone).is_none());
    }

    #[test]
    fn results_leave_out_what_cant_be_played() {
        let json = json!({"entries": [
            {"id": "UC_a_channel_id_0000000", "title": "A channel"},
            {"id": "aaaaaaaaaaa", "title": "Radio", "live_status": "is_live"},
            {"id": "bbbbbbbbbbb", "title": "[Private video]"},
            {"id": "ccccccccccc", "title": "Song", "duration": 201.0, "live_status": null}
        ]});
        let want = Hit {
            id: "ccccccccccc".into(),
            title: "Song".into(),
            channel: None,
            secs: Some(201),
        };
        assert_eq!(hits(&json), [want]);
    }

    #[test]
    fn a_song_gets_its_artist() {
        let label = |title: &str, artists: Value| {
            let json = json!({"id": "aaaaaaaaaaa", "title": title, "artists": artists});
            track(&json).unwrap().song.search_text()
        };
        assert_eq!(label("Halo", json!(["Beyoncé"])), "Beyoncé - Halo");
        assert_eq!(
            label("Under Pressure", json!(["Queen", "David Bowie"])),
            "Queen, David Bowie - Under Pressure"
        );
        assert_eq!(label("Adele - Hello", json!(["Adele"])), "Adele - Hello");
        assert_eq!(label("Adele - Hello", Value::Null), "Adele - Hello");
    }

    #[test]
    fn reads_where_the_sound_is() {
        let json = json!({"url": "https://x/y", "filesize": 5, "http_headers": {"User-Agent": "U"}});
        let found = audio(&json).unwrap();
        assert_eq!((found.url.as_str(), found.size), ("https://x/y", Some(5)));
        assert_eq!(found.headers, [("User-Agent".to_owned(), "U".to_owned())]);
        assert!(audio(&json!({})).is_none());
    }

    #[test]
    fn waits_until_youtube_allows_the_download() {
        let wait = |json: Value| wait(&json, 1000).as_secs();
        assert_eq!(wait(json!({"available_at": 1005})), 6);
        assert_eq!(wait(json!({"available_at": 900})), 0);
        assert_eq!(wait(json!({"available_at": 999999})), MAX_WAIT);
        assert_eq!(wait(json!({})), 0);
    }

    #[test]
    fn errors_are_put_in_plain_words() {
        assert!(explain("ERROR: [youtube] x: Sign in to confirm you’re not a bot").contains("blocking"));
        assert!(explain("ERROR: Private video. Sign in").contains("private"));
        assert!(explain("ERROR: Sign in to confirm your age").contains("adult"));
        assert!(explain("ERROR: Video unavailable").contains("available"));
        assert!(explain("??").contains("wouldn't"));
    }

    /// The program gets only the listed variables, never the bot's secrets.
    #[test]
    fn no_secret_is_passed_on() {
        for name in PASSED_ON {
            assert!(!name.contains("TOKEN") && !name.contains("KEY"), "{name}");
        }
    }

    #[tokio::test]
    #[ignore = "talks to YouTube"]
    async fn real_songs_start_in_the_middle() {
        let program = std::env::var("YTDLP").unwrap_or_else(|_| "yt-dlp".into());
        let lookup = Lookup::new(program.split_whitespace().map(str::to_owned).collect());
        // A song, and a lecture of 1:27:41.
        for (id, at) in [("dQw4w9WgXcQ", 100), ("0VH1Lim8gL8", 1800), ("0VH1Lim8gL8", 5200)] {
            let song = lookup.video(id).await.unwrap().song;
            let audio = lookup.audio(&song).await.unwrap();
            let began = std::time::Instant::now();
            let headers = crate::music::player::headers(&audio);
            let wanted = Duration::from_secs(at);
            let client = reqwest::Client::new();
            let open = crate::music::position::open(&client, &audio.url, &headers, wanted);
            let (input, starts) = open.await.unwrap();
            let sound = crate::music::eq::Sound::new(crate::music::eq::Preset::Tuned);
            let mut input = crate::music::eq::tune(input, sound, 0.0).await.unwrap();
            // The first packets: their own times say where this really is, and they must decode.
            let first = tokio::task::spawn_blocking(move || {
                let parsed = input.parsed_mut().unwrap();
                let mut times = Vec::new();
                for _ in 0..50 {
                    let packet = parsed.format.next_packet().unwrap();
                    assert!(parsed.decoder.decode(&packet).unwrap().frames() > 0);
                    times.push(packet.ts() / 1000);
                }
                times
            });
            let times = first.await.unwrap();
            println!(
                "{at} s: starts at {starts:?}, packets {}..{} s, {:?}",
                times[0],
                times[49],
                began.elapsed()
            );
            assert!(starts <= wanted && wanted - starts < Duration::from_secs(20));
            assert!(times[0].abs_diff(starts.as_secs()) <= 1, "{times:?}");
        }
    }

    #[tokio::test]
    #[ignore = "talks to YouTube"]
    async fn real_titles_find_songs() {
        let program = std::env::var("YTDLP").unwrap_or_else(|_| "yt-dlp".into());
        let lookup = Lookup::new(program.split_whitespace().map(str::to_owned).collect());
        let check = async |title: &str, artist: &str| {
            let found = lookup.find(&crate::music::parse_wish(title).unwrap()).await.unwrap();
            println!("{title}: {}", found.songs[0].label());
            assert!(found.songs[0].search_text().contains(artist), "{title}");
        };
        tokio::join!(
            check("playing god", "Polyphia"),
            check("halo", "Beyonc"),
            check("me & mrs jones", "Billy Paul"),
            check("don't stop me now", "Queen")
        );
    }

    #[tokio::test]
    #[ignore = "talks to YouTube"]
    async fn real_names_find_the_album_version() {
        let program = std::env::var("YTDLP").unwrap_or_else(|_| "yt-dlp".into());
        let lookup = &Lookup::new(program.split_whitespace().map(str::to_owned).collect());
        let check = async |typed: &str| {
            let began = std::time::Instant::now();
            let found = lookup.find(&crate::music::parse(typed).unwrap()).await.unwrap();
            println!(
                "{typed}: {} {:?} {:?}",
                found.songs[0].label(),
                found.songs[0].source,
                began.elapsed()
            );
        };
        for typed in [
            "daft punk harder better faster stronger",
            "michael jackson billie jean",
            "acdc thunderstruck",
            "earth wind and fire september",
            "queen - don't stop me now",
            "micheal jakson thriller",
            "bohemian rhapsody live aid",
            "lofi hip hop 1 hour",
        ] {
            check(typed).await;
        }
        // From Spotify: only its name, artist and length are known.
        let wanted = Song {
            title: "Harder, Better, Faster, Stronger".into(),
            artist: Some("Daft Punk".into()),
            secs: Some(224),
            source: Source::Match,
        };
        let json = lookup.album_version(&wanted).await.expect("an album version");
        println!("Spotify: {} {}", json["id"], json["album"]);
    }

    /// The real YouTube and Spotify, by hand only (CI's addresses are often blocked):
    /// `YTDLP="yt-dlp --js-runtimes node" cargo test real_ -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "talks to YouTube and Spotify"]
    async fn real_links_lead_to_sound_that_decodes() {
        let program = std::env::var("YTDLP").unwrap_or_else(|_| "yt-dlp".into());
        let lookup = Lookup::new(program.split_whitespace().map(str::to_owned).collect());
        let check = async |input: &str, at_least: usize| {
            let found = lookup.find(&crate::music::parse(input).unwrap()).await.unwrap();
            let first = &found.songs[0];
            println!(
                "{input}: {} songs, {:?}, first {}",
                found.songs.len(),
                found.name,
                first.label()
            );
            assert!(found.songs.len() >= at_least);
            let audio = lookup.audio(first).await.unwrap();
            let sound = crate::music::eq::Sound::new(crate::music::eq::Preset::Tuned);
            let ready =
                crate::music::eq::tune(crate::music::player::input(reqwest::Client::new(), audio), sound, 0.0).await;
            assert!(ready.unwrap().is_playable(), "{first:?}");
        };
        tokio::join!(
            check("https://open.spotify.com/track/4PTG3Z6ehGkBFwjybzWkR8", 1),
            check("https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy", 18),
            check(
                "https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVMdQw4w9WgXcQ",
                1
            ),
            check(
                "https://music.youtube.com/playlist?list=PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf",
                2
            ),
            check("rick astley together forever", 1),
        );
    }
}
