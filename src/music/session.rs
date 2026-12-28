//! Carrying on after a restart (#51): each server's music is saved after every change, so an update of the bot, or a
//! crash, only interrupts it. Times are Unix seconds, passed in.

use rusqlite::{Connection, params};
use serde_json::{Value, json};

use super::eq::Preset;
use super::{Song, Source};

/// The table (migration 4).
pub const MIGRATION: &str = "CREATE TABLE music_sessions (
    guild INTEGER PRIMARY KEY,
    state TEXT NOT NULL,
    at INTEGER NOT NULL
);";

/// Music that stopped longer ago than this stays stopped: nobody expects it back.
const FRESH_SECS: i64 = 600;

/// One server's music, as far as it's worth keeping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The voice channel.
    pub voice: u64,
    /// Where the player goes.
    pub text: u64,
    /// The song that was playing, then those waiting.
    pub songs: Vec<Song>,
    /// How far the first one was, in seconds.
    pub at: u64,
    pub paused: bool,
    pub duck: bool,
    /// The first song starts again when it ends.
    pub looping: bool,
    pub sound: Preset,
    /// Whom it followed (`/listen`): their ID and name.
    pub follow: Option<(u64, String)>,
}

impl Session {
    /// Whether there's anything to carry on with.
    pub fn is_empty(&self) -> bool {
        self.songs.is_empty() && self.follow.is_none()
    }

    fn to_json(&self) -> String {
        let songs: Vec<Value> = self.songs.iter().map(song_to_json).collect();
        json!({
            "voice": self.voice, "text": self.text, "songs": songs, "at": self.at, "paused": self.paused, "duck": self.duck,
            "looping": self.looping, "follow": self.follow, "sound": self.sound.name(),
        })
        .to_string()
    }

    fn from_json(text: &str) -> Option<Self> {
        let json: Value = serde_json::from_str(text).ok()?;
        let follow = &json["follow"];
        Some(Self {
            voice: json["voice"].as_u64().filter(|id| *id != 0)?,
            text: json["text"].as_u64().filter(|id| *id != 0)?,
            songs: json["songs"].as_array()?.iter().filter_map(song_from_json).collect(),
            at: json["at"].as_u64().unwrap_or(0),
            paused: json["paused"] == true,
            duck: json["duck"] == true,
            looping: json["looping"] == true,
            sound: json["sound"].as_str().and_then(Preset::from_name).unwrap_or_default(),
            follow: follow[0]
                .as_u64()
                .filter(|id| *id != 0)
                .zip(follow[1].as_str().map(str::to_owned)),
        })
    }
}

fn song_to_json(song: &Song) -> Value {
    let video = match &song.source {
        Source::Video(id) => Some(id),
        Source::Match => None,
    };
    json!({"title": song.title, "artist": song.artist, "secs": song.secs, "video": video})
}

fn song_from_json(json: &Value) -> Option<Song> {
    Some(Song {
        title: json["title"].as_str()?.to_owned(),
        artist: json["artist"].as_str().map(str::to_owned),
        secs: json["secs"].as_u64(),
        source: match json["video"].as_str() {
            Some(id) => Source::Video(id.to_owned()),
            None => Source::Match,
        },
    })
}

/// Saves a server's music, or forgets it when there's none left.
pub fn save(conn: &mut Connection, guild: u64, session: &Session, now: i64) -> rusqlite::Result<()> {
    if session.is_empty() {
        return forget(conn, guild);
    }
    conn.execute(
        "INSERT OR REPLACE INTO music_sessions (guild, state, at) VALUES (?1, ?2, ?3)",
        params![guild as i64, session.to_json(), now],
    )?;
    Ok(())
}

pub fn forget(conn: &mut Connection, guild: u64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM music_sessions WHERE guild = ?1", [guild as i64])?;
    Ok(())
}

/// Takes out what was playing when the bot stopped, leaving out what's too old or unreadable. Taken, not read: if
/// carrying on fails, the next start doesn't try it again.
pub fn take(conn: &mut Connection, now: i64) -> rusqlite::Result<Vec<(u64, Session)>> {
    let rows: Vec<(i64, String, i64)> = conn
        .prepare("DELETE FROM music_sessions RETURNING guild, state, at")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let fresh = rows.into_iter().filter(|(_, _, at)| now - at <= FRESH_SECS);
    Ok(fresh
        .filter_map(|(guild, state, _)| Some((guild as u64, Session::from_json(&state)?)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION).unwrap();
        conn
    }

    fn session() -> Session {
        let song = |title: &str, source| Song {
            title: title.into(),
            artist: Some("失礼 \"A\"".into()),
            secs: Some(193),
            source,
        };
        Session {
            voice: u64::MAX - 1,
            text: 8,
            songs: vec![
                song("now", Source::Video("dQw4w9WgXcQ".into())),
                song("next", Source::Match),
            ],
            at: 4321,
            paused: true,
            duck: true,
            looping: true,
            sound: Preset::Phonk,
            follow: Some((7, "Friend".into())),
        }
    }

    #[test]
    fn everything_comes_back_once() {
        let mut conn = db();
        save(&mut conn, u64::MAX, &session(), 1000).unwrap();
        assert_eq!(take(&mut conn, 1015).unwrap(), [(u64::MAX, session())]);
        assert_eq!(take(&mut conn, 1015).unwrap(), [], "taken: not twice");
    }

    #[test]
    fn plain_music_comes_back_too() {
        let mut conn = db();
        let mut plain = session();
        (plain.follow, plain.paused, plain.duck) = (None, false, false);
        (plain.songs[0].artist, plain.songs[0].secs) = (None, None);
        save(&mut conn, 1, &plain, 1000).unwrap();
        assert_eq!(take(&mut conn, 1000).unwrap(), [(1, plain)]);
    }

    #[test]
    fn music_from_long_ago_stays_stopped() {
        let mut conn = db();
        save(&mut conn, 1, &session(), 1000).unwrap();
        assert_eq!(take(&mut conn, 1000 + FRESH_SECS + 1).unwrap(), []);
    }

    #[test]
    fn a_long_song_doesnt_count_as_long_ago() {
        // It's saved again every few seconds, with how far it is.
        let mut conn = db();
        save(&mut conn, 1, &session(), 1000).unwrap();
        let later = Session { at: 5000, ..session() };
        save(&mut conn, 1, &later, 9000).unwrap();
        assert_eq!(take(&mut conn, 9010).unwrap(), [(1, later)]);
    }

    #[test]
    fn nothing_left_to_play_is_forgotten() {
        let mut conn = db();
        save(&mut conn, 1, &session(), 1000).unwrap();
        let empty = Session {
            songs: vec![],
            follow: None,
            ..session()
        };
        save(&mut conn, 1, &empty, 1001).unwrap();
        assert_eq!(take(&mut conn, 1001).unwrap(), []);
    }

    #[test]
    fn stopping_forgets_only_that_server() {
        let mut conn = db();
        save(&mut conn, 1, &session(), 1000).unwrap();
        save(&mut conn, 2, &session(), 1000).unwrap();
        forget(&mut conn, 1).unwrap();
        assert_eq!(take(&mut conn, 1000).unwrap(), [(2, session())]);
    }

    #[test]
    fn an_unreadable_one_is_skipped() {
        let mut conn = db();
        conn.execute("INSERT INTO music_sessions VALUES (1, 'junk', 1000)", [])
            .unwrap();
        save(&mut conn, 2, &session(), 1000).unwrap();
        assert_eq!(take(&mut conn, 1000).unwrap().len(), 1);
    }
}
