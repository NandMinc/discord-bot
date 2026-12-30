//! Music in voice channels (#51): what a `/play` asks for, the queue, and which YouTube upload matches a song. The
//! rules are here; `lookup` asks YouTube and Spotify, and `player` does the Discord side.
//!
//! Spotify doesn't let anyone stream its audio, so a Spotify link only says which songs to play: the sound always
//! comes from YouTube.

pub mod chat;
pub mod duck;
pub mod eq;
pub mod follow;
pub mod lookup;
pub mod loudness;
pub mod player;
pub mod position;
pub mod session;
pub mod wish;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

/// The most songs one link adds.
pub const MAX_PER_LINK: usize = 100;
/// The most songs waiting in one server.
pub const MAX_WAITING: usize = 200;
/// How far an upload's length may be from the song's before it's probably another version (a live one, a remix).
const CLOSE_SECS: u64 = 5;
/// How many played songs ⏮ can go back through.
const MAX_PAST: usize = 50;
/// How many waiting songs `/queue` names.
const SHOWN: usize = 10;

/// What someone typed after `/play`.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// A YouTube video or YouTube Music song, by its ID.
    Video(String),
    /// A YouTube playlist or YouTube Music album, by its ID.
    Playlist(String),
    /// A Spotify song, album or playlist.
    Spotify { kind: &'static str, id: String },
    /// Anything else: words to search for.
    Search(String),
    /// A song's title, looked for among songs only (YouTube Music): plain YouTube finds game videos for "halo".
    Song(String),
}

/// Reads what was typed. Only IDs are taken out of a link, never the link itself, so nobody can make the bot fetch
/// an address of their choosing. `Err` is the reply.
pub fn parse(input: &str) -> Result<Request, String> {
    let input = input.trim().trim_start_matches('<').trim_end_matches('>');
    if input.is_empty() {
        return Err("Give me a song name, or a YouTube Music or Spotify link.".into());
    }
    if let Some(rest) = input.strip_prefix("spotify:") {
        let mut parts = rest.split(':');
        return spotify(parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    }
    if !input.starts_with("http://") && !input.starts_with("https://") {
        return Ok(Request::Search(input.split_whitespace().collect::<Vec<_>>().join(" ")));
    }
    let url = reqwest::Url::parse(input).map_err(|_| "I can't read that link.".to_owned())?;
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let mut path: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    match host.as_str() {
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            let param = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
            match path.first().copied() {
                // A song opened from a playlist has both: they shared that song.
                Some("watch") => video(&param("v").unwrap_or_default()),
                Some("playlist") => {
                    let id = param("list").unwrap_or_default();
                    if is_id(&id, 2, 64) {
                        Ok(Request::Playlist(id))
                    } else {
                        Err("That playlist link is missing its ID.".into())
                    }
                }
                Some("shorts" | "live" | "embed") => video(path.get(1).copied().unwrap_or("")),
                _ => Err("That YouTube link isn't a song or a playlist.".into()),
            }
        }
        "youtu.be" => video(path.first().copied().unwrap_or("")),
        "open.spotify.com" => {
            // Links from other countries start with /intl-de/ and the like.
            if path.first().is_some_and(|p| p.starts_with("intl-")) {
                path.remove(0);
            }
            spotify(path.first().copied().unwrap_or(""), path.get(1).copied().unwrap_or(""))
        }
        "spotify.link" | "spotify.app.link" => Err(
            "I can't open Spotify's short links. Open it, then copy the link that starts with open.spotify.com.".into(),
        ),
        _ => Err("I only know YouTube, YouTube Music and Spotify links.".into()),
    }
}

/// Reads one song named in plain words. With an artist, plain YouTube finds it well, and has more.
pub fn parse_wish(wish: &str) -> Result<Request, String> {
    Ok(match parse(wish)? {
        Request::Search(text) if !text.contains(" - ") => Request::Song(text),
        request => request,
    })
}

fn is_id(id: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn video(id: &str) -> Result<Request, String> {
    if is_id(id, 11, 11) {
        Ok(Request::Video(id.into()))
    } else {
        Err("That YouTube link isn't a song.".into())
    }
}

fn spotify(kind: &str, id: &str) -> Result<Request, String> {
    let kind = match kind {
        "track" => "track",
        "album" => "album",
        "playlist" => "playlist",
        _ => return Err("From Spotify I can play songs, albums and playlists.".into()),
    };
    if id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(Request::Spotify { kind, id: id.into() })
    } else {
        Err("That Spotify link is missing its ID.".into())
    }
}

