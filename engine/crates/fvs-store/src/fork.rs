//! Checkpoints and forks of a run, for the eval harness.
//!
//! A mutant of PR k (or a spec mutation of PR k's proposal) must run against
//! the graph as it stood after PR k - 1, without touching the run it came
//! from. A checkpoint saves the database right after a PR is admitted and
//! reviewed; a fork copies a checkpoint into its own eval folder, so the copy
//! has its own database, graph repo and agent work folders.

use crate::Pool;
use anyhow::{bail, Result};
use std::path::Path;

/// Copy the database at `pool` to `dst` (a consistent copy even while other
/// runs write).
pub async fn copy_db(pool: &Pool, dst: &Path) -> Result<()> {
    if dst.exists() {
        std::fs::remove_file(dst)?;
    }
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d)?;
    }
    sqlx::query("VACUUM INTO ?").bind(dst.to_string_lossy().to_string()).execute(pool).await?;
    Ok(())
}

/// The highest PR of `run` that was admitted, if no later PR has started and
/// nothing admitted waits for review (a checkpoint taken then is the graph
/// "after PR k").
pub async fn settled_pr(pool: &Pool, run: &str) -> Result<i64> {
    let admitted: Option<i64> = sqlx::query_scalar("SELECT MAX(pr) FROM pr_runs WHERE run_id = ? AND status = 'admitted'").bind(run).fetch_one(pool).await?;
    let Some(k) = admitted else { bail!("run {run} has no admitted PR yet") };
    let later: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pr_runs WHERE run_id = ? AND pr > ?").bind(run).bind(k).fetch_one(pool).await?;
    if later > 0 {
        bail!("run {run} has already started a PR after {k}; checkpoint before the next PR starts");
    }
    let waiting: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM nodes WHERE run_id = ? AND kind IN ('spec', 'observation') AND status NOT IN ('locked', 'superseded', 'rejected')",
    )
    .bind(run)
    .fetch_one(pool)
    .await?;
    if waiting > 0 {
        bail!("run {run}: {waiting} specs or observation functions still wait for review");
    }
    Ok(k)
}

/// In a fork's database, drop every row of `run` from PRs after `k`: a
/// checkpoint is taken before the next PR starts, so this only matters when
/// a fork is made from a database that has moved on.
pub async fn trim_after(pool: &Pool, run: &str, k: i64) -> Result<()> {
    let tables: Vec<(String,)> = sqlx::query_as("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_sqlx%'")
        .fetch_all(pool)
        .await?;
    let later = "SELECT id FROM pr_runs WHERE run_id = ?1 AND pr > ?2";
    let mut tx = pool.begin().await?;
    sqlx::query("PRAGMA defer_foreign_keys = ON").execute(&mut *tx).await?;
    let gone = format!("SELECT id FROM nodes WHERE pr_run_id IN ({later})");
    sqlx::query(&format!("DELETE FROM edges WHERE src IN ({gone}) OR dst IN ({gone})")).bind(run).bind(k).execute(&mut *tx).await?;
    // A spec a later PR replaced is locked again.
    sqlx::query(&format!("UPDATE nodes SET status = 'locked', superseded_by = NULL WHERE superseded_by IN ({gone})")).bind(run).bind(k).execute(&mut *tx).await?;
    for (t,) in &tables {
        let cols: Vec<(String,)> = sqlx::query_as(&format!("SELECT name FROM pragma_table_info('{t}')")).fetch_all(&mut *tx).await?;
        let has = |c: &str| cols.iter().any(|(n,)| n == c);
        if t == "pr_runs" {
            continue;
        }
        if has("pr_run_id") {
            sqlx::query(&format!("DELETE FROM {t} WHERE pr_run_id IN ({later})")).bind(run).bind(k).execute(&mut *tx).await?;
        } else if has("run_id") && has("pr") {
            sqlx::query(&format!("DELETE FROM {t} WHERE run_id = ?1 AND pr > ?2")).bind(run).bind(k).execute(&mut *tx).await?;
        }
    }
    sqlx::query("DELETE FROM pr_runs WHERE run_id = ?1 AND pr > ?2").bind(run).bind(k).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
