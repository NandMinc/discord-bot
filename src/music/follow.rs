//! Following what someone plays (`/listen`, #51), read from their Discord status. Spotify shows there by itself once
//! it's connected to Discord; YouTube Music needs something like PreMiD in the browser.

use poise::serenity_prelude as serenity;
use serenity::{Activity, ActivityType, UserId};

use super::{Song, Source, Ticket};

/// A change this close to the song's end (in ms) means it ended by itself rather than being skipped.
const AT_THE_END: u64 = 3000;

/// What someone's status says they're playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub song: Song,
    /// When it ends if nobody touches it, in Unix milliseconds.
    pub ends: Option<u64>,
}

/// The song in a status, if it shows one.
pub fn heard(activities: &[Activity]) -> Option<Heard> {
    activities.iter().find_map(|activity| {
        if activity.kind != ActivityType::Listening {
            return None;
        }
        let name = activity.name.to_lowercase();
        let youtube = name.contains("youtube music");
        if name != "spotify" && !youtube || youtube && !youtube_plays(activity) {
            return None;
        }
        let tidy = |text: &Option<String>| {
            let text = text.as_deref()?.trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let times = activity.timestamps.as_ref();
        let (start, ends) = (times.and_then(|t| t.start), times.and_then(|t| t.end));
        Some(Heard {
            song: Song {
                title: tidy(&activity.details)?,
                artist: tidy(&activity.state).map(|artists| artists.replace("; ", ", ")),
                secs: start.zip(ends).map(|(start, end)| end.saturating_sub(start) / 1000),
                source: Source::Match,
            },
            ends,
        })
    })
}

/// Whether a YouTube Music status is a song that's playing. PreMiD keeps a paused song up, with a pause icon, and also
/// shows ads, browsing and its privacy mode, without an artist or without the icon that says it plays.
fn youtube_plays(activity: &Activity) -> bool {
    let icon = activity.assets.as_ref().and_then(|a| a.small_image.as_deref());
    let timed = activity.timestamps.as_ref().is_some_and(|t| t.end.is_some());
    let paused = icon.is_some_and(|icon| icon.to_lowercase().contains("pause"));
    activity.state.is_some() && !paused && (icon.is_some() || timed)
}

/// What a status holds, for the log when no music is found in it: names and which parts are there, not their text.
pub fn outline(activities: &[Activity]) -> String {
    let parts = activities.iter().map(|a| {
        let icon = a.assets.as_ref().is_some_and(|x| x.small_image.is_some());
        let end = a.timestamps.as_ref().is_some_and(|t| t.end.is_some());
        let (details, state) = (a.details.is_some(), a.state.is_some());
        format!(
            "{:?} {:?} (details {details}, state {state}, icon {icon}, end {end})",
            a.kind, a.name
        )
    });
    let parts: Vec<String> = parts.collect();
    if parts.is_empty() {
        "no activities".into()
    } else {
        parts.join("; ")
    }
}

/// What to do about a new status.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    /// They skipped: switch at once.
    Now(Song),
    /// Their song ended by itself. The bot runs some seconds behind, so it finishes its own copy first.
    After(Song),
    /// The music is gone from their status: pause, if this pause is still on in a moment (`Follow::is_pause`).
    Pause(Ticket),
    /// The same song is back.
    Resume,
}

/// Who the bot follows, and what they last played.
#[derive(Debug)]
pub struct Follow {
    pub user: UserId,
    pub name: String,
    last: Option<Heard>,
    /// Set while they're paused; a new one for each pause.
    paused: Option<Ticket>,
}

