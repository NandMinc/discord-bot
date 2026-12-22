//! Per-server storage: one SQLite file (`DATABASE_PATH`), opened at startup and migrated to the newest schema.
//!
//! SQLite calls are short but blocking, so they run on tokio's blocking pool through [`Db::call`], never on the
//! async threads. One connection behind a mutex is plenty for one bot.
//!
//! **Changing the schema:** append a new entry to [`MIGRATIONS`]; never edit or reorder one that has shipped. The
//! database remembers how many it has applied (`PRAGMA user_version`).

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;

/// The schema, one step per entry, applied in order. Each feature adds its tables as a new entry.
const MIGRATIONS: &[&str] = &[
    // 1: nothing yet but the bookkeeping. Kept so the first real feature's tables are migration 2 and a database
    // made now upgrades cleanly.
    "SELECT 1;",
    // 2: roles (#8).
    crate::roles::MIGRATION,
    // 3: music's messages (#51).
    crate::music::chat::MIGRATION,
    // 4: music that carries on after a restart (#51).
    crate::music::session::MIGRATION,
    // 5: what the AI remembers about people and servers (#71).
    crate::memory::MIGRATION,
    // 6: each person's time zone (#92).
    crate::time::MIGRATION,
];

/// A handle to the database, cheap to clone.
#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

#[derive(Debug)]
pub enum DbError {
    Sqlite(rusqlite::Error),
    /// The database was written by a newer version of the bot (more migrations than this one knows).
    TooNew {
        found: usize,
        known: usize,
    },
    /// The blocking task panicked or was cancelled.
    Task(String),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "database error: {e}"),
            Self::TooNew { found, known } => write!(
                f,
                "the database is at schema version {found}, but this bot only knows {known}: it was written by a \
                 newer version"
            ),
            Self::Task(e) => write!(f, "database task failed: {e}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl Db {
    /// Opens (or creates) the database file and migrates it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        Self::setup(Connection::open(path)?)
    }

    /// A fresh database in memory, for tests.
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::setup(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn setup(mut conn: Connection) -> Result<Self, DbError> {
        // WAL: a crash mid-write can't corrupt the file, and reads don't wait on writes. A busy timeout covers the
        // rare overlap. Foreign keys are off by default in SQLite.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        migrate(&mut conn, MIGRATIONS)?;
        Ok(Self(Arc::new(Mutex::new(conn))))
    }

    /// Runs `f` with the connection on tokio's blocking pool.
    pub async fn call<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    {
        let conn = self.0.clone();
        tokio::task::spawn_blocking(move || {
            // A panic in an earlier call poisons the mutex; the connection itself is still fine to use.
            let mut conn = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            f(&mut conn)
        })
        .await
        .map_err(|e| DbError::Task(e.to_string()))?
        .map_err(DbError::from)
    }
}

/// Applies the migrations `conn` hasn't had yet, each in its own transaction with the version bump.
fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<(), DbError> {
    let applied: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    // A negative version can only come from someone else's file: treat it as too new rather than guess.
    let applied = usize::try_from(applied).unwrap_or(usize::MAX);
    if applied > migrations.len() {
        return Err(DbError::TooNew {
            found: applied,
            known: migrations.len(),
        });
    }
    for (i, sql) in migrations.iter().enumerate().skip(applied) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(conn: &Connection) -> i64 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap()
    }

    #[test]
    fn migrations_apply_in_order_once() {
        let mut conn = Connection::open_in_memory().unwrap();
        let steps = ["CREATE TABLE a (x INTEGER);", "INSERT INTO a VALUES (1);"];
        migrate(&mut conn, &steps).unwrap();
        assert_eq!(version(&conn), 2);
        // Running again changes nothing: the insert doesn't happen twice.
        migrate(&mut conn, &steps).unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM a", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn a_new_migration_applies_on_top_of_old_ones() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &["CREATE TABLE a (x INTEGER);"]).unwrap();
        migrate(
            &mut conn,
            &["CREATE TABLE a (x INTEGER);", "ALTER TABLE a ADD COLUMN y TEXT;"],
        )
        .unwrap();
        assert_eq!(version(&conn), 2);
        conn.execute("INSERT INTO a (x, y) VALUES (1, 'z')", []).unwrap();
    }

    #[test]
    fn a_failed_migration_rolls_back_and_keeps_the_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        let steps = [
            "CREATE TABLE a (x INTEGER);",
            "CREATE TABLE b (y INTEGER); NOT VALID SQL;",
        ];
        assert!(migrate(&mut conn, &steps).is_err());
        assert_eq!(version(&conn), 1);
        let b_exists: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = 'b'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(b_exists, 0, "the half-applied step must be rolled back");
    }

    #[test]
    fn a_database_from_a_newer_bot_is_refused() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 5).unwrap();
        assert!(matches!(
            migrate(&mut conn, &["SELECT 1;"]),
            Err(DbError::TooNew { found: 5, known: 1 })
        ));
    }

    #[test]
    fn a_file_database_keeps_its_data_across_opens() {
        let dir = std::env::temp_dir().join(format!("discord-bot-db-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let _ = std::fs::remove_file(&path);
        {
            let db = Db::open(&path).unwrap();
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            rt.block_on(db.call(|c| c.execute_batch("CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('kept');")))
                .unwrap();
        }
        let db = Db::open(&path).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let v: String = rt
            .block_on(db.call(|c| c.query_row("SELECT v FROM t", [], |r| r.get(0))))
            .unwrap();
        assert_eq!(v, "kept");
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn call_runs_on_the_blocking_pool_and_returns_the_result() {
        let db = Db::in_memory();
        let n: i64 = db
            .call(|c| c.query_row("SELECT 40 + 2", [], |r| r.get(0)))
            .await
            .unwrap();
        assert_eq!(n, 42);
    }
}
