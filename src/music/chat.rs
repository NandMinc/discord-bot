//! Keeping the chat tidy (#51): which of the bot's own music messages are still up, so a new one can remove the old
//! ones. In the database, so what a restart leaves behind is removed too. Only messages the bot sent are ever noted.

use rusqlite::{Connection, params};

/// The table (migration 3).
pub const MIGRATION: &str = "CREATE TABLE music_messages (
    message INTEGER PRIMARY KEY,
    channel INTEGER NOT NULL,
    guild INTEGER NOT NULL,
    kind TEXT NOT NULL
);";

/// A kind of music message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The answer to a command, like "Added ...".
    Reply,
    /// A song that couldn't be played.
    Notice,
    /// The player with its buttons.
    Player,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::Notice => "notice",
            Self::Player => "player",
        }
    }

    /// What a new message of this kind makes out of date. A new song leaves a notice up: it often follows within
    /// seconds, before anyone has read it.
    fn replaces(self) -> [Self; 2] {
        match self {
            Self::Reply => [Self::Reply, Self::Notice],
            Self::Notice => [Self::Notice, Self::Notice],
            Self::Player => [Self::Player, Self::Reply],
        }
    }
}

/// A message: its channel and its ID.
pub type Place = (u64, u64);

fn place(row: &rusqlite::Row<'_>) -> rusqlite::Result<Place> {
    Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64))
}

/// Notes a new message and returns the ones to delete for it.
pub fn replace(conn: &mut Connection, guild: u64, kind: Kind, new: Place) -> rusqlite::Result<Vec<Place>> {
    let tx = conn.transaction()?;
    let [a, b] = kind.replaces().map(Kind::name);
    let old = tx
        .prepare("DELETE FROM music_messages WHERE guild = ?1 AND kind IN (?2, ?3) RETURNING channel, message")?
        .query_map(params![guild as i64, a, b], place)?
        .collect::<rusqlite::Result<_>>()?;
    tx.execute(
        "INSERT OR REPLACE INTO music_messages (message, channel, guild, kind) VALUES (?1, ?2, ?3, ?4)",
        params![new.1 as i64, new.0 as i64, guild as i64, kind.name()],
    )?;
    tx.commit()?;
    Ok(old)
}

/// Forgets every message in one server, or in all of them (`None`), and returns them to be deleted.
pub fn clear(conn: &mut Connection, guild: Option<u64>) -> rusqlite::Result<Vec<Place>> {
    conn.prepare("DELETE FROM music_messages WHERE ?1 IS NULL OR guild = ?1 RETURNING channel, message")?
        .query_map(params![guild.map(|g| g as i64)], place)?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION).unwrap();
        conn
    }

    #[test]
    fn a_reply_replaces_the_reply_and_notice_before_it_but_not_the_player() {
        let mut conn = db();
        assert_eq!(replace(&mut conn, 1, Kind::Player, (9, 100)).unwrap(), []);
        assert_eq!(replace(&mut conn, 1, Kind::Reply, (9, 101)).unwrap(), []);
        assert_eq!(replace(&mut conn, 1, Kind::Notice, (9, 102)).unwrap(), []);
        assert_eq!(
            replace(&mut conn, 1, Kind::Reply, (9, 103)).unwrap(),
            [(9, 101), (9, 102)]
        );
        assert_eq!(clear(&mut conn, Some(1)).unwrap(), [(9, 100), (9, 103)]);
    }

    #[test]
    fn a_new_song_replaces_the_player_and_replies_but_leaves_a_notice() {
        let mut conn = db();
        replace(&mut conn, 1, Kind::Player, (9, 100)).unwrap();
        replace(&mut conn, 1, Kind::Reply, (8, 101)).unwrap();
        replace(&mut conn, 1, Kind::Notice, (9, 102)).unwrap();
        assert_eq!(
            replace(&mut conn, 1, Kind::Player, (9, 103)).unwrap(),
            [(9, 100), (8, 101)]
        );
        assert_eq!(clear(&mut conn, Some(1)).unwrap(), [(9, 102), (9, 103)]);
    }

    #[test]
    fn servers_are_kept_apart() {
        let mut conn = db();
        replace(&mut conn, 1, Kind::Reply, (9, 100)).unwrap();
        assert_eq!(replace(&mut conn, 2, Kind::Reply, (7, 200)).unwrap(), []);
        assert_eq!(clear(&mut conn, Some(2)).unwrap(), [(7, 200)]);
        assert_eq!(
            clear(&mut conn, None).unwrap(),
            [(9, 100)],
            "a restart clears every server"
        );
        assert_eq!(clear(&mut conn, None).unwrap(), []);
    }

    #[test]
    fn the_largest_ids_survive() {
        let mut conn = db();
        replace(&mut conn, u64::MAX, Kind::Reply, (u64::MAX - 1, u64::MAX - 2)).unwrap();
        assert_eq!(
            clear(&mut conn, Some(u64::MAX)).unwrap(),
            [(u64::MAX - 1, u64::MAX - 2)]
        );
    }
}
