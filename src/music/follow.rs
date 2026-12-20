//! Following what someone plays (`/listen`, #51), read from their Discord status. Spotify shows there by itself once
//! it's connected to Discord; YouTube Music needs something like PreMiD in the browser.

use poise::serenity_prelude as serenity;
use serenity::{Activity, ActivityType, UserId};

use super::{Song, Source};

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
        let name = activity.name.to_lowercase();
        let spotify = name == "spotify" && activity.kind == ActivityType::Listening;
        if !spotify && !name.contains("youtube music") {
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

/// What to do about a new status.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    /// They skipped: switch at once.
    Now(Song),
    /// Their song ended by itself. The bot runs some seconds behind, so it finishes its own copy first.
    After(Song),
}

/// Who the bot follows, and what they last played.
#[derive(Debug)]
pub struct Follow {
    pub user: UserId,
    pub name: String,
    last: Option<Heard>,
}

impl Follow {
    pub fn new(user: UserId, name: String) -> Self {
        Self { user, name, last: None }
    }

    /// Takes in a status, at `now` in Unix milliseconds.
    pub fn change(&mut self, heard: Option<Heard>, now: u64) -> Change {
        let Some(heard) = heard else {
            // Paused or closed. The end it had no longer means anything; the bot plays its copy to the end.
            if let Some(last) = &mut self.last {
                last.ends = None;
            }
            return Change::Nothing;
        };
        let song = heard.song.clone();
        let Some(last) = self.last.replace(heard) else {
            return Change::Now(song);
        };
        let ended = last.ends.is_some_and(|ends| now + AT_THE_END >= ends);
        // Lengths can differ by a second between updates, so only the names count.
        let same = last.song.title == song.title && last.song.artist == song.artist;
        match (same, ended) {
            (true, false) => Change::Nothing, // moved within the song, or resumed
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

    #[test]
    fn reads_youtube_music_but_not_other_things() {
        let of =
            |name: &str, kind: u8| status(json!([{"name": name, "type": kind, "details": "Song", "created_at": 1}]));
        assert!(of("YouTube Music", 2).is_some());
        assert!(of("YouTube Music", 0).is_some(), "some tools show it as a game");
        assert!(of("YouTube", 3).is_none());
        assert!(of("Spotify", 0).is_none(), "a game called Spotify");
        assert!(
            status(json!([{"name": "Spotify", "type": 2, "created_at": 1}])).is_none(),
            "no title"
        );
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
    fn a_pause_isnt_an_ending() {
        let mut follow = follow("a", 200_000);
        assert_eq!(follow.change(None, 50_000), Change::Nothing);
        assert_eq!(
            follow.change(playing("a", 900_000), 750_000),
            Change::Nothing,
            "resumed much later"
        );
        follow.change(None, 760_000);
        assert!(matches!(follow.change(playing("b", 990_000), 950_000), Change::Now(_)));
    }
}