/// Where a song's sound comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// This YouTube video.
    Video(String),
    /// Whatever YouTube upload matches best, found when the song's turn comes.
    Match,
}

/// One song in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    pub title: String,
    pub artist: Option<String>,
    pub secs: Option<u64>,
    pub source: Source,
}

impl Song {
    /// What to search YouTube for.
    pub fn search_text(&self) -> String {
        match &self.artist {
            Some(artist) => format!("{artist} - {}", self.title),
            None => self.title.clone(),
        }
    }

    /// How it's shown in Discord: the song, then the artist.
    pub fn label(&self) -> String {
        let short = |text: &str| plain(&text.chars().take(80).collect::<String>());
        let mut label = format!("**{}**", short(&self.title));
        if let Some(artist) = &self.artist {
            label += &format!(" - {}", short(artist));
        }
        if let Some(secs) = self.secs {
            label += &format!(" ({})", length(secs));
        }
        label
    }
}

/// A video's title without what uploaders add for decoration, like "(Official Video)" or "[4K Remaster]". What tells
/// versions apart, like "(Live)" or "(feat. ...)", stays.
fn undecorated(title: &str) -> String {
    const ANYWHERE: [&str; 6] = ["official", "lyric", "audio", "video", "visuali", "remaster"];
    const WORDS: [&str; 7] = ["4k", "hd", "hq", "mv", "m/v", "pv", "original song"];
    let mut out = String::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[', '【']) {
        let Some(len) = rest[open..].find([')', ']', '】']) else {
            break;
        };
        let end = open + len + rest[open + len..].chars().next().map_or(0, char::len_utf8);
        let inside = rest[open..open + len].to_lowercase();
        let inside = inside.trim_start_matches(['(', '[', '【']).trim();
        out += &rest[..open];
        let clutter = ANYWHERE.iter().any(|w| inside.contains(w))
            || WORDS
                .iter()
                .any(|w| inside == *w || inside.split(' ').any(|part| part == *w));
        if !clutter {
            out += &rest[open..end];
        }
        rest = &rest[end..];
    }
    out += rest;
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { title.to_owned() } else { out }
}

/// The song and the artist in a video's title. Most say "Artist - Song"; the other way round shows when the channel is
/// the second half. Without a dash there's no telling, so there's no artist.
pub fn names(title: &str, channel: Option<&str>) -> (String, Option<String>) {
    let title = undecorated(title);
    let halves = [" - ", " – ", " — "].iter().find_map(|dash| title.split_once(dash));
    let Some((first, second)) = halves.map(|(a, b)| (a.trim(), b.trim())) else {
        return (title, None);
    };
    if first.is_empty() || second.is_empty() {
        return (title, None);
    }
    let is_channel = |half: &str| {
        let (half, channel) = (squash(half), squash(channel.unwrap_or("")));
        !half.is_empty() && !channel.is_empty() && (channel.contains(&half) || half.contains(&channel))
    };
    if is_channel(second) && !is_channel(first) {
        (first.to_owned(), Some(second.to_owned()))
    } else {
        (second.to_owned(), Some(first.to_owned()))
    }
}

/// A search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub title: String,
    pub channel: Option<String>,
    pub secs: Option<u64>,
}

/// The upload to play for a song of this length: the first one about as long, or else the closest. YouTube's first
/// answer is often a TV performance or a longer video version.
pub fn best_match(hits: &[Hit], secs: Option<u64>) -> Option<&Hit> {
    let Some(want) = secs else { return hits.first() };
    let off = |hit: &Hit| hit.secs.map_or(u64::MAX, |s| s.abs_diff(want));
    hits.iter()
        .find(|hit| off(hit) <= CLOSE_SECS)
        .or_else(|| hits.iter().min_by_key(|hit| off(hit)))
}

/// A song as YouTube Music lists it: the album version, without a music video's breaks and intros (#83).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub song: Song,
    pub album: Option<String>,
}

/// Whether `track` is what someone typed. It is when all their words are in its names, or when YouTube's own first answer
/// (`top`) is a video of it, which allows for typos.
pub fn is_asked(track: &Track, typed: &str, top: Option<&Hit>) -> bool {
    let song = &track.song;
    let artist = song.artist.as_deref().unwrap_or("");
    let all = squash(&format!(
        "{}{artist}{}",
        song.title,
        track.album.as_deref().unwrap_or("")
    ));
    let named = words(typed)
        .iter()
        .filter(|w| !["by", "the", "and", "song", "ft", "feat"].contains(&w.as_str()))
        .all(|w| all.contains(w.as_str()));
    let on_top = top.is_some_and(|hit| {
        let video = squash(&format!("{}{}", hit.title, hit.channel.as_deref().unwrap_or("")));
        let has = |name: &str| !squash(name).is_empty() && video.contains(&squash(name));
        has(bare(&song.title)) && artist.split(", ").any(has)
    });
    (named || on_top) && versions(typed) == versions(&song.title)
}

