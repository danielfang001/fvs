//! Writing the spec graph: runs, PR runs, nodes, edges, proof records, gate
//! attempts and reviews.
//!
//! Edges are checked when inserted, with the same rules the frontend's
//! `validate()` applies: both ends exist, `assumes` goes from an assumption to
//! a model, `observes` from a model to its observation, nothing admitted
//! depends on a blocked node or on a node from a later PR, and no cycles.

use crate::Pool;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use sqlx::Row;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Axiom,
    Model,
    Observation,
    Lemma,
    Spec,
}

/// The engine's own node status. `export` maps it to the frontend's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Not admitted yet; never exported.
    Draft,
    /// Proved; for specs and observations, waiting for review.
    Proved,
    /// Checked only up to a bound; for specs, waiting for review.
    Bounded,
    /// Reviewed and approved (specs, observations). Agents may reuse it, never edit it.
    Locked,
    /// Blocked at the gate or rejected in review.
    Rejected,
    /// A locked spec replaced through an approved spec change.
    Superseded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Proves,
    Assumes,
    Observes,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub kind: String, // ok | failed | pending | info
    pub text: String,
}

macro_rules! text_enum {
    ($t:ty { $($v:ident => $s:literal),* }) => {
        impl $t {
            pub fn as_str(&self) -> &'static str { match self { $(Self::$v => $s),* } }
            pub fn parse(s: &str) -> Result<Self> { match s { $($s => Ok(Self::$v),)* _ => bail!("unknown value {s}") } }
        }
    };
}
text_enum!(Kind { Axiom => "axiom", Model => "model", Observation => "observation", Lemma => "lemma", Spec => "spec" });
text_enum!(Status { Draft => "draft", Proved => "proved", Bounded => "bounded", Locked => "locked", Rejected => "rejected", Superseded => "superseded" });
text_enum!(EdgeKind { Proves => "proves", Assumes => "assumes", Observes => "observes" });

#[derive(Clone, Debug)]
pub struct NewNode {
    pub key: String,
    pub label: String,
    pub kind: Kind,
    pub level: Option<String>, // external | internal, specs only
    pub lean_name: Option<String>,
    pub file: Option<String>,
    pub statement: String,
    pub doc: String,
    pub doc_provenance: String, // human | model | model_confirmed
    pub preservation: bool,
    pub checks: Vec<Check>,
    pub status: Status,
    pub evidence: Option<String>, // proof | bounded | none
    /// `None` for axioms.
    pub introduced_pr: Option<u32>,
    pub pr_run_id: Option<i64>,
    pub blocked_reason: Option<String>,
}

impl NewNode {
    pub fn new(key: &str, kind: Kind, statement: &str) -> NewNode {
        NewNode {
            key: key.into(),
            label: key.into(),
            kind,
            level: None,
            lean_name: None,
            file: None,
            statement: statement.into(),
            doc: String::new(),
            doc_provenance: "model".into(),
            preservation: false,
            checks: vec![],
            status: Status::Draft,
            evidence: None,
            introduced_pr: None,
            pr_run_id: None,
            blocked_reason: None,
        }
    }
}

