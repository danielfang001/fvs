//! The database: one SQLite file per eval run, in WAL mode so several engine
//! runs of the same eval can write at once.

pub mod eval;
pub mod events;
pub mod example;
pub mod export;
pub mod fork;
pub mod graph;
pub mod report;
pub mod results;

use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;
use std::path::Path;
use std::time::Duration;

pub type Pool = SqlitePool;

/// A clock time as ISO, UTC, to the millisecond. Take it when something starts:
/// durations are measured on a clock that stops while the machine sleeps, so
/// "end minus duration" is not the start time.
pub fn iso(t: std::time::SystemTime) -> String {
    export::iso_ms(t)
}

/// Open (creating if needed) the database at `path` and apply migrations.
pub async fn open(path: &Path) -> Result<Pool> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(30));
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(opts)
        .await
        .with_context(|| format!("opening {}", path.display()))?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn opens_in_wal_mode_and_migrates() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open(&dir.path().join("fvs.db")).await.unwrap();
        let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode").fetch_one(&pool).await.unwrap();
        assert_eq!(mode, "wal");
        sqlx::query("INSERT INTO runs (id, condition, repeat_index, engine_commit, config) VALUES ('r1', 'full', 0, 'abc', '{}')")
            .execute(&pool)
            .await
            .unwrap();
        // Checks reject unknown conditions.
        let bad = sqlx::query("INSERT INTO runs (id, condition, repeat_index, engine_commit, config) VALUES ('r2', 'other', 0, 'abc', '{}')")
            .execute(&pool)
            .await;
        assert!(bad.is_err());
    }
}
