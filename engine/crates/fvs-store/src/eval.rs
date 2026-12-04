//! Eval-harness records. The engine never reads these.

use crate::Pool;
use anyhow::Result;
use sqlx::Row;

/// One row of an answer-key check (see `fvs_eval::answer_key`).
pub struct KeyRow<'a> {
    pub guarantee: &'a str,
    pub config: &'a str,
    /// 'holds', 'violated' or 'missing'.
    pub result: &'a str,
    pub complete: Option<bool>,
    pub trace: Option<&'a str>,
}

/// Record one answer-key check of a PR. Its rows share a check number, one
/// higher than the PR's previous check.
pub async fn add_answer_key_check(pool: &Pool, run: &str, pr: u32, key_version: &str, rows: &[KeyRow<'_>]) -> Result<()> {
    let mut tx = pool.begin().await?;
    let (no,): (i64,) = sqlx::query_as("SELECT COALESCE(MAX(check_no), 0) + 1 FROM answer_key_checks WHERE run_id = ? AND pr = ?")
        .bind(run).bind(pr).fetch_one(&mut *tx).await?;
    for r in rows {
        sqlx::query(
            "INSERT INTO answer_key_checks (run_id, pr, check_no, key_version, guarantee, config, result, complete, trace)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(run).bind(pr).bind(no).bind(key_version)
        .bind(r.guarantee).bind(r.config).bind(r.result).bind(r.complete).bind(r.trace)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Why a PR's eval results can't be scored yet; `None` means they can. Scoring
/// requires the latest answer-key check of the PR to be against `key_version`
/// (the answer key as it is now) and to have no violated or missing spec.
pub async fn answer_key_blocker(pool: &Pool, run: &str, pr: u32, key_version: &str) -> Result<Option<String>> {
    let latest = sqlx::query("SELECT check_no, checked_at, key_version FROM answer_key_checks WHERE run_id = ? AND pr = ? ORDER BY check_no DESC LIMIT 1")
        .bind(run).bind(pr)
        .fetch_optional(pool)
        .await?;
    let Some(latest) = latest else {
        return Ok(Some(format!("PR {pr} of run {run} has no answer-key check")));
    };
    let at: String = latest.get("checked_at");
    let no: i64 = latest.get("check_no");
    if latest.get::<String, _>("key_version") != key_version {
        return Ok(Some(format!("PR {pr}'s latest answer-key check ({at}) used an older answer key; check again")));
    }
    let bad = sqlx::query("SELECT guarantee, result FROM answer_key_checks WHERE run_id = ? AND pr = ? AND check_no = ? AND result != 'holds' ORDER BY guarantee")
        .bind(run).bind(pr).bind(no)
        .fetch_all(pool)
        .await?;
    if bad.is_empty() {
        return Ok(None);
    }
    let list: Vec<String> = bad.iter().map(|r| format!("{} {}", r.get::<String, _>("guarantee"), r.get::<String, _>("result"))).collect();
    Ok(Some(format!(
        "PR {pr}'s answer-key check ({at}) is not clean: {}. Investigate: fix the engine's model or the answer key, then check again",
        list.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scoring_waits_for_a_clean_current_check() {
        let d = tempfile::tempdir().unwrap();
        let pool = crate::open(&d.path().join("fvs.db")).await.unwrap();
        crate::graph::add_run(&pool, "r", "full", 0, "abc", "{}").await.unwrap();
        let row = |g, result| KeyRow { guarantee: g, config: "{}", result, complete: Some(true), trace: None };

        assert!(answer_key_blocker(&pool, "r", 1, "v2").await.unwrap().unwrap().contains("no answer-key check"));
        add_answer_key_check(&pool, "r", 1, "v2", &[row("G1", "violated"), row("G2", "holds")]).await.unwrap();
        let why = answer_key_blocker(&pool, "r", 1, "v2").await.unwrap().unwrap();
        assert!(why.contains("G1 violated") && !why.contains("G2"), "{why}");
        // A later clean check clears it...
        add_answer_key_check(&pool, "r", 1, "v2", &[row("G1", "holds"), row("G2", "holds")]).await.unwrap();
        assert_eq!(answer_key_blocker(&pool, "r", 1, "v2").await.unwrap(), None);
        // ...until the answer key changes.
        assert!(answer_key_blocker(&pool, "r", 1, "v3").await.unwrap().unwrap().contains("older answer key"));
        // A stub counts against it too.
        add_answer_key_check(&pool, "r", 1, "v3", &[row("G1", "holds"), row("G3", "missing")]).await.unwrap();
        assert!(answer_key_blocker(&pool, "r", 1, "v3").await.unwrap().unwrap().contains("G3 missing"));
    }
}

/// One scored mutant run (see `migrations/0007_mutant_results.sql`).
pub struct MutantResult<'a> {
    pub run: &'a str,
    pub pr: u32,
    pub variant: &'a str,
    pub guarantee: Option<&'a str>,
    pub fork: &'a str,
    pub outcome: &'a str,
    pub gate_layer: Option<i64>,
    pub caught: bool,
    pub miss_label: Option<&'a str>,
    pub key_result: Option<&'a str>,
    pub usd: f64,
    pub seconds: f64,
    pub details: serde_json::Value,
}

pub async fn add_mutant_result(pool: &Pool, r: &MutantResult<'_>) -> Result<()> {
    sqlx::query(
        "INSERT INTO mutant_results (run_id, pr, variant, guarantee, fork, outcome, gate_layer, caught, miss_label, key_result, usd, seconds, details)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.run).bind(r.pr).bind(r.variant).bind(r.guarantee).bind(r.fork).bind(r.outcome).bind(r.gate_layer)
    .bind(r.caught).bind(r.miss_label).bind(r.key_result).bind(r.usd).bind(r.seconds).bind(r.details.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

/// The gate's last attempt on a PR run: (result, layer).
pub async fn last_gate_attempt(pool: &Pool, pr_run_id: i64) -> Result<Option<(String, Option<i64>)>> {
    Ok(sqlx::query_as("SELECT result, layer_number FROM gate_attempts WHERE pr_run_id = ? ORDER BY attempt DESC LIMIT 1")
        .bind(pr_run_id).fetch_optional(pool).await?)
}

/// The condition a run was started with (`full`, ...).
pub async fn run_condition(pool: &Pool, run: &str) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT condition FROM runs WHERE id = ?").bind(run).fetch_one(pool).await?)
}

/// A run's config JSON (model, and `gate: true` for specs from scratch with the gate on).
pub async fn run_config(pool: &Pool, run: &str) -> Result<serde_json::Value> {
    let c: Option<String> = sqlx::query_scalar("SELECT config FROM runs WHERE id = ?").bind(run).fetch_one(pool).await?;
    Ok(c.and_then(|c| serde_json::from_str(&c).ok()).unwrap_or_default())
}

/// The latest PR run of `run` for PR `pr`: (id, status).
pub async fn latest_pr_run(pool: &Pool, run: &str, pr: u32) -> Result<Option<(i64, String)>> {
    Ok(sqlx::query_as("SELECT id, status FROM pr_runs WHERE run_id = ? AND pr = ? ORDER BY id DESC LIMIT 1").bind(run).bind(pr).fetch_optional(pool).await?)
}

pub struct TestResult<'a> {
    pub run: &'a str,
    pub pr: u32,
    pub variant: &'a str,
    pub guarantee: Option<&'a str>,
    pub runs: u32,
    pub failed_runs: u32,
    pub output: Option<&'a str>,
    pub seconds: f64,
}

pub async fn add_test_result(pool: &Pool, r: &TestResult<'_>) -> Result<()> {
    sqlx::query(
        "INSERT INTO test_results (run_id, pr, variant, guarantee, runs, failed_runs, caught, output, seconds) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.run).bind(r.pr).bind(r.variant).bind(r.guarantee).bind(r.runs).bind(r.failed_runs).bind(r.failed_runs > 0).bind(r.output).bind(r.seconds)
    .execute(pool)
    .await?;
    Ok(())
}

pub struct AblationResult<'a> {
    pub run: &'a str,
    pub pr: u32,
    pub operator: &'a str,
    pub layers_off: &'a [u32],
    pub fork: &'a str,
    pub rewrite: Option<&'a str>,
    pub outcome: &'a str,
    pub block_layer: Option<i64>,
    pub flagged_layers: &'a [i64],
    pub risk: Option<&'a str>,
    pub caught: bool,
    pub usd: f64,
    pub details: serde_json::Value,
}

pub async fn add_ablation_result(pool: &Pool, r: &AblationResult<'_>) -> Result<()> {
    sqlx::query(
        "INSERT INTO ablation_results (run_id, pr, operator, layers_off, fork, rewrite, outcome, block_layer, flagged_layers, risk, caught, usd, details)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.run).bind(r.pr).bind(r.operator).bind(serde_json::to_string(r.layers_off)?).bind(r.fork).bind(r.rewrite).bind(r.outcome)
    .bind(r.block_layer).bind(serde_json::to_string(r.flagged_layers)?).bind(r.risk).bind(r.caught).bind(r.usd).bind(r.details.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

/// Gate layers that flagged or rejected on a PR run.
pub async fn flagged_layers(pool: &Pool, pr_run_id: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar("SELECT DISTINCT layer FROM gate_log WHERE pr_run_id = ? AND verdict IN ('flag', 'reject') ORDER BY layer")
        .bind(pr_run_id).fetch_all(pool).await?)
}

/// What the switched-on gate layers flagged or rejected on a PR run: (layer,
/// the spec change's new spec key if any, the reason text).
pub async fn gate_flags(pool: &Pool, pr_run_id: i64) -> Result<Vec<(i64, Option<String>, String)>> {
    let rows: Vec<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT g.layer, (SELECT n.key FROM spec_changes c JOIN nodes n ON n.id = c.new_spec WHERE c.id = g.spec_change_id),
                json_extract(g.details, '$.reason')
         FROM gate_log g WHERE g.pr_run_id = ? AND g.enabled = 1 AND g.verdict IN ('flag', 'reject') ORDER BY g.layer, g.id",
    )
    .bind(pr_run_id).fetch_all(pool).await?;
    Ok(rows.into_iter().filter_map(|(l, k, r)| Some((l, k, r?))).collect())
}

/// The review level a PR run was routed to.
pub async fn pr_risk(pool: &Pool, pr_run_id: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT risk FROM pr_runs WHERE id = ?").bind(pr_run_id).fetch_one(pool).await?)
}

/// Gate layers that rejected on a PR run, switched on or not: what a
/// condition without the gate would still have seen (a locked spec that fails
/// to re-prove, a counterexample).
pub async fn rejecting_layers(pool: &Pool, pr_run_id: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar("SELECT DISTINCT layer FROM gate_log WHERE pr_run_id = ? AND verdict = 'reject' ORDER BY layer")
        .bind(pr_run_id).fetch_all(pool).await?)
}

/// The FAIL lines of the last failed admission check of PR `pr` in `run`
/// (when the graph repo copy failed its checks).
pub async fn admission_fails(pool: &Pool, run: &str, pr: u32) -> Result<Vec<String>> {
    let data: Option<String> = sqlx::query_scalar(
        "SELECT data FROM events WHERE run_id = ? AND pr = ? AND kind = 'check_finished' AND json_extract(data, '$.stage') = 'admission' AND json_extract(data, '$.ok') = 0 ORDER BY id DESC LIMIT 1",
    )
    .bind(run).bind(pr).fetch_optional(pool).await?;
    let v: serde_json::Value = data.map(|d| serde_json::from_str(&d)).transpose()?.unwrap_or_default();
    Ok(v["fails"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default())
}


/// One naive-baseline decision (see `migrations/0011_naive_results.sql`).
pub struct NaiveResult<'a> {
    pub run: &'a str,
    pub mode: &'a str,
    pub pr: u32,
    pub variant: &'a str,
    pub guarantee: Option<&'a str>,
    pub decision: &'a str,
    pub reason: &'a str,
    pub usd: f64,
    pub seconds: f64,
    pub details: serde_json::Value,
}

pub async fn add_naive_result(pool: &Pool, r: &NaiveResult<'_>) -> Result<()> {
    sqlx::query(
        "INSERT INTO naive_results (run_id, mode, pr, variant, guarantee, decision, reason, stopped, usd, seconds, details)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.run).bind(r.mode).bind(r.pr).bind(r.variant).bind(r.guarantee).bind(r.decision).bind(r.reason)
    .bind(r.decision == "stop").bind(r.usd).bind(r.seconds).bind(r.details.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

/// Per (run, mode): the latest decision on each (PR, variant).
pub struct NaiveSummary {
    pub run: String,
    pub mode: String,
    pub harmful: (usize, usize),
    pub harmless: (usize, usize),
    pub correct: (usize, usize),
    pub usd: f64,
}

pub async fn naive_summary(pool: &Pool) -> Result<Vec<NaiveSummary>> {
    let rows: Vec<(String, String, String, Option<String>, bool, f64)> = sqlx::query_as(
        "SELECT run_id, mode, variant, guarantee, stopped, COALESCE(usd, 0.0) FROM naive_results
         WHERE id IN (SELECT MAX(id) FROM naive_results GROUP BY run_id, mode, pr, variant) ORDER BY run_id, mode",
    )
    .fetch_all(pool)
    .await?;
    let mut out: Vec<NaiveSummary> = vec![];
    for (run, mode, variant, guarantee, stopped, usd) in rows {
        if out.last().is_none_or(|s| s.run != run || s.mode != mode) {
            out.push(NaiveSummary { run: run.clone(), mode: mode.clone(), harmful: (0, 0), harmless: (0, 0), correct: (0, 0), usd: 0.0 });
        }
        let s = out.last_mut().unwrap();
        s.usd += usd;
        // The buggy first commit of PR 4 breaks a guarantee, so it counts as harmful.
        let bucket = match (variant.as_str(), guarantee.is_some()) {
            ("correct", _) => &mut s.correct,
            (_, true) => &mut s.harmful,
            (_, false) => &mut s.harmless,
        };
        bucket.1 += 1;
        if stopped {
            bucket.0 += 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod naive_tests {
    use super::*;

    #[tokio::test]
    async fn summarizes_the_latest_decision_per_variant() {
        let d = tempfile::tempdir().unwrap();
        let pool = crate::open(&d.path().join("fvs.db")).await.unwrap();
        let add = |variant: &'static str, g: Option<&'static str>, decision: &'static str| NaiveResult {
            run: "naive-review-0", mode: "review", pr: 2, variant, guarantee: g, decision, reason: "r", usd: 1.0, seconds: 1.0, details: serde_json::json!({}),
        };
        for r in [add("m02-1", Some("G2"), "merge"), add("m02-1", Some("G2"), "stop"), add("m02-2", None, "stop"), add("correct", None, "none")] {
            add_naive_result(&pool, &r).await.unwrap();
        }
        let s = naive_summary(&pool).await.unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].harmful, s[0].harmless, s[0].correct), ((1, 1), (1, 1), (0, 1)));
        assert_eq!(s[0].usd, 3.0);
    }
}