pub async fn add_run(pool: &Pool, id: &str, condition: &str, repeat: u32, engine_commit: &str, config: &str) -> Result<()> {
    sqlx::query("INSERT INTO runs (id, condition, repeat_index, engine_commit, config) VALUES (?, ?, ?, ?, ?)")
        .bind(id).bind(condition).bind(repeat).bind(engine_commit).bind(config)
        .execute(pool).await?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct NewPr {
    pub pr: u32,
    pub tag: String,
    pub base_tag: Option<String>,
    pub variant: String,
    pub kind: String, // initial | refactor | optimization | feature
    pub title: String,
    pub description: String,
}

pub async fn add_pr(pool: &Pool, run_id: &str, p: &NewPr) -> Result<i64> {
    let r = sqlx::query(
        "INSERT INTO pr_runs (run_id, pr, tag, base_tag, variant, pr_kind, title, description) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(run_id).bind(p.pr).bind(&p.tag).bind(&p.base_tag).bind(&p.variant).bind(&p.kind).bind(&p.title).bind(&p.description)
    .execute(pool).await?;
    Ok(r.last_insert_rowid())
}

pub async fn add_requirement(pool: &Pool, pr_run_id: i64, rid: &str, text: &str) -> Result<()> {
    sqlx::query("INSERT INTO requirements (pr_run_id, rid, text) VALUES (?, ?, ?)")
        .bind(pr_run_id).bind(rid).bind(text).execute(pool).await?;
    Ok(())
}

pub async fn set_pr_state(pool: &Pool, pr_run_id: i64, state: &str) -> Result<()> {
    sqlx::query("UPDATE pr_runs SET state = ? WHERE id = ?").bind(state).bind(pr_run_id).execute(pool).await?;
    Ok(())
}

pub async fn set_pr_review(pool: &Pool, pr_run_id: i64, reviewer: Option<&str>, summary: &str, lines: u32) -> Result<()> {
    sqlx::query("UPDATE pr_runs SET reviewer = ?, review_summary = ?, review_lines = ? WHERE id = ?")
        .bind(reviewer).bind(summary).bind(lines).bind(pr_run_id).execute(pool).await?;
    Ok(())
}

pub async fn pr_review_summary(pool: &Pool, pr_run_id: i64) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT review_summary FROM pr_runs WHERE id = ?").bind(pr_run_id).fetch_one(pool).await?)
}

pub async fn pr_review_lines(pool: &Pool, pr_run_id: i64) -> Result<u32> {
    Ok(sqlx::query_scalar::<_, i64>("SELECT review_lines FROM pr_runs WHERE id = ?").bind(pr_run_id).fetch_one(pool).await? as u32)
}

pub async fn add_node(pool: &Pool, run_id: &str, n: &NewNode) -> Result<i64> {
    if (n.kind == Kind::Axiom) != n.introduced_pr.is_none() {
        bail!("{}: axioms (and only axioms) have no PR", n.key);
    }
    let r = sqlx::query(
        "INSERT INTO nodes (run_id, pr_run_id, key, label, kind, level, lean_name, file, statement, doc, doc_provenance,
           preservation, checks, status, evidence, introduced_pr, blocked_reason)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(run_id).bind(n.pr_run_id).bind(&n.key).bind(&n.label).bind(n.kind.as_str()).bind(&n.level)
    .bind(&n.lean_name).bind(&n.file).bind(&n.statement).bind(&n.doc).bind(&n.doc_provenance)
    .bind(n.preservation).bind(serde_json::to_string(&n.checks)?).bind(n.status.as_str())
    .bind(&n.evidence).bind(n.introduced_pr).bind(&n.blocked_reason)
    .execute(pool).await?;
    Ok(r.last_insert_rowid())
}

struct NodeInfo {
    id: i64,
    kind: Kind,
    status: Status,
    pr: Option<u32>,
}

async fn node_info(pool: &Pool, run_id: &str, key: &str) -> Result<NodeInfo> {
    let row = sqlx::query("SELECT id, kind, status, introduced_pr FROM nodes WHERE run_id = ? AND key = ?")
        .bind(run_id).bind(key).fetch_optional(pool).await?
        .ok_or_else(|| anyhow!("unknown node '{key}'"))?;
    Ok(NodeInfo {
        id: row.get("id"),
        kind: Kind::parse(row.get::<String, _>("kind").as_str())?,
        status: Status::parse(row.get::<String, _>("status").as_str())?,
        pr: row.get::<Option<u32>, _>("introduced_pr"),
    })
}

/// Look up a node's database id by its key.
pub async fn node_id(pool: &Pool, run_id: &str, key: &str) -> Result<i64> {
    Ok(node_info(pool, run_id, key).await?.id)
}

/// Add "`to` depends on `from`", after checking the frontend's rules.
pub async fn add_edge(pool: &Pool, run_id: &str, from: &str, to: &str, kind: EdgeKind) -> Result<()> {
    let f = node_info(pool, run_id, from).await?;
    let t = node_info(pool, run_id, to).await?;
    match kind {
        EdgeKind::Assumes if f.kind != Kind::Axiom || t.kind != Kind::Model => {
            bail!("assumes edge {from} -> {to} must go from an assumption to a model")
        }
        EdgeKind::Observes if f.kind != Kind::Model || t.kind != Kind::Observation => {
            bail!("observes edge {from} -> {to} must go from a model to an observation")
        }
        _ => {}
    }
    if f.status == Status::Rejected && t.status != Status::Rejected {
        bail!("'{to}' is admitted but would depend on blocked node '{from}'");
    }
    let order = |p: Option<u32>| p.map(|x| x as i64).unwrap_or(-1);
    if order(f.pr) > order(t.pr) {
        bail!("'{to}' (#{:?}) would depend on '{from}' from a later PR (#{:?})", t.pr, f.pr);
    }
    // Cycle: does `from` already depend (transitively) on `to`?
    let mut stack = vec![f.id];
    let mut seen = std::collections::HashSet::new();
    while let Some(n) = stack.pop() {
        if n == t.id {
            bail!("edge {from} -> {to} would make a dependency cycle");
        }
        if seen.insert(n) {
            let deps: Vec<i64> = sqlx::query_scalar("SELECT src FROM edges WHERE dst = ?").bind(n).fetch_all(pool).await?;
            stack.extend(deps);
        }
    }
    sqlx::query("INSERT INTO edges (run_id, src, dst, kind) VALUES (?, ?, ?, ?)")
        .bind(run_id).bind(f.id).bind(t.id).bind(kind.as_str())
        .execute(pool).await?;
    Ok(())
}

/// A written modeling assumption, as listed in the system's `assumptions.yaml`.
#[derive(Clone, Debug, Deserialize)]
pub struct Assumption {
    pub id: String,
    pub rule: String,
    pub doc: String,
    #[serde(default = "one")]
    pub since: u32,
}

fn one() -> u32 {
    1
}

/// Insert the assumptions available at PR `pr` that the run doesn't have yet.
/// Each one remembers the first PR it was available to, so earlier views of
/// the graph don't show it.
pub async fn seed_assumptions(pool: &Pool, run_id: &str, list: &[Assumption], pr: u32) -> Result<Vec<String>> {
    let mut added = vec![];
    for a in list.iter().filter(|a| a.since <= pr) {
        let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nodes WHERE run_id = ? AND key = ?")
            .bind(run_id).bind(&a.id).fetch_one(pool).await?;
        if exists > 0 {
            continue;
        }
        let mut n = NewNode::new(&a.id, Kind::Axiom, &format!("-- Written modeling assumption (not a Lean axiom).\n-- {}", a.rule));
        n.doc = a.doc.clone();
        n.doc_provenance = "human".into();
        n.status = Status::Locked;
        n.checks = vec![Check { kind: "info".into(), text: "Written modeling assumption. Not proven.".into() }];
        let id = add_node(pool, run_id, &n).await?;
        sqlx::query("UPDATE nodes SET seeded_at_pr = ? WHERE id = ?").bind(pr).bind(id).execute(pool).await?;
        added.push(a.id.clone());
    }
    Ok(added)
}

/// A file a model describes, at a repo commit, with which lines each step covers.
pub async fn add_model_source(pool: &Pool, run_id: &str, model: &str, file: &str, commit: &str, step_lines: &str) -> Result<()> {
    let id = node_id(pool, run_id, model).await?;
    sqlx::query("INSERT INTO model_sources (model_id, file, repo_commit, step_lines) VALUES (?, ?, ?, ?)")
        .bind(id).bind(file).bind(commit).bind(step_lines).execute(pool).await?;
    Ok(())
}

pub async fn add_reuse(pool: &Pool, run_id: &str, pr_run_id: i64, key: &str) -> Result<()> {
    let id = node_id(pool, run_id, key).await?;
    sqlx::query("INSERT OR IGNORE INTO pr_reuse (pr_run_id, node_id) VALUES (?, ?)").bind(pr_run_id).bind(id).execute(pool).await?;
    Ok(())
}

/// Result of re-proving (or bounded-checking) a spec on a model.
#[derive(Clone, Debug)]
pub struct ProofRecord {
    pub spec: String,
    pub model: String,
    pub result: String, // proved | bounded_ok | counterexample | failed | timeout
    pub bound: Option<String>,
    pub trace: Option<String>,
    pub lean_seconds: Option<f64>,
}

pub async fn add_proof(pool: &Pool, run_id: &str, pr_run_id: i64, p: &ProofRecord) -> Result<()> {
    if (p.result == "bounded_ok") != p.bound.is_some() {
        bail!("proof of {} on {}: a bound is given exactly for bounded results", p.spec, p.model);
    }
    let s = node_info(pool, run_id, &p.spec).await?;
    let m = node_info(pool, run_id, &p.model).await?;
    if s.kind != Kind::Spec || m.kind != Kind::Model {
        bail!("proof record must name a spec and a model");
    }
    sqlx::query("INSERT INTO proof_history (pr_run_id, spec_id, model_id, result, bound, trace, lean_seconds) VALUES (?, ?, ?, ?, ?, ?, ?)")
        .bind(pr_run_id).bind(s.id).bind(m.id).bind(&p.result).bind(&p.bound).bind(&p.trace).bind(p.lean_seconds)
        .execute(pool).await?;
    Ok(())
}

pub async fn add_gate_attempt(pool: &Pool, pr_run_id: i64, attempt: u32, result: &str, layer: Option<(u32, &str)>, reason: &str) -> Result<()> {
    sqlx::query("INSERT INTO gate_attempts (pr_run_id, attempt, result, layer_number, layer_name, reason) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(pr_run_id).bind(attempt).bind(result).bind(layer.map(|l| l.0)).bind(layer.map(|l| l.1)).bind(reason)
        .execute(pool).await?;
    Ok(())
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReviewIn {
    pub decision: String, // approve | reject
    pub reviewer: String,
    pub minutes: Option<f64>,
    pub note: Option<String>,
}

/// Record a review of a node waiting for one (a proved or bounded spec, or an
/// observation function). Approve locks it; reject blocks it. Rejecting a node
/// that admitted nodes depend on is refused, since they would depend on a
/// blocked node.
pub async fn review_node(pool: &Pool, run_id: &str, key: &str, r: &ReviewIn) -> Result<()> {
    let n = node_info(pool, run_id, key).await?;
    let waiting = match n.kind {
        Kind::Spec => matches!(n.status, Status::Proved | Status::Bounded),
        Kind::Observation => matches!(n.status, Status::Draft | Status::Proved),
        _ => false,
    };
    if !waiting {
        bail!("'{key}' is not waiting for review");
    }
    let (status, reason) = match r.decision.as_str() {
        "approve" => (Status::Locked, None),
        "reject" => {
            let dependents: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM edges e JOIN nodes d ON d.id = e.dst WHERE e.src = ? AND d.status <> 'rejected'",
            )
            .bind(n.id).fetch_one(pool).await?;
            if dependents > 0 {
                bail!("'{key}' has {dependents} admitted dependents; reject them first");
            }
            (Status::Rejected, Some(r.note.clone().unwrap_or_else(|| format!("rejected in review by {}", r.reviewer))))
        }
        d => bail!("decision must be approve or reject, not {d}"),
    };
    let pr_run_id: Option<i64> = sqlx::query_scalar("SELECT pr_run_id FROM nodes WHERE id = ?").bind(n.id).fetch_one(pool).await?;
    let Some(pr_run_id) = pr_run_id else { bail!("'{key}' has no PR run") };
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE nodes SET status = ?, blocked_reason = ? WHERE id = ?")
        .bind(status.as_str()).bind(&reason).bind(n.id).execute(&mut *tx).await?;
    if status == Status::Locked {
        // An approved replacement retires the locked spec it replaces.
        sqlx::query(
            "UPDATE nodes SET status = 'superseded', superseded_by = ?
             WHERE id IN (SELECT old_spec FROM spec_changes WHERE new_spec = ? AND old_spec IS NOT NULL)",
        )
        .bind(n.id).bind(n.id).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO reviews (pr_run_id, node_id, reviewer, decision, minutes, note) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(pr_run_id).bind(n.id).bind(&r.reviewer).bind(&r.decision).bind(r.minutes).bind(&r.note)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

/// A declared change to a locked spec, for review.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct ChangeRow {
    pub id: i64,
    pub pr_run_id: i64,
    pub change: String,
    pub requirement: Option<String>,
    pub old_key: Option<String>,
    pub old_label: Option<String>,
    pub old_statement: Option<String>,
    pub new_key: Option<String>,
}

/// Declared changes of a run (replacements and removals), with what they change.
pub async fn declared_changes(pool: &Pool, run_id: &str) -> Result<Vec<ChangeRow>> {
    Ok(sqlx::query_as(
        "SELECT c.id, c.pr_run_id, c.change, c.requirement, o.key AS old_key, o.label AS old_label, o.statement AS old_statement, n.key AS new_key
         FROM spec_changes c JOIN pr_runs p ON p.id = c.pr_run_id
         LEFT JOIN nodes o ON o.id = c.old_spec LEFT JOIN nodes n ON n.id = c.new_spec
         WHERE p.run_id = ? AND c.declared = 1 ORDER BY c.id",
    )
    .bind(run_id)
    .fetch_all(pool)
    .await?)
}

/// Removals not reviewed yet.
pub async fn pending_removals(pool: &Pool, run_id: &str) -> Result<Vec<ChangeRow>> {
    let all = declared_changes(pool, run_id).await?;
    let mut out = vec![];
    for c in all.into_iter().filter(|c| c.change == "remove") {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM reviews WHERE spec_change_id = ?").bind(c.id).fetch_one(pool).await?;
        if n == 0 {
            out.push(c);
        }
    }
    Ok(out)
}

/// Review a declared removal. Approving it retires the locked spec (no successor).
pub async fn review_removal(pool: &Pool, change: &ChangeRow, r: &ReviewIn) -> Result<()> {
    if !matches!(r.decision.as_str(), "approve" | "reject") {
        bail!("decision must be approve or reject, not {}", r.decision);
    }
    let mut tx = pool.begin().await?;
    if r.decision == "approve" {
        sqlx::query("UPDATE nodes SET status = 'superseded' WHERE id = (SELECT old_spec FROM spec_changes WHERE id = ?) AND status = 'locked'")
            .bind(change.id).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO reviews (pr_run_id, spec_change_id, reviewer, decision, minutes, note) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(change.pr_run_id).bind(change.id).bind(&r.reviewer).bind(&r.decision).bind(r.minutes).bind(&r.note)
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn run_exists(pool: &Pool, id: &str) -> Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE id = ?").bind(id).fetch_one(pool).await?;
    Ok(n > 0)
}

/// A locked spec, with where its Lean statement lives: draft number `index` of
/// `Graph.PR<pr>.drafts` (a PR's spec nodes are added in draft order).
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct LockedSpec {
    pub key: String,
    pub name: String,
    pub pr: i64,
    pub index: i64,
    pub level: String,
    pub doc: String,
}

pub async fn locked_spec_list(pool: &Pool, run_id: &str) -> Result<Vec<LockedSpec>> {
    Ok(sqlx::query_as(
        "SELECT n.key, n.label AS name, n.introduced_pr AS pr, n.level, n.doc,
           (SELECT COUNT(*) FROM nodes m WHERE m.run_id = n.run_id AND m.kind = 'spec' AND m.pr_run_id = n.pr_run_id AND m.id < n.id) AS \"index\"
         FROM nodes n WHERE n.run_id = ? AND n.kind = 'spec' AND n.status = 'locked' ORDER BY n.id",
    )
    .bind(run_id)
    .fetch_all(pool)
    .await?)
}

pub async fn set_pr_kind(pool: &Pool, pr_run_id: i64, kind: &str) -> Result<()> {
    sqlx::query("UPDATE pr_runs SET pr_kind = ? WHERE id = ?").bind(kind).bind(pr_run_id).execute(pool).await?;
    Ok(())
}

/// One spec change a PR makes (gate layer 2). `old` and `new` are node keys.
pub async fn add_spec_change(
    pool: &Pool,
    run_id: &str,
    pr_run_id: i64,
    old: Option<&str>,
    new: Option<&str>,
    change: &str,
    declared: bool,
    requirement: Option<&str>,
) -> Result<i64> {
    let o = match old { Some(k) => Some(node_info(pool, run_id, k).await?.id), None => None };
    let n = match new { Some(k) => Some(node_info(pool, run_id, k).await?.id), None => None };
    let r = sqlx::query("INSERT INTO spec_changes (pr_run_id, old_spec, new_spec, change, declared, requirement) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(pr_run_id).bind(o).bind(n).bind(change).bind(declared).bind(requirement)
        .execute(pool).await?;
    Ok(r.last_insert_rowid())
}

/// One gate layer's verdict (`pass`, `flag`, `reject`), for the whole PR or one spec change.
pub async fn add_gate_log(pool: &Pool, pr_run_id: i64, change: Option<i64>, layer: u32, enabled: bool, verdict: &str, details: &serde_json::Value) -> Result<()> {
    sqlx::query("INSERT INTO gate_log (pr_run_id, spec_change_id, layer, enabled, verdict, details) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(pr_run_id).bind(change).bind(layer).bind(enabled).bind(verdict).bind(details.to_string())
        .execute(pool).await?;
    Ok(())
}

/// Locked specs of a run: (label, doc).
pub async fn locked_specs(pool: &Pool, run_id: &str) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as("SELECT label, doc FROM nodes WHERE run_id = ? AND kind = 'spec' AND status = 'locked' ORDER BY id")
        .bind(run_id).fetch_all(pool).await?)
}

/// Engine-side status of a PR run (`pending`, `admitted`, `failed`).
pub async fn set_pr_status(pool: &Pool, pr_run_id: i64, status: &str, graph_commit: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE pr_runs SET status = ?, graph_commit = COALESCE(?, graph_commit) WHERE id = ?")
        .bind(status).bind(graph_commit).bind(pr_run_id).execute(pool).await?;
    Ok(())
}

pub async fn pr_status(pool: &Pool, pr_run_id: i64) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT status FROM pr_runs WHERE id = ?").bind(pr_run_id).fetch_one(pool).await?)
}

/// Money spent on a PR run's agent calls (cache hits cost nothing).
pub async fn pr_usd(pool: &Pool, pr_run_id: i64) -> Result<f64> {
    Ok(sqlx::query_scalar("SELECT COALESCE(SUM(usd), 0.0) FROM llm_calls WHERE pr_run_id = ? AND cache_hit = 0").bind(pr_run_id).fetch_one(pool).await?)
}

/// Mark a PR run as starting now (clock time).
pub async fn set_pr_started(pool: &Pool, pr_run_id: i64) -> Result<()> {
    sqlx::query("UPDATE pr_runs SET started_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?").bind(pr_run_id).execute(pool).await?;
    Ok(())
}

/// Record a PR run's duration, ending now. Called once, when the run admits, fails
/// or errors. `wall_seconds` counts only time the machine was awake, so it can be
/// shorter than finished_at minus started_at.
pub async fn set_pr_wall_time(pool: &Pool, pr_run_id: i64, wall_seconds: f64) -> Result<()> {
    sqlx::query(
        "UPDATE pr_runs SET wall_seconds = ?1,
           finished_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
           started_at = COALESCE(started_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now', printf('-%d seconds', CAST(?1 AS INTEGER))))
         WHERE id = ?2",
    )
    .bind(wall_seconds).bind(pr_run_id).execute(pool).await?;
    Ok(())
}

/// One Lean job the pipeline ran (a stage check, or a counterexample replay).
pub async fn add_lean_call(pool: &Pool, run_id: &str, pr_run_id: i64, stage: &str, kind: &str, wall_seconds: f64, ok: bool, log_path: Option<&str>, started_at: Option<&str>) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO lean_calls (run_id, pr_run_id, stage, kind, wall_seconds, ok, log_path, started_at, finished_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, COALESCE(?, {STARTED}), {NOW})"
    ))
    .bind(run_id).bind(pr_run_id).bind(stage).bind(kind).bind(wall_seconds).bind(ok).bind(log_path).bind(started_at).bind(wall_seconds)
        .execute(pool).await?;
    Ok(())
}

/// A counterexample on the model; whether it is a code bug or a spec that is
/// too strong is decided at review.
pub async fn add_finding(pool: &Pool, run_id: &str, pr_run_id: i64, spec: &str, trace: &str) -> Result<()> {
    let id = node_id(pool, run_id, spec).await?;
    sqlx::query("INSERT INTO findings (pr_run_id, kind, spec_id, trace) VALUES (?, 'undecided', ?, ?)")
        .bind(pr_run_id).bind(id).bind(trace).execute(pool).await?;
    Ok(())
}

/// One example of an admitted spec. `trace` keeps the whole example as the
/// examples program printed it (its note and run included).
pub async fn add_example(pool: &Pool, run_id: &str, pr_run_id: i64, d: &crate::results::ExampleDump) -> Result<()> {
    let id = node_id(pool, run_id, &format!("Graph.Specs.{}", d.spec)).await?;
    sqlx::query("INSERT INTO examples (pr_run_id, spec_id, kind, trace, expected, actual) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(pr_run_id)
        .bind(id)
        .bind(if d.good { "good" } else { "bad" })
        .bind(serde_json::to_string(d)?)
        .bind(d.good)
        .bind(d.holds)
        .execute(pool)
        .await?;
    Ok(())
}

/// A finding with no node: a draft the PR never admitted (the code has a bug).
pub async fn add_finding_text(pool: &Pool, pr_run_id: i64, trace: &str) -> Result<()> {
    sqlx::query("INSERT INTO findings (pr_run_id, kind, spec_id, trace) VALUES (?, 'undecided', NULL, ?)")
        .bind(pr_run_id).bind(trace).execute(pool).await?;
    Ok(())
}

/// The review level and the gate's reason for the admitted run of a PR.
pub async fn pr_gate(pool: &Pool, run_id: &str, pr: u32) -> Result<Option<(Option<String>, String)>> {
    Ok(sqlx::query_as(
        "SELECT p.risk, g.reason FROM pr_runs p JOIN gate_attempts g ON g.pr_run_id = p.id
         WHERE p.run_id = ? AND p.pr = ? AND p.status = 'admitted' ORDER BY g.attempt DESC LIMIT 1",
    )
    .bind(run_id)
    .bind(pr)
    .fetch_optional(pool)
    .await?)
}

pub async fn set_pr_risk(pool: &Pool, pr_run_id: i64, risk: &str) -> Result<()> {
    sqlx::query("UPDATE pr_runs SET risk = ? WHERE id = ?").bind(risk).bind(pr_run_id).execute(pool).await?;
    Ok(())
}

pub async fn pr_risk(pool: &Pool, pr_run_id: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT risk FROM pr_runs WHERE id = ?").bind(pr_run_id).fetch_one(pool).await?)
}

/// Keys of every node that depends on `key`, directly or through others (gate layer 5).
pub async fn dependents(pool: &Pool, run_id: &str, key: &str) -> Result<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "WITH RECURSIVE down(id) AS (
           SELECT e.dst FROM edges e JOIN nodes n ON n.id = e.src WHERE n.run_id = ?1 AND n.key = ?2
           UNION SELECT e.dst FROM edges e JOIN down d ON e.src = d.id)
         SELECT n.key FROM nodes n JOIN down d ON n.id = d.id ORDER BY n.key",
    )
    .bind(run_id)
    .bind(key)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

