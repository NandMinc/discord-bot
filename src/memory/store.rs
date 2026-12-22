//! Her memory in the database: plain functions over a connection, days passed in.

use chrono::{Duration, NaiveDate};
use rusqlite::{Connection, OptionalExtension, params};

use super::{Change, Known, Memory, New, Note, Order, RECENT_DAYS, SERVER_NOTES, room_for};

/// The tables (migration 5). Days are `YYYY-MM-DD`, so they sort as text. A note without a user is the server's.
pub const MIGRATION: &str = "CREATE TABLE memory_people (
    guild INTEGER NOT NULL,
    user INTEGER NOT NULL,
    first TEXT,
    last TEXT,
    off INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (guild, user)
);
CREATE TABLE memory_days (
    guild INTEGER NOT NULL,
    user INTEGER NOT NULL,
    day TEXT NOT NULL,
    PRIMARY KEY (guild, user, day)
);
CREATE TABLE memory_notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    guild INTEGER NOT NULL,
    user INTEGER,
    text TEXT NOT NULL,
    until TEXT
);
CREATE INDEX memory_notes_of ON memory_notes (guild, user);";

/// The last day that counts as recent.
fn recent(today: NaiveDate) -> String {
    (today - Duration::days(RECENT_DAYS - 1)).to_string()
}

fn notes(conn: &Connection, guild: u64, user: Option<u64>) -> rusqlite::Result<Vec<Note>> {
    conn.prepare("SELECT id, text FROM memory_notes WHERE guild = ?1 AND user IS ?2 ORDER BY id")?
        .query_map(params![guild as i64, user.map(|u| u as i64)], |row| {
            Ok(Note {
                id: row.get(0)?,
                text: row.get(1)?,
            })
        })?
        .collect()
}

/// What she remembers for `user`'s question, from before it; then notes that they talked today.
pub fn recall(conn: &mut Connection, guild: u64, user: u64, today: NaiveDate) -> rusqlite::Result<Memory> {
    let tx = conn.transaction()?;
    let (g, u, day) = (guild as i64, user as i64, today.to_string());
    tx.execute("DELETE FROM memory_notes WHERE until < ?1", [&day])?;
    tx.execute("DELETE FROM memory_days WHERE day < ?1", [recent(today)])?;
    let person: Option<(Option<String>, Option<String>, bool)> = tx
        .query_row(
            "SELECT first, last, off FROM memory_people WHERE guild = ?1 AND user = ?2",
            [g, u],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let off = person.as_ref().is_some_and(|p| p.2);
    let mut memory = Memory {
        off,
        server: notes(&tx, guild, None)?,
        ..Memory::default()
    };
    if !off {
        let days: i64 = tx.query_row(
            "SELECT COUNT(*) FROM memory_days WHERE guild = ?1 AND user = ?2",
            [g, u],
            |row| row.get(0),
        )?;
        memory.known = person.and_then(|(first, last, _)| {
            Some(Known {
                first: first?.parse().ok()?,
                last: last?.parse().ok()?,
                days: days as usize,
            })
        });
        memory.person = notes(&tx, guild, Some(user))?;
        tx.execute(
            "INSERT INTO memory_people (guild, user, first, last) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (guild, user) DO UPDATE SET first = COALESCE(first, ?3), last = ?3",
            params![g, u, day],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO memory_days (guild, user, day) VALUES (?1, ?2, ?3)",
            params![g, u, day],
        )?;
    }
    tx.commit()?;
    Ok(memory)
}

/// Saves and forgets what an answer asked for. Only this server's notes, and only this person's or the server's, can
/// go. When there's no room, the oldest note makes way.
pub fn apply(conn: &mut Connection, guild: u64, user: u64, change: &Change) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let (g, u) = (guild as i64, user as i64);
    // They may have asked her to stop while the AI was still answering.
    let off: Option<bool> = tx
        .query_row(
            "SELECT off FROM memory_people WHERE guild = ?1 AND user = ?2",
            [g, u],
            |row| row.get(0),
        )
        .optional()?;
    // No row: they said "forget everything" in the meantime.
    if off != Some(false) {
        return Ok(());
    }
    for id in &change.forget {
        tx.execute(
            "DELETE FROM memory_notes WHERE id = ?1 AND guild = ?2 AND (user IS NULL OR user = ?3)",
            [*id, g, u],
        )?;
    }
    let days: i64 = tx.query_row(
        "SELECT COUNT(*) FROM memory_days WHERE guild = ?1 AND user = ?2",
        [g, u],
        |row| row.get(0),
    )?;
    add(&tx, guild, Some(user), &change.person, room_for(days as usize))?;
    add(&tx, guild, None, &change.server, SERVER_NOTES)?;
    tx.commit()
}

fn add(conn: &Connection, guild: u64, user: Option<u64>, new: &[New], room: usize) -> rusqlite::Result<()> {
    let (g, u) = (guild as i64, user.map(|u| u as i64));
    for note in new {
        // One out, one in: someone who talks less than before keeps what she already knows.
        if notes(conn, guild, user)?.len() >= room {
            conn.execute(
                "DELETE FROM memory_notes WHERE id =
                 (SELECT MIN(id) FROM memory_notes WHERE guild = ?1 AND user IS ?2)",
                params![g, u],
            )?;
        }
        conn.execute(
            "INSERT INTO memory_notes (guild, user, text, until) VALUES (?1, ?2, ?3, ?4)",
            params![g, u, note.text, note.until.map(|d| d.to_string())],
        )?;
    }
    Ok(())
}

/// Carries out an [`Order`] for one person in one server.
pub fn obey(conn: &mut Connection, guild: u64, user: u64, order: Order) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let who = [guild as i64, user as i64];
    match order {
        Order::Start => {
            tx.execute("UPDATE memory_people SET off = 0 WHERE guild = ?1 AND user = ?2", who)?;
        }
        Order::ForgetAll | Order::Stop => {
            tx.execute("DELETE FROM memory_notes WHERE guild = ?1 AND user = ?2", who)?;
            tx.execute("DELETE FROM memory_days WHERE guild = ?1 AND user = ?2", who)?;
            // Someone who said "don't remember me" and later "forget everything" still isn't to be remembered.
            tx.execute(
                "DELETE FROM memory_people WHERE guild = ?1 AND user = ?2 AND off = 0",
                who,
            )?;
            if order == Order::Stop {
                tx.execute(
                    "INSERT OR REPLACE INTO memory_people (guild, user, off) VALUES (?1, ?2, 1)",
                    who,
                )?;
            }
        }
    }
    tx.commit()
}