/// Whether `track` is this very song (from Spotify): its name, one of its artists, its version and its length.
pub fn is_same(track: &Track, song: &Song) -> bool {
    let found = &track.song;
    let artists = squash(found.artist.as_deref().unwrap_or(""));
    let artist = song.artist.as_deref().unwrap_or("");
    let long = |s: &Song| s.secs.unwrap_or(0);
    squash(bare(&found.title)) == squash(bare(&song.title))
        && artist
            .split(", ")
            .map(squash)
            .any(|a| !a.is_empty() && artists.contains(&a))
        && versions(&found.title) == versions(&song.title)
        && (song.secs.is_none() || long(found).abs_diff(long(song)) <= CLOSE_SECS)
}

/// Only letters and digits, in lower case.
fn squash(text: &str) -> String {
    text.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "")
}

fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase().replace(['\'', '’'], "");
    let words = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    words.map(str::to_owned).collect()
}

/// A title without what follows it: "(feat. ...)", " - Remastered 2011".
fn bare(title: &str) -> &str {
    let end = [" (", " [", " - "].iter().filter_map(|mark| title.find(mark)).min();
    &title[..end.unwrap_or(title.len())]
}

/// The words that make it another version of a song. An album version must not replace the live one someone asked for.
fn versions(text: &str) -> Vec<String> {
    const VERSIONS: [&str; 20] = [
        "live",
        "remix",
        "cover",
        "acoustic",
        "instrumental",
        "karaoke",
        "slowed",
        "sped",
        "nightcore",
        "reverb",
        "demo",
        "8d",
        "mashup",
        "hour",
        "hours",
        "loop",
        "extended",
        "unplugged",
        "orchestral",
        "video",
    ];
    let mut found = words(text);
    found.retain(|w| VERSIONS.contains(&w.as_str()));
    found.sort();
    found.dedup();
    found
}

/// Text from outside, with Discord's formatting switched off.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '[' | ']' | '#') {
            out.push('\\');
        }
        out.push(if c.is_whitespace() { ' ' } else { c });
    }
    out
}