/// Append checks to a node (e.g. the gate's back-translation of a spec).
pub async fn add_node_checks(pool: &Pool, run_id: &str, key: &str, extra: &[Check]) -> Result<()> {
    let (checks,): (String,) = sqlx::query_as("SELECT checks FROM nodes WHERE run_id = ? AND key = ?").bind(run_id).bind(key).fetch_one(pool).await?;
    let mut all: Vec<Check> = serde_json::from_str(&checks)?;
    all.extend(extra.iter().cloned());
    sqlx::query("UPDATE nodes SET checks = ? WHERE run_id = ? AND key = ?")
        .bind(serde_json::to_string(&all)?)
        .bind(run_id)
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct LlmCall {
    pub stage: String,
    pub model: String,
    pub cache_key: String,
    pub cache_hit: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub usd: f64,
    pub wall_seconds: f64,
    pub log_path: String,
    pub audit: String,
    /// When the call started (`fvs_store::iso`); None for "end minus duration".
    pub started_at: Option<String>,
}

/// SQL for "now" and "now minus the bound number of seconds", to the millisecond.
/// Call rows are written as the call ends, so these are its end and start.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";
const STARTED: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now', printf('-%.3f seconds', ?))";

pub async fn add_llm_call(pool: &Pool, run_id: &str, pr_run_id: Option<i64>, c: &LlmCall) -> Result<()> {
    sqlx::query(&format!(
        "INSERT INTO llm_calls (run_id, pr_run_id, stage, model, cache_key, cache_hit, input_tokens, output_tokens,
           cache_read_tokens, cache_write_tokens, usd, wall_seconds, log_path, audit, started_at, finished_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, COALESCE(?, {STARTED}), {NOW})"
    ))
    .bind(run_id).bind(pr_run_id).bind(&c.stage).bind(&c.model).bind(&c.cache_key).bind(c.cache_hit)
    .bind(c.input_tokens as i64).bind(c.output_tokens as i64).bind(c.cache_read_tokens as i64).bind(c.cache_write_tokens as i64)
    .bind(c.usd).bind(c.wall_seconds).bind(&c.log_path).bind(&c.audit).bind(&c.started_at).bind(c.wall_seconds)
    .execute(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_how_long_a_pr_run_took() {
        let (_d, pool, p1, p2) = setup().await;
        set_pr_wall_time(&pool, p1, 754.6).await.unwrap();
        add_lean_call(&pool, "r", p1, "model", "check model", 41.5, true, Some("logs/model-0.report.txt"), None).await.unwrap();
        // A start time given explicitly wins over "end minus duration" (the machine may have slept).
        add_lean_call(&pool, "r", p1, "specs", "check specs", 1.0, true, None, Some("2026-11-02T21:39:25.000Z")).await.unwrap();
        let (s,): (String,) = sqlx::query_as("SELECT started_at FROM lean_calls WHERE stage = 'specs'").fetch_one(&pool).await.unwrap();
        assert_eq!(s, "2026-11-02T21:39:25.000Z");
        set_pr_started(&pool, p2).await.unwrap();
        let (s2,): (Option<String>,) = sqlx::query_as("SELECT started_at FROM pr_runs WHERE id = ?").bind(p2).fetch_one(&pool).await.unwrap();
        assert!(s2.is_some());
        let (wall, started, finished): (f64, String, String) =
            sqlx::query_as("SELECT wall_seconds, started_at, finished_at FROM pr_runs WHERE id = ?").bind(p1).fetch_one(&pool).await.unwrap();
        assert_eq!(wall, 754.6);
        // started_at is finished_at minus the 754 whole seconds.
        let (gap,): (i64,) = sqlx::query_as("SELECT CAST(strftime('%s', ?) AS INTEGER) - CAST(strftime('%s', ?) AS INTEGER)")
            .bind(&finished).bind(&started).fetch_one(&pool).await.unwrap();
        assert_eq!(gap, 754);
        let (secs,): (f64,) = sqlx::query_as("SELECT SUM(wall_seconds) FROM lean_calls WHERE pr_run_id = ? AND stage = 'model'").bind(p1).fetch_one(&pool).await.unwrap();
        assert_eq!(secs, 41.5);
        // Each call has its start and end; they are its duration apart.
        let (gap,): (f64,) = sqlx::query_as("SELECT (julianday(finished_at) - julianday(started_at)) * 86400 FROM lean_calls WHERE pr_run_id = ? AND stage = 'model'")
            .bind(p1).fetch_one(&pool).await.unwrap();
        assert!((gap - 41.5).abs() < 0.01, "{gap}");
    }

    async fn setup() -> (tempfile::TempDir, Pool, i64, i64) {
        let d = tempfile::tempdir().unwrap();
        let pool = crate::open(&d.path().join("fvs.db")).await.unwrap();
        add_run(&pool, "r", "full", 0, "x", "{}").await.unwrap();
        let mk = |pr: u32| NewPr { pr, tag: format!("pr-0{pr}"), base_tag: None, variant: "correct".into(), kind: "feature".into(), title: "t".into(), description: "d".into() };
        let p1 = add_pr(&pool, "r", &mk(1)).await.unwrap();
        let p2 = add_pr(&pool, "r", &mk(2)).await.unwrap();
        let node = |key: &str, kind: Kind, pr: Option<u32>, prid: Option<i64>, status: Status| {
            let mut n = NewNode::new(key, kind, "x");
            n.introduced_pr = pr;
            n.pr_run_id = prid;
            n.status = status;
            if kind == Kind::Spec { n.level = Some("external".into()) }
            if status == Status::Rejected { n.blocked_reason = Some("no".into()) }
            n
        };
        for n in [
            node("A", Kind::Axiom, None, None, Status::Locked),
            node("m1", Kind::Model, Some(1), Some(p1), Status::Proved),
            node("s1", Kind::Spec, Some(1), Some(p1), Status::Locked),
            node("s2", Kind::Spec, Some(2), Some(p2), Status::Proved),
            node("bad", Kind::Lemma, Some(1), Some(p1), Status::Rejected),
        ] {
            add_node(&pool, "r", &n).await.unwrap();
        }
        (d, pool, p1, p2)
    }

    #[tokio::test]
    async fn approving_a_replacement_or_removal_retires_the_old_spec() {
        let (_d, pool, _, p2) = setup().await;
        let mut s3 = NewNode::new("s3", Kind::Spec, "x");
        (s3.introduced_pr, s3.pr_run_id, s3.status, s3.level) = (Some(1), Some(p2), Status::Locked, Some("external".into()));
        add_node(&pool, "r", &s3).await.unwrap();
        add_spec_change(&pool, "r", p2, Some("s1"), Some("s2"), "weaken", true, Some("R1")).await.unwrap();
        add_spec_change(&pool, "r", p2, Some("s3"), None, "remove", true, Some("R2")).await.unwrap();
        let r = ReviewIn { decision: "approve".into(), reviewer: "t".into(), minutes: None, note: None };
        review_node(&pool, "r", "s2", &r).await.unwrap();
        let st = |k: &'static str| { let pool = pool.clone(); async move { node_info(&pool, "r", k).await.unwrap().status } };
        assert_eq!(st("s2").await, Status::Locked);
        assert_eq!(st("s1").await, Status::Superseded);
        let rm = pending_removals(&pool, "r").await.unwrap();
        assert_eq!(rm.len(), 1);
        review_removal(&pool, &rm[0], &r).await.unwrap();
        assert_eq!(st("s3").await, Status::Superseded);
        assert!(pending_removals(&pool, "r").await.unwrap().is_empty());
        assert_eq!(locked_spec_list(&pool, "r").await.unwrap().iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), vec!["s2"]);
    }

    #[tokio::test]
    async fn edge_rules() {
        let (_d, pool, _, _) = setup().await;
        add_edge(&pool, "r", "A", "m1", EdgeKind::Assumes).await.unwrap();
        add_edge(&pool, "r", "m1", "s1", EdgeKind::Proves).await.unwrap();
        add_edge(&pool, "r", "s1", "s2", EdgeKind::Proves).await.unwrap();
        let err = |r: Result<()>| r.unwrap_err().to_string();
        assert!(err(add_edge(&pool, "r", "s2", "m1", EdgeKind::Proves).await).contains("later PR"));
        assert!(err(add_edge(&pool, "r", "s1", "m1", EdgeKind::Proves).await).contains("cycle"));
        assert!(err(add_edge(&pool, "r", "bad", "s1", EdgeKind::Proves).await).contains("blocked"));
        assert!(err(add_edge(&pool, "r", "m1", "s1", EdgeKind::Assumes).await).contains("assumption to a model"));
        assert!(err(add_edge(&pool, "r", "m1", "s1", EdgeKind::Observes).await).contains("model to an observation"));
        assert!(err(add_edge(&pool, "r", "nope", "s1", EdgeKind::Proves).await).contains("unknown node"));
    }

    #[tokio::test]
    async fn node_rules() {
        let (_d, pool, p1, _) = setup().await;
        // A spec without a level, an axiom with a PR, and a duplicate key are refused.
        let mut s = NewNode::new("s9", Kind::Spec, "x");
        s.introduced_pr = Some(1);
        s.pr_run_id = Some(p1);
        assert!(add_node(&pool, "r", &s).await.is_err());
        let mut a = NewNode::new("A2", Kind::Axiom, "x");
        a.introduced_pr = Some(1);
        assert!(add_node(&pool, "r", &a).await.is_err());
        let mut m = NewNode::new("m1", Kind::Model, "x");
        m.introduced_pr = Some(1);
        assert!(add_node(&pool, "r", &m).await.is_err());
        // A bounded proof record needs its bound.
        let rec = ProofRecord { spec: "s1".into(), model: "m1".into(), result: "bounded_ok".into(), bound: None, trace: None, lean_seconds: None };
        assert!(add_proof(&pool, "r", p1, &rec).await.is_err());
    }
}

