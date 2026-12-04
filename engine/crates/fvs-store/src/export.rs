//! The graph in the Spec Graph Explorer's format (`spec-graph-explorer/src/schema.ts`).
//!
//! One engine run, correct-code PR runs only (mutant runs never show up), up
//! to an optional PR. Status mapping:
//!
//! | kind | engine status | served as |
//! |---|---|---|
//! | axiom | any | `assumed` |
//! | model, lemma | rejected | `blocked`, otherwise `proven` |
//! | spec | locked, superseded | `audited` (superseded gets an info check naming its replacement) |
//! | spec | proved, bounded | `pending_audit` |
//! | spec | rejected | `blocked` |
//! | observation | locked | `audited`, otherwise `pending_audit` |
//!
//! Drafts aren't served, and neither are rejected observations (the frontend
//! has no blocked observation).

use crate::graph::{Check, Kind, Status};
use crate::results::{self, CheckResult, Config, ExampleDump, ExampleRun};
use crate::Pool;
use anyhow::Result;
use serde::Serialize;
use sqlx::Row;
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub label: String,
    pub kind: Kind,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preservation: Option<bool>,
    pub added_in_pr: Option<u32>,
    pub lean: String,
    pub doc: String,
    pub doc_provenance: String,
    pub checks: Vec<Check>,
    /// The same checks as data, one per check (see `results.rs`).
    pub results: Vec<CheckResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_ref: Option<CodeRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct CodeRef {
    pub paths: Vec<String>,
    pub commit: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Edge {
    pub from: String,
    pub to: String,
    /// `proves`, `assumes`, `observes` (within one PR), or the edges that
    /// link PRs: `next_version` (model v(n-1) to model vn), `replaces` (a
    /// locked spec to the spec a later PR replaced it with), and `reproves`
    /// (a later model to a locked spec it was checked against).
    #[serde(rename = "type")]
    pub kind: String,
    /// `reproves` only: `proved`, `bounded` or `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<&'static str>,
    /// `replaces` only: `weaken` or `strengthen`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    /// `replaces` and `reproves`: the PR that made the link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<u32>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Requirement {
    pub id: String,
    pub text: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Layer {
    pub number: u32,
    pub name: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct GateAttempt {
    pub attempt: u32,
    pub result: String,
    pub layer: Option<Layer>,
    pub reason: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Review {
    pub reviewer: Option<String>,
    pub summary: String,
    pub lines: u32,
}

#[derive(Serialize, Clone, Debug)]
pub struct Pr {
    pub number: u32,
    pub title: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub state: String,
    pub requirements: Vec<Requirement>,
    pub reused: Vec<String>,
    pub added: Vec<String>,
    pub gate: Vec<GateAttempt>,
    pub review: Review,
    /// How long the engine took on this PR. Absent for runs from before timing was recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<Timing>,
}

/// Seconds. `agent` and `checks` are parts of `wall`; the rest is the engine's own work.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Timing {
    pub wall_seconds: f64,
    pub agent_seconds: f64,
    pub check_seconds: f64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProofRecord {
    pub spec_id: String,
    pub model_id: String,
    pub pr: u32,
    pub result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound: Option<String>,
    /// `bound` read as configs, as in a `bounded` result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configs: Option<Vec<Config>>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub prs: Vec<Pr>,
    pub proof_history: Vec<ProofRecord>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    pub generated_at: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct GraphFile {
    pub graph: Graph,
    pub meta: Meta,
}

fn served_status(kind: Kind, status: Status) -> Option<&'static str> {
    use Status::*;
    Some(match (kind, status) {
        // An observation function waits for its audit as a draft.
        (Kind::Observation, Locked) => "audited",
        (Kind::Observation, Rejected) => return None,
        (Kind::Observation, _) => "pending_audit",
        (_, Draft) => return None,
        (Kind::Axiom, _) => "assumed",
        (Kind::Model | Kind::Lemma, Rejected) => "blocked",
        (Kind::Model | Kind::Lemma, _) => "proven",
        (Kind::Spec, Locked | Superseded) => "audited",
        (Kind::Spec, Proved | Bounded) => "pending_audit",
        (Kind::Spec, Rejected) => "blocked",
    })
}

fn served_result(r: &str) -> &'static str {
    match r {
        "proved" => "proved",
        "bounded_ok" => "bounded",
        _ => "failed",
    }
}

pub async fn graph(pool: &Pool, run_id: &str, up_to: Option<u32>) -> Result<GraphFile> {
    let max = up_to.unwrap_or(u32::MAX) as i64;
    let prs_rows = sqlx::query(
        "SELECT id, pr, title, description, pr_kind, state, reviewer, review_summary, review_lines, wall_seconds
         FROM pr_runs WHERE run_id = ? AND variant = 'correct' AND pr <= ? ORDER BY pr",
    )
    .bind(run_id).bind(max).fetch_all(pool).await?;
    let pr_runs: HashSet<i64> = prs_rows.iter().map(|r| r.get::<i64, _>("id")).collect();

    // Nodes
    let rows = sqlx::query(
        "SELECT n.id, n.pr_run_id, n.seeded_at_pr, n.key, n.label, n.kind, n.status, n.level, n.preservation,
                n.introduced_pr, n.statement, n.doc, n.doc_provenance, n.checks, n.blocked_reason,
                (SELECT r.key FROM nodes r WHERE r.id = n.superseded_by) AS replaced_by
         FROM nodes n WHERE n.run_id = ? ORDER BY n.id",
    )
    .bind(run_id).fetch_all(pool).await?;
    // PR runs where gate layer 3 ran to the end. Its specs with no intent
    // finding get `INTENT_OK` here: runs from before the pipeline wrote that
    // check only have the layer 3 row. A row that says an agent "did not
    // finish" means the check never ran on the PR's specs.
    let intent_ran: HashSet<i64> = sqlx::query(
        "SELECT g.pr_run_id, g.details FROM gate_log g JOIN pr_runs p ON p.id = g.pr_run_id WHERE p.run_id = ? AND g.layer = 3",
    )
    .bind(run_id).fetch_all(pool).await?
    .iter()
    .filter(|r| {
        let d: Option<String> = r.get("details");
        let reason = d.and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok()).and_then(|v| v["reason"].as_str().map(String::from)).unwrap_or_default();
        !(reason.starts_with("The back-translation did not finish") || reason.starts_with("The requirement checklist did not finish"))
    })
    .map(|r| r.get("pr_run_id"))
    .collect();
    let mut key_of: HashMap<i64, String> = HashMap::new();
    let mut nodes = vec![];
    for r in &rows {
        let kind = Kind::parse(r.get::<String, _>("kind").as_str())?;
        let status = Status::parse(r.get::<String, _>("status").as_str())?;
        let visible = match r.get::<Option<i64>, _>("pr_run_id") {
            Some(p) => pr_runs.contains(&p),
            None => r.get::<Option<i64>, _>("seeded_at_pr").map_or(true, |s| s <= max),
        };
        let Some(served) = served_status(kind, status).filter(|_| visible) else { continue };
        let id: i64 = r.get("id");
        let key: String = r.get("key");
        let mut checks: Vec<Check> = serde_json::from_str(&r.get::<String, _>("checks"))?;
        let ran = r.get::<Option<i64>, _>("pr_run_id").is_some_and(|p| intent_ran.contains(&p));
        if kind == Kind::Spec && ran && !checks.iter().any(|c| c.text.starts_with("Intent check: ")) {
            checks.push(Check { kind: "ok".into(), text: results::INTENT_OK.into() });
        }
        if let Some(by) = r.get::<Option<String>, _>("replaced_by") {
            checks.push(Check { kind: "info".into(), text: format!("Superseded by {by}.") });
        }
        let code_ref = if kind == Kind::Model {
            let src = sqlx::query("SELECT file, repo_commit FROM model_sources WHERE model_id = ? ORDER BY file")
                .bind(id).fetch_all(pool).await?;
            (!src.is_empty()).then(|| CodeRef {
                paths: src.iter().map(|s| s.get("file")).collect(),
                commit: src[0].get("repo_commit"),
            })
        } else {
            None
        };
        key_of.insert(id, key.clone());
        nodes.push(Node {
            id: key.clone(),
            label: r.get("label"),
            kind,
            status: served,
            level: r.get("level"),
            preservation: (kind == Kind::Lemma).then(|| r.get::<bool, _>("preservation")),
            added_in_pr: r.get::<Option<u32>, _>("introduced_pr"),
            // `doc` already holds the doc comment.
            lean: results::strip_doc_comment(&r.get::<String, _>("statement")).to_string(),
            doc: r.get("doc"),
            doc_provenance: r.get("doc_provenance"),
            results: results::results(&checks),
            checks,
            code_ref,
            blocked_reason: (served == "blocked").then(|| r.get::<Option<String>, _>("blocked_reason").unwrap_or_default()),
        });
    }

    // A spec's bounded check ran on the model of the PR that added it.
    let model_of: HashMap<Option<u32>, String> =
        nodes.iter().filter(|n| n.kind == Kind::Model).map(|n| (n.added_in_pr, n.id.clone())).collect();
    for n in nodes.iter_mut() {
        for res in n.results.iter_mut() {
            if let CheckResult::Bounded { model, .. } = res {
                *model = model_of.get(&n.added_in_pr).cloned();
            }
        }
    }

    // Each example, for runs whose pipeline kept them (see `add_examples`).
    let dumps: Vec<ExampleDump> = sqlx::query_scalar::<_, String>(
        "SELECT e.trace FROM examples e JOIN pr_runs p ON p.id = e.pr_run_id WHERE p.run_id = ? AND p.variant = 'correct' ORDER BY e.id",
    )
    .bind(run_id).fetch_all(pool).await?
    .iter().filter_map(|t| serde_json::from_str(t).ok()).collect();
    add_examples(&mut nodes, &dumps);

    // Edges between served nodes
    let mut edges = vec![];
    for r in sqlx::query("SELECT src, dst, kind FROM edges WHERE run_id = ? ORDER BY rowid").bind(run_id).fetch_all(pool).await? {
        if let (Some(f), Some(t)) = (key_of.get(&r.get::<i64, _>("src")), key_of.get(&r.get::<i64, _>("dst"))) {
            edges.push(Edge { from: f.clone(), to: t.clone(), kind: r.get("kind"), result: None, change: None, pr: None });
        }
    }
    // Edges that link PRs. Model vn follows model v(n-1).
    let mut models: Vec<(u32, String)> = nodes.iter().filter(|n| n.kind == Kind::Model).filter_map(|n| Some((n.added_in_pr?, n.id.clone()))).collect();
    models.sort();
    for w in models.windows(2) {
        edges.push(Edge { from: w[0].1.clone(), to: w[1].1.clone(), kind: "next_version".into(), result: None, change: None, pr: Some(w[1].0) });
    }
    // A locked spec and the spec a later PR replaced it with.
    for r in sqlx::query(
        "SELECT c.old_spec, c.new_spec, c.change, p.pr FROM spec_changes c JOIN pr_runs p ON p.id = c.pr_run_id
         WHERE p.run_id = ? AND p.variant = 'correct' AND c.change IN ('weaken', 'strengthen') ORDER BY c.id",
    )
    .bind(run_id).fetch_all(pool).await?
    {
        let (o, n) = (r.get::<Option<i64>, _>("old_spec"), r.get::<Option<i64>, _>("new_spec"));
        if let (Some(f), Some(t)) = (o.and_then(|o| key_of.get(&o)), n.and_then(|n| key_of.get(&n))) {
            edges.push(Edge { from: f.clone(), to: t.clone(), kind: "replaces".into(), result: None, change: Some(r.get("change")), pr: Some(r.get("pr")) });
        }
    }
    // A later model checked against an earlier PR's locked spec.
    for r in sqlx::query(
        "SELECT h.spec_id, h.model_id, h.result, p.pr FROM proof_history h JOIN pr_runs p ON p.id = h.pr_run_id
         JOIN nodes s ON s.id = h.spec_id JOIN nodes m ON m.id = h.model_id
         WHERE p.run_id = ? AND p.variant = 'correct' AND s.introduced_pr < m.introduced_pr AND p.pr <= ? ORDER BY h.id",
    )
    .bind(run_id).bind(max).fetch_all(pool).await?
    {
        if let (Some(m), Some(sp)) = (key_of.get(&r.get::<i64, _>("model_id")), key_of.get(&r.get::<i64, _>("spec_id"))) {
            let result = served_result(&r.get::<String, _>("result"));
            let pr: u32 = r.get("pr");
            // One edge per (model, spec): a later check of the same pair wins.
            edges.retain(|e| !(e.kind == "reproves" && &e.from == m && &e.to == sp));
            edges.push(Edge { from: m.clone(), to: sp.clone(), kind: "reproves".into(), result: Some(result), change: None, pr: Some(pr) });
        }
    }

    // PRs
    let mut prs = vec![];
    for r in &prs_rows {
        let prid: i64 = r.get("id");
        let number: u32 = r.get("pr");
        let requirements = sqlx::query("SELECT rid, text FROM requirements WHERE pr_run_id = ? ORDER BY rid")
            .bind(prid).fetch_all(pool).await?
            .iter().map(|q| Requirement { id: q.get("rid"), text: q.get("text") }).collect();
        let reused = sqlx::query_scalar::<_, i64>("SELECT node_id FROM pr_reuse WHERE pr_run_id = ? ORDER BY node_id")
            .bind(prid).fetch_all(pool).await?
            .into_iter().filter_map(|id| key_of.get(&id).cloned()).collect();
        let added = nodes.iter()
            .filter(|n| n.added_in_pr == Some(number) && n.status != "blocked")
            .map(|n| n.id.clone()).collect();
        let gate = sqlx::query("SELECT attempt, result, layer_number, layer_name, reason FROM gate_attempts WHERE pr_run_id = ? ORDER BY attempt")
            .bind(prid).fetch_all(pool).await?
            .iter().map(|g| GateAttempt {
                attempt: g.get("attempt"),
                result: g.get("result"),
                layer: g.get::<Option<u32>, _>("layer_number").map(|number| Layer {
                    number,
                    name: g.get::<Option<String>, _>("layer_name").unwrap_or_default(),
                }),
                reason: g.get("reason"),
            }).collect();
        let timing = match r.get::<Option<f64>, _>("wall_seconds") {
            None => None,
            Some(wall_seconds) => {
                let sum = |table: &str| format!("SELECT COALESCE(SUM(wall_seconds), 0.0) FROM {table} WHERE pr_run_id = ?");
                let agent_seconds: f64 = sqlx::query_scalar(&sum("llm_calls")).bind(prid).fetch_one(pool).await?;
                let check_seconds: f64 = sqlx::query_scalar(&sum("lean_calls")).bind(prid).fetch_one(pool).await?;
                Some(Timing { wall_seconds, agent_seconds, check_seconds })
            }
        };
        prs.push(Pr {
            number,
            title: r.get("title"),
            description: r.get("description"),
            kind: r.get::<Option<String>, _>("pr_kind").unwrap_or_else(|| "feature".into()),
            state: r.get("state"),
            requirements,
            reused,
            added,
            gate,
            review: Review { reviewer: r.get("reviewer"), summary: r.get("review_summary"), lines: r.get("review_lines") },
            timing,
        });
    }

    // Proof history
    let mut proof_history = vec![];
    for r in sqlx::query(
        "SELECT h.spec_id, h.model_id, p.pr, h.result, h.bound FROM proof_history h JOIN pr_runs p ON p.id = h.pr_run_id
         WHERE p.run_id = ? AND p.variant = 'correct' AND p.pr <= ? ORDER BY h.id",
    )
    .bind(run_id).bind(max).fetch_all(pool).await?
    {
        if let (Some(s), Some(m)) = (key_of.get(&r.get::<i64, _>("spec_id")), key_of.get(&r.get::<i64, _>("model_id"))) {
            let result = served_result(r.get::<String, _>("result").as_str());
            let bound: Option<String> = if result == "bounded" { r.get("bound") } else { None };
            proof_history.push(ProofRecord {
                spec_id: s.clone(),
                model_id: m.clone(),
                pr: r.get("pr"),
                result,
                configs: bound.as_deref().map(results::configs),
                bound,
            });
        }
    }

    Ok(GraphFile {
        graph: Graph { nodes, edges, prs, proof_history },
        meta: Meta { generated_at: now_rfc3339(), source: format!("fvs run {run_id}"), repo: None },
    })
}

/// Give each spec's `examples` result its list of examples, from `dumps`
/// (the examples program's output; see `fvs_pipeline::examples`). A spec
/// whose list is already there keeps it.
pub fn add_examples(nodes: &mut [Node], dumps: &[ExampleDump]) {
    let model_of: HashMap<Option<u32>, String> =
        nodes.iter().filter(|n| n.kind == Kind::Model).map(|n| (n.added_in_pr, n.id.clone())).collect();
    for n in nodes.iter_mut().filter(|n| n.kind == Kind::Spec) {
        let mine: Vec<&ExampleDump> = dumps.iter().filter(|d| Some(d.pr) == n.added_in_pr && n.id == format!("Graph.Specs.{}", d.spec)).collect();
        if mine.is_empty() {
            continue;
        }
        for res in n.results.iter_mut() {
            if let CheckResult::Examples { examples: list @ None, .. } = res {
                *list = Some(mine.iter().map(|d| {
                    let mut e = d.served();
                    if let ExampleRun::Model { model, .. } = &mut e.run {
                        *model = model_of.get(&Some(d.pr)).cloned();
                    }
                    e
                }).collect());
            }
        }
    }
}

/// Admitted PRs of `run` (correct code) with new specs whose examples the
/// pipeline did not keep: every such PR of a run made before it did.
pub async fn prs_without_examples(pool: &Pool, run_id: &str) -> Result<Vec<u32>> {
    Ok(sqlx::query_scalar(
        "SELECT p.pr FROM pr_runs p WHERE p.run_id = ? AND p.variant = 'correct' AND p.status = 'admitted'
         AND EXISTS (SELECT 1 FROM nodes n WHERE n.pr_run_id = p.id AND n.kind = 'spec')
         AND NOT EXISTS (SELECT 1 FROM examples e WHERE e.pr_run_id = p.id) ORDER BY p.pr",
    )
    .bind(run_id).fetch_all(pool).await?)
}

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ`, without a date library.
fn now_rfc3339() -> String {
    let s = crate::iso(std::time::SystemTime::now());
    format!("{}Z", &s[..19])
}

/// `t` as an ISO time in UTC, to the millisecond: `2026-11-02T21:39:25.123Z`.
pub(crate) fn iso_ms(t: std::time::SystemTime) -> String {
    let d = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dd = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{dd:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, rem % 3600 / 60, rem % 60, d.subsec_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::*;
    use serde_json::json;

    /// Specs a, b, c of PR 1, d of PR 2. Layer 3 ran on PR 1 and flagged b;
    /// on PR 2 its checklist agent failed. The pipeline kept a's examples.
    #[tokio::test]
    async fn intent_and_examples() {
        let d = tempfile::tempdir().unwrap();
        let pool = crate::open(&d.path().join("fvs.db")).await.unwrap();
        add_run(&pool, "r", "full", 0, "x", "{}").await.unwrap();
        let mk = |pr: u32| NewPr { pr, tag: format!("pr-0{pr}"), base_tag: None, variant: "correct".into(), kind: "feature".into(), title: "t".into(), description: "d".into() };
        let (p1, p2) = (add_pr(&pool, "r", &mk(1)).await.unwrap(), add_pr(&pool, "r", &mk(2)).await.unwrap());
        for (pr, prid) in [(1, p1), (2, p2)] {
            let mut m = NewNode::new(&format!("Graph.V{pr}.model"), Kind::Model, "x");
            (m.introduced_pr, m.pr_run_id, m.status) = (Some(pr), Some(prid), Status::Proved);
            add_node(&pool, "r", &m).await.unwrap();
        }
        for (name, pr, prid, extra) in [("a", 1, p1, None), ("b", 1, p1, Some("Intent check: b: its doc and its Lean disagree: x")), ("c", 1, p1, Some(results::INTENT_OK)), ("d", 2, p2, None)] {
            let mut s = NewNode::new(&format!("Graph.Specs.{name}"), Kind::Spec, "x");
            (s.introduced_pr, s.pr_run_id, s.status, s.level) = (Some(pr), Some(prid), Status::Proved, Some("external".into()));
            s.checks = vec![Check { kind: "ok".into(), text: "2 examples behave as expected.".into() }];
            if let Some(t) = extra {
                s.checks.push(Check { kind: if t == results::INTENT_OK { "ok" } else { "failed" }.into(), text: t.into() });
            }
            add_node(&pool, "r", &s).await.unwrap();
        }
        add_gate_log(&pool, p1, None, 3, true, "flag", &json!({ "reason": "b: its doc and its Lean disagree: x" })).await.unwrap();
        add_gate_log(&pool, p2, None, 3, true, "flag", &json!({ "reason": "The requirement checklist did not finish: no file" })).await.unwrap();
        let out = r#"example {"pr": 1, "spec": "a", "good": true, "note": "in order", "holds": true, "run": {"config": "{ tasks := 2 }", "steps": ["Graph.V1.Step.submit"]}}
example {"pr": 1, "spec": "a", "good": false, "note": "out of order", "holds": false, "run": {"events": ["Fvs.Ev.ext (Toolq.Ext.created [])", "Fvs.Ev.ext (Toolq.Ext.started 2)"], "complete": false}}"#;
        for e in results::example_dumps(out) {
            add_example(&pool, "r", p1, &e).await.unwrap();
        }

        let g = graph(&pool, "r", None).await.unwrap().graph;
        let node = |name: &str| g.nodes.iter().find(|n| n.id == format!("Graph.Specs.{name}")).unwrap();
        let intent = |name: &str| -> Vec<serde_json::Value> {
            node(name).results.iter().filter(|r| matches!(r, CheckResult::Intent { .. })).map(|r| serde_json::to_value(r).unwrap()).collect()
        };
        assert_eq!(intent("a"), [json!({"check": "intent", "ok": true, "reason": ""})]);
        assert_eq!(intent("b"), [json!({"check": "intent", "ok": false, "reason": "b: its doc and its Lean disagree: x"})]);
        // A run that already wrote the check doesn't get a second one.
        assert_eq!(intent("c").len(), 1);
        assert!(intent("d").is_empty());

        let ex = serde_json::to_value(node("a").results.iter().find(|r| matches!(r, CheckResult::Examples { .. })).unwrap()).unwrap();
        assert_eq!(ex, json!({"check": "examples", "passed": 2, "failed": 0, "examples": [
            {"good": true, "note": "in order", "passed": true, "run": {"model": "Graph.V1.model", "config": {"tasks": 2}, "steps": ["Graph.V1.Step.submit"]}},
            {"good": false, "note": "out of order", "passed": true, "run": {"events": ["created []", "started 2"], "complete": false}},
        ]}));
        // b's examples weren't kept, so it has no list. The CLI reads a PR from
        // the graph repo only when none of its examples were kept (and PR 2 is not admitted).
        assert!(serde_json::to_value(node("b").results.iter().find(|r| matches!(r, CheckResult::Examples { .. })).unwrap()).unwrap().get("examples").is_none());
        assert_eq!(prs_without_examples(&pool, "r").await.unwrap(), Vec::<u32>::new());
    }
}