impl Follow {
    pub fn new(user: UserId, name: String) -> Self {
        Self {
            user,
            name,
            last: None,
            paused: None,
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    /// Whether this very pause is still on.
    pub fn is_pause(&self, ticket: Ticket) -> bool {
        self.paused == Some(ticket)
    }

    /// Takes in a status, at `now` in Unix milliseconds.
    pub fn change(&mut self, heard: Option<Heard>, now: u64) -> Change {
        let Some(heard) = heard else {
            let Some(last) = &mut self.last else {
                return Change::Nothing;
            };
            if self.paused.is_some() {
                return Change::Nothing;
            }
            if last.ends.is_some_and(|ends| now + AT_THE_END >= ends) {
                // Gone right when the song ended: their music is over, not paused. The bot finishes its copy.
                self.last = None;
                return Change::Nothing;
            }
            last.ends = None; // the end it had means nothing once it's paused
            let ticket = Ticket::issue();
            self.paused = Some(ticket);
            return Change::Pause(ticket);
        };
        let was_paused = self.paused.take().is_some();
        let song = heard.song.clone();
        let Some(last) = self.last.replace(heard) else {
            return Change::Now(song);
        };
        let ended = last.ends.is_some_and(|ends| now + AT_THE_END >= ends);
        // Lengths can differ by a second between updates, so only the names count.
        let same = last.song.title == song.title && last.song.artist == song.artist;
        match (same, ended) {
            (true, false) if was_paused => Change::Resume,
            (true, false) => Change::Nothing, // moved within the song
            (_, true) => Change::After(song), // the next one, or the same again
            (false, false) => Change::Now(song),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn status(activities: Value) -> Option<Heard> {
        heard(&serde_json::from_value::<Vec<Activity>>(activities).unwrap())
    }

    fn playing(title: &str, ends: u64) -> Option<Heard> {
        let song = Song {
            title: title.into(),
            artist: None,
            secs: None,
            source: Source::Match,
        };
        Some(Heard { song, ends: Some(ends) })
    }

    fn follow(title: &str, ends: u64) -> Follow {
        let mut follow = Follow::new(UserId::new(1), "A".into());
        assert!(matches!(follow.change(playing(title, ends), 0), Change::Now(_)));
        follow
    }

    #[test]
    fn reads_spotify_among_other_activities() {
        let heard = status(json!([
            {"name": "Custom Status", "type": 4, "state": "hi", "created_at": 1},
            {"name": "Spotify", "type": 2, "details": "Under Pressure", "state": "Queen; David Bowie",
             "timestamps": {"start": 1_000_000, "end": 1_248_440}, "created_at": 1}
        ]))
        .unwrap();
        assert_eq!(heard.song.search_text(), "Queen, David Bowie - Under Pressure");
        assert_eq!((heard.song.secs, heard.ends), (Some(248), Some(1_248_440)));
    }

    /// A YouTube Music status as PreMiD sends it (its source, Dec 2026).
    fn premid(kind: u8, state: Option<&str>, icon: Option<&str>) -> Option<Heard> {
        status(
            json!([{"name": "YouTube Music", "type": kind, "details": "Song", "state": state,
                       "assets": {"large_image": "mp:external/a/cover.png", "small_image": icon}, "created_at": 1}]),
        )
    }

    #[test]
    fn reads_youtube_music_from_premid() {
        let play = Some("mp:external/a/https/cdn.rcd.gg/PreMiD/resources/play.png");
        assert_eq!(
            premid(2, Some("Artist"), play).unwrap().song.search_text(),
            "Artist - Song"
        );
        let pause = Some("mp:external/a/https/cdn.rcd.gg/PreMiD/resources/pause.png");
        assert!(premid(2, Some("Artist"), pause).is_none(), "paused, though still shown");
        assert!(premid(2, None, None).is_none(), "an ad, or privacy mode");
        assert!(premid(0, Some("Songs"), None).is_none(), "browsing the library");
    }

    #[test]
    fn reads_nothing_from_other_activities() {
        let of = |name: &str, kind: u8| {
            let times = json!({"start": 1, "end": 2});
            status(
                json!([{"name": name, "type": kind, "details": "Song", "state": "A", "timestamps": times, "created_at": 1}]),
            )
        };
        assert!(of("YouTube Music", 2).is_some(), "another tool, without icons");
        assert!(of("YouTube", 3).is_none());
        assert!(of("Spotify", 0).is_none(), "a game called Spotify");
        assert!(
            status(json!([{"name": "Spotify", "type": 2, "created_at": 1}])).is_none(),
            "no title"
        );
    }

    #[test]
    fn the_log_outline_leaves_out_what_they_play() {
        let activity = json!([{"name": "Spotify", "type": 2, "details": "Secret Song", "created_at": 1}]);
        let outline = outline(&serde_json::from_value::<Vec<Activity>>(activity).unwrap());
        assert!(outline.contains("Spotify") && outline.contains("details true") && !outline.contains("Secret"));
        assert_eq!(super::outline(&[]), "no activities");
    }

    #[test]
    fn a_skip_switches_at_once() {
        let mut follow = follow("a", 200_000);
        assert!(matches!(follow.change(playing("b", 300_000), 50_000), Change::Now(s) if s.title == "b"));
    }

    #[test]
    fn a_song_that_ended_is_finished_first() {
        let mut follow = follow("a", 200_000);
        assert!(matches!(follow.change(playing("b", 400_000), 199_000), Change::After(s) if s.title == "b"));
        // ...and on repeat
        assert!(matches!(follow.change(playing("b", 600_000), 400_500), Change::After(s) if s.title == "b"));
    }

    #[test]
    fn moving_within_a_song_changes_nothing() {
        let mut follow = follow("a", 200_000);
        assert_eq!(follow.change(playing("a", 150_000), 50_000), Change::Nothing);
        assert!(
            matches!(follow.change(playing("b", 400_000), 150_000), Change::After(_)),
            "the new end counts"
        );
    }

    #[test]
    fn a_pause_pauses_once_and_the_same_song_resumes() {
        let mut follow = follow("a", 200_000);
        let Change::Pause(ticket) = follow.change(None, 50_000) else {
            panic!("no pause")
        };
        assert!(follow.is_paused() && follow.is_pause(ticket));
        assert_eq!(follow.change(None, 51_000), Change::Nothing, "already paused");
        // Much later, past where the song would have ended.
        assert_eq!(follow.change(playing("a", 900_000), 750_000), Change::Resume);
        assert!(!follow.is_paused() && !follow.is_pause(ticket));
        assert_eq!(follow.change(playing("a", 900_000), 751_000), Change::Nothing);
    }

    #[test]
    fn another_song_after_a_pause_switches_at_once() {
        let mut follow = follow("a", 200_000);
        follow.change(None, 50_000);
        assert!(matches!(follow.change(playing("b", 990_000), 950_000), Change::Now(_)));
        assert!(!follow.is_paused());
    }

    #[test]
    fn music_that_is_over_isnt_paused() {
        let mut follow = follow("a", 200_000);
        assert_eq!(follow.change(None, 199_500), Change::Nothing);
        assert!(!follow.is_paused());
        assert_eq!(follow.change(None, 205_000), Change::Nothing, "still over");
        assert!(
            matches!(follow.change(playing("a", 600_000), 400_000), Change::Now(_)),
            "played again"
        );
        let mut nothing_yet = Follow::new(UserId::new(1), "A".into());
        assert_eq!(nothing_yet.change(None, 0), Change::Nothing);
    }

    #[test]
    fn a_pause_counts_without_knowing_the_end() {
        let mut follow = Follow::new(UserId::new(1), "A".into());
        let mut song = playing("a", 0);
        song.as_mut().unwrap().ends = None;
        follow.change(song, 0);
        assert!(matches!(follow.change(None, 50_000), Change::Pause(_)));
    }
}