/// `3:05`, or `1:02:03`.
pub fn length(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Names one turn of one song, never used twice, so a late "it ended" about a skipped song can't skip the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket(u64);

impl Ticket {
    pub fn issue() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// One server's songs: the one playing (or being fetched) and those waiting.
#[derive(Debug, Default)]
pub struct Queue {
    now: Option<(Ticket, Song)>,
    waiting: VecDeque<Song>,
    /// Already played, the latest last.
    past: VecDeque<Song>,
    /// The song that's playing starts again when it ends. Off again once another song's turn comes.
    looping: bool,
    /// The last turn ended with its song about to start again.
    again: bool,
}

impl Queue {
    /// Adds songs at the end and returns how many fitted.
    pub fn add(&mut self, songs: Vec<Song>) -> usize {
        let room = MAX_WAITING.saturating_sub(self.waiting.len());
        let added = songs.len().min(room);
        self.waiting.extend(songs.into_iter().take(added));
        added
    }

    /// Starts the next song's turn, unless one still has it.
    pub fn start(&mut self) -> Option<(Ticket, Song)> {
        if self.now.is_some() {
            return None;
        }
        let song = self.waiting.pop_front()?;
        self.now = Some((Ticket::issue(), song));
        self.now.clone()
    }

    /// The song that's playing, then those waiting.
    pub fn songs(&self) -> Vec<Song> {
        self.now().into_iter().chain(&self.waiting).cloned().collect()
    }

    pub fn now(&self) -> Option<&Song> {
        self.now.as_ref().map(|(_, song)| song)
    }

    pub fn is_current(&self, ticket: Ticket) -> bool {
        self.now.as_ref().is_some_and(|(t, _)| *t == ticket)
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    /// Whether this turn is the same song once more, because it loops.
    pub fn is_again(&self) -> bool {
        self.again
    }

    /// Loops the song that's playing, or stops looping it; `None` switches. Nothing to loop: it stays off.
    pub fn set_looping(&mut self, on: Option<bool>) {
        self.looping = self.now.is_some() && on.unwrap_or(!self.looping);
    }

    fn remember(&mut self, song: Song) {
        self.past.push_back(song);
        if self.past.len() > MAX_PAST {
            self.past.pop_front();
        }
    }

    /// Ends this turn. `false` when it was already over. A looping song is next again. A song that `failed` isn't one
    /// to go back to, or to loop.
    pub fn finish(&mut self, ticket: Ticket, failed: bool) -> bool {
        if !self.is_current(ticket) {
            return false;
        }
        self.looping &= !failed;
        self.again = self.looping;
        if let Some((_, song)) = self.now.take()
            && !failed
        {
            if self.looping {
                self.waiting.push_front(song);
            } else {
                self.remember(song);
            }
        }
        true
    }

    /// Ends whatever is playing and returns it.
    pub fn skip(&mut self) -> Option<Song> {
        let (_, song) = self.now.take()?;
        (self.looping, self.again) = (false, false);
        self.remember(song.clone());
        Some(song)
    }

    /// Puts the song before this one next, and this one after it. The first song starts over instead. `false` when
    /// nothing has played.
    pub fn back(&mut self) -> bool {
        let now = self.now.take().map(|(_, song)| song);
        let before = self.past.pop_back();
        let any = now.is_some() || before.is_some();
        self.looping &= before.is_none(); // the first song only starts over
        self.again = false;
        for song in now.into_iter().chain(before) {
            self.waiting.push_front(song);
        }
        any
    }

    /// What the player message shows. `sounding`: the song has been fetched and started.
    pub fn panel(&self, sounding: bool, paused: bool, duck: bool) -> Panel {
        let mut text = match self.now() {
            None => "Nothing left to play.".to_owned(),
            Some(song) if !sounding => format!("⏳ {}", song.label()),
            Some(song) if paused => format!("⏸ {}", song.label()),
            Some(song) => format!("▶ {}", song.label()),
        };
        if let Some(song) = self.upcoming() {
            text += &format!("\nNext: {}", song.label());
            if self.waiting.len() > 1 {
                text += &format!(" and {} more", self.waiting.len() - 1);
            }
        }
        Panel {
            text,
            back: self.now.is_some() || !self.past.is_empty(),
            toggle: self.now.is_some() && sounding,
            next: self.now.is_some(),
            can_loop: self.now.is_some(),
            looping: self.looping,
            paused,
            duck,
            following: false,
        }
    }

    /// The song after this one.
    pub fn upcoming(&self) -> Option<&Song> {
        self.waiting.front()
    }

    /// Takes away the waiting songs and returns how many there were.
    pub fn clear_waiting(&mut self) -> usize {
        let count = self.waiting.len();
        self.waiting.clear();
        count
    }

    /// What `/queue` answers.
    pub fn describe(&self) -> String {
        let Some(now) = self.now() else {
            return "Nothing is playing. Start something with `/play`.".into();
        };
        let mut text = format!("Now: {}", now.label());
        if self.looping {
            text += " (looping)";
        }
        for (i, song) in self.waiting.iter().take(SHOWN).enumerate() {
            text += &format!("\n{}. {}", i + 1, song.label());
        }
        if self.waiting.len() > SHOWN {
            text += &format!("\n…and {} more", self.waiting.len() - SHOWN);
        }
        text
    }
}

/// The player message: its text, and which buttons work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    pub text: String,
    pub back: bool,
    pub toggle: bool,
    pub next: bool,
    pub can_loop: bool,
    /// The song starts again when it ends.
    pub looping: bool,
    /// The middle button plays instead of pausing.
    pub paused: bool,
    /// Ducking is on.
    pub duck: bool,
    /// It follows someone (`/listen`). They choose the songs, so only the ducking button is there.
    pub following: bool,
}

/// A button on the player message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Back,
    Toggle,
    Next,
    Loop,
    Duck,
}

impl Press {
    pub fn id(self) -> &'static str {
        match self {
            Self::Back => "music:back",
            Self::Toggle => "music:toggle",
            Self::Next => "music:next",
            Self::Loop => "music:loop",
            Self::Duck => "music:duck",
        }
    }

    /// Which button an ID means. `None`: some other feature's.
    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Back, Self::Toggle, Self::Next, Self::Loop, Self::Duck]
            .into_iter()
            .find(|press| press.id() == id)
    }
}

