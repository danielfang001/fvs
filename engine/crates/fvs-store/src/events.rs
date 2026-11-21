//! The live view's event log (DESIGN.md, Graph API and live view): what a run is doing, one row
//! per moment, for a person watching. The engine writes it and never reads it.

use crate::Pool;
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use sqlx::Row;

#[derive(Serialize, Clone, Debug)]
pub struct Event {
    pub id: i64,
    pub pr: Option<u32>,
    pub at: String,
    pub kind: String,
    pub data: Value,
}

pub async fn add(pool: &Pool, run: &str, pr: Option<u32>, kind: &str, data: Value) -> Result<()> {
    sqlx::query("INSERT INTO events (run_id, pr, kind, data) VALUES (?, ?, ?, ?)")
        .bind(run).bind(pr).bind(kind).bind(data.to_string())
        .execute(pool).await?;
    Ok(())
}

/// Events after `after`, oldest first, at most `limit` (capped at 2000).
pub async fn after(pool: &Pool, run: &str, after: i64, limit: u32) -> Result<Vec<Event>> {
    let rows = sqlx::query("SELECT id, pr, at, kind, data FROM events WHERE run_id = ? AND id > ? ORDER BY id LIMIT ?")
        .bind(run).bind(after).bind(limit.clamp(1, 2000))
        .fetch_all(pool).await?;
    Ok(rows
        .iter()
        .map(|r| Event {
            id: r.get("id"),
            pr: r.get("pr"),
            at: r.get("at"),
            kind: r.get("kind"),
            data: serde_json::from_str(&r.get::<String, _>("data")).unwrap_or(Value::Null),
        })
        .collect())
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Active {
    pub pr: Option<u32>,
    /// `None` after `run_started` and before the first stage.
    pub stage: Option<String>,
    pub round: u32,
    pub since: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PrStatus {
    pub pr: u32,
    /// `running`, `admitted`, `failed` or `error`.
    pub status: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub wall_seconds: Option<f64>,
    pub usd: f64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub run: String,
    pub active: Option<Active>,
    pub prs: Vec<PrStatus>,
    pub last_event_id: i64,
}

pub async fn last_id(pool: &Pool, run: &str) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM events WHERE run_id = ?").bind(run).fetch_one(pool).await?)
}

pub async fn status(pool: &Pool, run: &str) -> Result<Status> {
    let last_event_id = last_id(pool, run).await?;
    // A PR is active from its `run_started` until its `run_finished`, including
    // the moments between two stages, so the live view doesn't blink.
    let last_run = sqlx::query("SELECT id, kind FROM events WHERE run_id = ? AND kind IN ('run_started', 'run_finished') ORDER BY id DESC LIMIT 1")
        .bind(run).fetch_optional(pool).await?;
    let open_from = last_run.filter(|r| r.get::<String, _>("kind") == "run_started").map(|r| r.get::<i64, _>("id"));
    let last = match open_from {
        None => None,
        Some(from) => sqlx::query("SELECT pr, at, kind, data FROM events WHERE run_id = ? AND id >= ? AND kind IN ('run_started', 'stage_started') ORDER BY id DESC LIMIT 1")
            .bind(run).bind(from).fetch_optional(pool).await?,
    };
    let active = last.map(|r| {
        let data: Value = serde_json::from_str(&r.get::<String, _>("data")).unwrap_or(Value::Null);
        let started = r.get::<String, _>("kind") == "stage_started";
        Active {
            pr: r.get("pr"),
            stage: if started { data["stage"].as_str().map(str::to_string) } else { None },
            round: if started { data["round"].as_u64().unwrap_or(0) as u32 } else { 0 },
            since: r.get("at"),
        }
    });
    let prs = sqlx::query(
        "SELECT p.pr, p.status, p.started_at, p.finished_at, p.wall_seconds,
           (SELECT COALESCE(SUM(usd), 0.0) FROM llm_calls l WHERE l.pr_run_id = p.id AND l.cache_hit = 0) AS usd,
           (SELECT MIN(at) FROM events e WHERE e.run_id = p.run_id AND e.pr = p.pr AND e.kind = 'run_started') AS first_event
         FROM pr_runs p WHERE p.run_id = ? ORDER BY p.id",
    )
    .bind(run).fetch_all(pool).await?
    .iter()
    .map(|r| {
        let raw: String = r.get("status");
        let wall: Option<f64> = r.get("wall_seconds");
        PrStatus {
            pr: r.get("pr"),
            // A PR row is 'pending' from creation until it admits, fails or errors.
            status: if raw == "pending" { "running".into() } else { raw },
            started_at: r.get::<Option<String>, _>("started_at").or(r.get("first_event")),
            finished_at: r.get("finished_at"),
            wall_seconds: wall,
            usd: r.get("usd"),
        }
    })
    .collect();
    Ok(Status { run: run.to_string(), active, prs, last_event_id })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn events_and_status() {
        let d = tempfile::tempdir().unwrap();
        let pool = crate::open(&d.path().join("fvs.db")).await.unwrap();
        crate::graph::add_run(&pool, "r", "full", 0, "x", "{}").await.unwrap();
        let s = status(&pool, "r").await.unwrap();
        assert!(s.active.is_none() && s.prs.is_empty() && s.last_event_id == 0);

        add(&pool, "r", Some(1), "run_started", json!({"variant": "correct", "model": "m"})).await.unwrap();
        add(&pool, "r", Some(1), "stage_started", json!({"stage": "specs", "round": 1})).await.unwrap();
        add(&pool, "r", Some(1), "agent_tool", json!({"stage": "specs", "round": 1, "tool": "Edit", "target": "Graph/Specs/PR01.lean"})).await.unwrap();
        let s = status(&pool, "r").await.unwrap();
        let a = s.active.unwrap();
        assert_eq!((a.pr, a.stage.as_deref(), a.round), (Some(1), Some("specs"), 1));
        assert_eq!(s.last_event_id, 3);

        let evs = after(&pool, "r", 1, 500).await.unwrap();
        assert_eq!(evs.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["stage_started", "agent_tool"]);
        assert_eq!(evs[1].data["target"], "Graph/Specs/PR01.lean");
        assert_eq!(after(&pool, "r", 0, 1).await.unwrap().len(), 1);

        // Between stages the PR is still active, on the stage it last started.
        add(&pool, "r", Some(1), "stage_finished", json!({"stage": "specs", "ok": true})).await.unwrap();
        let a = status(&pool, "r").await.unwrap().active.unwrap();
        assert_eq!((a.pr, a.stage.as_deref()), (Some(1), Some("specs")));

        add(&pool, "r", Some(1), "run_finished", json!({"status": "admitted", "seconds": 1.0, "usd": 0.0})).await.unwrap();
        assert!(status(&pool, "r").await.unwrap().active.is_none());
    }
}