/// Whether a locked spec's last result in an admitted PR before `pr` was a proof.
pub async fn was_proved(pool: &Pool, run_id: &str, key: &str, pr: u32) -> Result<bool> {
    let r: Option<String> = sqlx::query_scalar(
        "SELECT ph.result FROM proof_history ph JOIN pr_runs p ON p.id = ph.pr_run_id JOIN nodes n ON n.id = ph.spec_id
         WHERE n.run_id = ? AND n.key = ? AND p.status = 'admitted' AND p.pr < ? ORDER BY p.pr DESC, ph.id DESC LIMIT 1",
    )
    .bind(run_id).bind(key).bind(pr).fetch_optional(pool).await?;
    Ok(r.as_deref() == Some("proved"))
}

#[derive(Clone, Debug, Serialize)]
pub struct GateQuestion {
    pub id: i64,
    pub pr: i64,
    pub kind: String,
    pub subject: String,
    pub question: String,
    pub details: Option<String>,
}

pub async fn add_gate_question(pool: &Pool, pr_run_id: i64, kind: &str, subject: &str, question: &str, details: &str) -> Result<()> {
    sqlx::query("INSERT INTO gate_questions (pr_run_id, kind, subject, question, details) VALUES (?, ?, ?, ?, ?)")
        .bind(pr_run_id).bind(kind).bind(subject).bind(question).bind(details).execute(pool).await?;
    Ok(())
}

/// Gate questions of admitted PRs not answered yet.
pub async fn pending_gate_questions(pool: &Pool, run_id: &str) -> Result<Vec<GateQuestion>> {
    let rows: Vec<(i64, i64, String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT q.id, p.pr, q.kind, q.subject, q.question, q.details FROM gate_questions q JOIN pr_runs p ON p.id = q.pr_run_id
         WHERE p.run_id = ? AND p.status = 'admitted' AND q.decision IS NULL ORDER BY p.pr, q.id",
    )
    .bind(run_id).fetch_all(pool).await?;
    Ok(rows.into_iter().map(|(id, pr, kind, subject, question, details)| GateQuestion { id, pr, kind, subject, question, details }).collect())
}

pub async fn answer_gate_question(pool: &Pool, id: i64, r: &ReviewIn) -> Result<()> {
    if !matches!(r.decision.as_str(), "approve" | "reject") {
        bail!("decision must be approve or reject, not {}", r.decision);
    }
    sqlx::query("UPDATE gate_questions SET decision = ?, reviewer = ?, minutes = ?, note = ? WHERE id = ?")
        .bind(&r.decision).bind(&r.reviewer).bind(r.minutes).bind(&r.note).bind(id).execute(pool).await?;
    Ok(())
}