/// The reply to a `/play` that worked: the songs found, how many fitted, and the album's or playlist's name.
pub fn added_text(songs: &[Song], added: usize, name: Option<&str>) -> String {
    if added == 0 {
        return format!("The queue is full ({MAX_WAITING} songs).");
    }
    if let (None, [song]) = (name, songs) {
        return format!("Added {}", song.label());
    }
    let from = name.map(|n| format!(" from **{}**", plain(n))).unwrap_or_default();
    let cut = if added < songs.len() {
        format!(" (the queue is full at {MAX_WAITING})")
    } else if added == MAX_PER_LINK {
        format!(" (I take the first {MAX_PER_LINK} of a link)")
    } else {
        String::new()
    };
    format!("Added {added} song{}{from}{cut}", if added == 1 { "" } else { "s" })
}

/// Whether someone in voice channel `theirs` may control a bot in `bots`. `Ok` is the channel to play in.
pub fn same_call<C: PartialEq + Copy>(theirs: Option<C>, bots: Option<C>) -> Result<C, &'static str> {
    match (theirs, bots) {
        (None, _) => Err("Join a voice channel first."),
        (Some(theirs), Some(bots)) if theirs != bots => Err("I'm playing in another voice channel. Join me there."),
        (Some(theirs), _) => Ok(theirs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str) -> Song {
        Song {
            title: title.into(),
            artist: None,
            secs: None,
            source: Source::Match,
        }
    }

    fn hit(id: &str, secs: u64) -> Hit {
        Hit {
            id: id.into(),
            title: id.into(),
            channel: None,
            secs: Some(secs),
        }
    }

    fn track(title: &str, artist: &str, album: &str, secs: u64) -> Track {
        Track {
            song: Song {
                title: title.into(),
                artist: Some(artist.into()),
                secs: Some(secs),
                source: Source::Video("aaaaaaaaaaa".into()),
            },
            album: Some(album.into()),
        }
    }

    fn top(title: &str, channel: &str) -> Hit {
        Hit {
            id: "bbbbbbbbbbb".into(),
            title: title.into(),
            channel: Some(channel.into()),
            secs: None,
        }
    }

    #[test]
    fn the_album_version_is_taken_when_its_the_song_asked_for() {
        let billie = track("Billie Jean", "Michael Jackson", "Thriller", 294);
        let video = top("Michael Jackson - Billie Jean (Official Video)", "Michael Jackson");
        assert!(is_asked(&billie, "billie jean by michael jackson", None));
        assert!(!is_asked(&billie, "micheal jakson billy jean", None));
        assert!(is_asked(&billie, "micheal jakson billy jean", Some(&video)), "typos");
        assert!(is_asked(
            &track("Thunderstruck", "AC/DC", "", 293),
            "acdc thunderstruck",
            None
        ));
        let game = track("MEGALOVANIA", "Toby Fox", "UNDERTALE Soundtrack", 156);
        assert!(is_asked(&game, "undertale megalovania", None), "the album counts");
    }

    #[test]
    fn another_song_or_version_is_not() {
        let billie = track("Billie Jean", "Michael Jackson", "Thriller", 294);
        let video = top("Michael Jackson - Billie Jean (Live 1983)", "Michael Jackson");
        for typed in [
            "billie jean live",
            "billie jean remix",
            "billie jean 1 hour",
            "billie jean video",
        ] {
            assert!(!is_asked(&billie, typed, Some(&video)), "{typed}");
        }
        let live = track("Billie Jean (Live)", "Michael Jackson", "", 300);
        assert!(!is_asked(&live, "billie jean", None));
        assert!(is_asked(&live, "billie jean live", None));
        let cover = track("Billie Jean", "Some Band", "", 294);
        assert!(
            !is_asked(&cover, "michael jackson billie jean", Some(&video)),
            "someone else's"
        );
        assert!(!is_asked(&billie, "funny cat compilation", Some(&top("Cats", "Cats"))));
    }

    #[test]
    fn a_spotify_song_is_matched_by_name_artist_version_and_length() {
        let song = |title: &str, artist: &str, secs: u64| track(title, artist, "", secs).song;
        let found = track("Don't Stop Me Now (Remastered 2011)", "Queen", "Jazz", 210);
        assert!(is_same(
            &found,
            &song("Don't Stop Me Now - Remastered 2011", "Queen", 209)
        ));
        assert!(!is_same(&found, &song("Don't Stop Me Now", "Queen", 230)), "too long");
        assert!(!is_same(&found, &song("Don't Stop Me Now", "Someone", 210)));
        assert!(!is_same(&found, &song("Don't Stop Me Now - Live", "Queen", 210)));
        assert!(!is_same(&found, &song("Bicycle Race", "Queen", 210)));
        let both = track("Under Pressure", "Queen, David Bowie", "", 248);
        assert!(is_same(&both, &song("Under Pressure", "David Bowie, Queen", 248)));
    }

    #[test]
    fn reads_youtube_links() {
        let id = || Ok(Request::Video("dQw4w9WgXcQ".into()));
        assert_eq!(parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ"), id());
        assert_eq!(
            parse("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVMdQw4w9WgXcQ"),
            id()
        );
        assert_eq!(parse(" <https://youtu.be/dQw4w9WgXcQ?si=abc> "), id());
        assert_eq!(parse("https://youtube.com/shorts/dQw4w9WgXcQ"), id());
        assert_eq!(
            parse("https://music.youtube.com/playlist?list=OLAK5uy_abc-123"),
            Ok(Request::Playlist("OLAK5uy_abc-123".into()))
        );
    }

    #[test]
    fn reads_spotify_links() {
        let id = "4PTG3Z6ehGkBFwjybzWkR8";
        let want = |kind| Ok(Request::Spotify { kind, id: id.into() });
        assert_eq!(
            parse(&format!("https://open.spotify.com/track/{id}?si=x")),
            want("track")
        );
        assert_eq!(
            parse(&format!("https://open.spotify.com/intl-de/album/{id}")),
            want("album")
        );
        assert_eq!(parse(&format!("spotify:playlist:{id}")), want("playlist"));
        assert!(parse(&format!("https://open.spotify.com/episode/{id}")).is_err());
        assert!(
            parse("https://spotify.link/abc")
                .unwrap_err()
                .contains("open.spotify.com")
        );
    }

    #[test]
    fn other_links_and_bad_ids_are_refused() {
        for bad in [
            "",
            "http://10.0.0.1/",
            "https://example.com/watch?v=dQw4w9WgXcQ",
            "https://youtube.com.evil.test/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=--exec%20rm",
            "https://www.youtube.com/playlist?list=a%26b",
            "https://www.youtube.com/@someone",
            "https://open.spotify.com/track/../../x",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn anything_else_is_a_search() {
        assert_eq!(
            parse("  ashe   housewife "),
            Ok(Request::Search("ashe housewife".into()))
        );
    }

    #[test]
    fn a_title_alone_is_looked_for_among_songs() {
        assert_eq!(parse_wish("halo"), Ok(Request::Song("halo".into())));
        assert_eq!(parse_wish("Adele - Hello"), Ok(Request::Search("Adele - Hello".into())));
        let link = parse_wish("https://youtu.be/dQw4w9WgXcQ");
        assert_eq!(link, Ok(Request::Video("dQw4w9WgXcQ".into())));
    }

    #[test]
    fn the_match_is_the_first_upload_of_the_right_length() {
        // Real results for Ashe, "Stop The Wedding!" (198 s on Spotify): the first is a TV performance.
        let hits = [hit("tv", 244), hit("video", 209), hit("lyrics", 201), hit("live", 215)];
        assert_eq!(best_match(&hits, Some(198)).unwrap().id, "lyrics");
        assert_eq!(best_match(&hits, Some(206)).unwrap().id, "video");
        assert_eq!(
            best_match(&hits, Some(500)).unwrap().id,
            "tv",
            "none close: the nearest"
        );
        assert_eq!(
            best_match(&hits, None).unwrap().id,
            "tv",
            "length unknown: YouTube's first"
        );
        assert_eq!(best_match(&[], Some(1)), None);
    }

    #[test]
    fn songs_play_in_order_one_at_a_time() {
        let mut queue = Queue::default();
        assert_eq!(queue.add(vec![song("a"), song("b")]), 2);
        let (first, playing) = queue.start().unwrap();
        assert_eq!(playing.title, "a");
        assert_eq!(queue.start(), None, "a is still playing");
        assert!(queue.finish(first, false));
        assert_eq!(queue.start().unwrap().1.title, "b");
    }

    #[test]
    fn what_is_saved_starts_with_the_song_thats_playing() {
        let mut queue = Queue::default();
        assert!(queue.songs().is_empty());
        queue.add(vec![song("a"), song("b"), song("c")]);
        queue.start();
        let saved: Vec<String> = queue.songs().into_iter().map(|s| s.title).collect();
        assert_eq!(saved, ["a", "b", "c"]);
    }

    #[test]
    fn a_skipped_songs_late_ending_changes_nothing() {
        let mut queue = Queue::default();
        queue.add(vec![song("a"), song("b")]);
        let (old, _) = queue.start().unwrap();
        assert_eq!(queue.skip().unwrap().title, "a");
        queue.start().unwrap();
        assert!(!queue.finish(old, false));
        assert_eq!(queue.now().unwrap().title, "b");
    }

    fn titles(queue: &Queue) -> Vec<&str> {
        queue
            .now()
            .into_iter()
            .chain(&queue.waiting)
            .map(|s| s.title.as_str())
            .collect()
    }

    #[test]
    fn back_returns_to_the_song_before_and_keeps_the_rest() {
        let mut queue = Queue::default();
        assert!(!queue.back(), "nothing has played");
        queue.add(vec![song("a"), song("b"), song("c")]);
        let (a, _) = queue.start().unwrap();
        queue.finish(a, false);
        queue.start();
        assert!(queue.back());
        queue.start();
        assert_eq!(titles(&queue), ["a", "b", "c"]);
        assert!(queue.back(), "no song before a: it starts over");
        queue.start();
        assert_eq!(titles(&queue), ["a", "b", "c"]);
    }

    #[test]
    fn back_works_after_the_last_song_and_after_a_skip() {
        let mut queue = Queue::default();
        queue.add(vec![song("a")]);
        queue.start();
        queue.skip();
        assert!(queue.back());
        queue.start();
        assert_eq!(titles(&queue), ["a"]);
    }

    #[test]
    fn back_passes_over_a_song_that_failed() {
        let mut queue = Queue::default();
        queue.add(vec![song("a"), song("broken"), song("c")]);
        let (a, _) = queue.start().unwrap();
        queue.finish(a, false);
        let (broken, _) = queue.start().unwrap();
        queue.finish(broken, true);
        queue.start();
        queue.back();
        queue.start();
        assert_eq!(titles(&queue), ["a", "c"]);
    }

    /// a, b and c, with a playing and looping.
    fn looping() -> (Queue, Ticket) {
        let mut queue = Queue::default();
        queue.add(vec![song("a"), song("b"), song("c")]);
        let (a, _) = queue.start().unwrap();
        queue.set_looping(None);
        (queue, a)
    }

    #[test]
    fn a_looping_song_starts_again_until_its_switched_off() {
        let (mut queue, mut turn) = looping();
        assert!(!queue.is_again(), "its first time");
        for _ in 0..3 {
            assert!(queue.finish(turn, false));
            turn = queue.start().unwrap().0;
            assert_eq!(titles(&queue), ["a", "b", "c"]);
            assert!(queue.is_again() && queue.looping());
        }
        assert!(queue.past.is_empty(), "⏮ doesn't go through the repeats");
        queue.set_looping(None);
        queue.finish(turn, false);
        queue.start();
        assert_eq!(titles(&queue), ["b", "c"]);
        assert!(!queue.is_again());
    }

    #[test]
    fn a_skip_ends_the_loop() {
        let (mut queue, a) = looping();
        queue.finish(a, false);
        queue.start();
        queue.skip();
        queue.start();
        assert_eq!(titles(&queue), ["b", "c"]);
        assert!(!queue.looping() && !queue.is_again());
    }

    #[test]
    fn a_looping_song_that_fails_isnt_tried_again() {
        let (mut queue, a) = looping();
        queue.finish(a, true);
        queue.start();
        assert_eq!(titles(&queue), ["b", "c"]);
        assert!(!queue.looping() && !queue.is_again());
    }

    #[test]
    fn back_ends_the_loop_unless_the_song_only_starts_over() {
        let (mut queue, _) = looping();
        queue.back();
        queue.start();
        assert!(queue.looping(), "a is still the song");
        queue.skip();
        queue.start();
        queue.set_looping(Some(true));
        queue.back();
        queue.start();
        assert_eq!(titles(&queue), ["a", "b", "c"]);
        assert!(!queue.looping());
    }

    #[test]
    fn looping_is_shown_and_needs_a_song() {
        let mut queue = Queue::default();
        queue.set_looping(Some(true));
        let panel = queue.panel(false, false, false);
        assert!(!panel.looping && !panel.can_loop);
        let (queue, _) = looping();
        let panel = queue.panel(true, false, false);
        assert!(panel.looping && panel.can_loop);
        assert!(queue.describe().starts_with("Now: **a** (looping)\n"));
    }

    #[test]
    fn only_so_many_played_songs_are_kept() {
        let mut queue = Queue::default();
        for _ in 0..MAX_PAST + 5 {
            queue.add(vec![song("a")]);
            queue.start();
            queue.skip();
        }
        assert_eq!(queue.past.len(), MAX_PAST);
    }

    #[test]
    fn the_panel_shows_the_state_and_only_buttons_that_work() {
        let mut queue = Queue::default();
        let panel = queue.panel(false, false, false);
        assert_eq!((panel.back, panel.toggle, panel.next), (false, false, false));

        queue.add(vec![song("a"), song("b"), song("c")]);
        queue.start();
        let loading = queue.panel(false, false, false);
        assert_eq!(loading.text, "⏳ **a**\nNext: **b** and 1 more");
        assert_eq!((loading.back, loading.toggle, loading.next), (true, false, true));
        assert!(queue.panel(true, false, false).text.starts_with("▶ ") && queue.panel(true, false, false).toggle);
        assert!(queue.panel(true, true, false).text.starts_with("⏸ "));

        queue.clear_waiting();
        queue.skip();
        let over = queue.panel(false, false, false);
        assert_eq!(over.text, "Nothing left to play.");
        assert_eq!((over.back, over.toggle, over.next), (true, false, false));
    }

    #[test]
    fn buttons_are_told_apart() {
        for press in [Press::Back, Press::Toggle, Press::Next, Press::Loop, Press::Duck] {
            assert_eq!(Press::from_id(press.id()), Some(press));
        }
        assert_eq!(Press::from_id("x:translate:1"), None);
    }

    #[test]
    fn the_queue_has_a_limit() {
        let mut queue = Queue::default();
        queue.add(vec![song("x"); MAX_WAITING - 1]);
        assert_eq!(queue.add(vec![song("y"); 3]), 1);
        assert_eq!(queue.waiting.len(), MAX_WAITING);
    }

    #[test]
    fn the_queue_names_ten_and_counts_the_rest() {
        let mut queue = Queue::default();
        assert!(queue.describe().contains("Nothing is playing"));
        queue.add(vec![song("x"); 13]);
        queue.start();
        let text = queue.describe();
        assert!(text.starts_with("Now: **x**"));
        assert!(text.contains("\n10. ") && !text.contains("\n11. "));
        assert!(text.ends_with("and 2 more"));
    }

    #[test]
    fn labels_have_no_formatting_from_outside() {
        let mut s = song("**hi** [x](http://y)");
        s.artist = Some("A_B".into());
        s.secs = Some(185);
        assert_eq!(s.label(), r"**\*\*hi\*\* \[x\](http://y)** - A\_B (3:05)");
        assert_eq!(length(3723), "1:02:03");
    }

    #[test]
    fn titles_are_split_into_song_and_artist() {
        let of = |title: &str, channel: &str| {
            let (song, artist) = names(title, Some(channel));
            format!("{song} | {}", artist.unwrap_or_default())
        };
        assert_eq!(
            of(
                "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)",
                "Rick Astley"
            ),
            "Never Gonna Give You Up | Rick Astley"
        );
        assert_eq!(
            of("Hello - Adele (Lyrics)", "AdeleVEVO"),
            "Hello | Adele",
            "the other way round"
        );
        assert_eq!(
            of("[MV] Red - Calliope Mori", "Mori Calliope Ch."),
            "Calliope Mori | Red",
            "can't tell"
        );
        assert_eq!(of("[MV] Red - Calliope Mori", "Calliope Mori"), "Red | Calliope Mori");
        assert_eq!(of("RWBY Complete Volume 1", "Crunchyroll"), "RWBY Complete Volume 1 | ");
        assert_eq!(of("A - B (feat. C) [Live]", "x"), "B (feat. C) [Live] | A");
        assert_eq!(of("Spider-Man (unclosed", "x"), "Spider-Man (unclosed | ");
        assert_eq!(
            of("[Official Video]", "x"),
            "[Official Video] | ",
            "nothing would be left"
        );
        assert_eq!(of("【MV】失礼しますが、RIP♡", "x"), "失礼しますが、RIP♡ | ");
        assert_eq!(names("A – B", None), ("B".into(), Some("A".into())));
    }

    #[test]
    fn the_reply_says_what_was_added() {
        assert_eq!(added_text(&[song("a")], 1, None), "Added **a**");
        assert_eq!(
            added_text(&vec![song("a"); 18], 18, Some("Mix")),
            "Added 18 songs from **Mix**"
        );
        assert!(added_text(&vec![song("a"); 100], 100, Some("Mix")).contains("the first 100"));
        assert!(added_text(&vec![song("a"); 18], 4, Some("Mix")).contains("queue is full"));
        assert!(added_text(&[song("a")], 0, None).contains("full"));
    }

    #[test]
    fn only_people_in_the_call_control_it() {
        assert!(same_call::<u64>(None, Some(1)).is_err());
        assert!(same_call(Some(2), Some(1)).is_err());
        assert_eq!(same_call(Some(1), Some(1)), Ok(1));
        assert_eq!(same_call(Some(2), None), Ok(2));
    }
}
