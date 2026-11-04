//! Events for the live view (DESIGN.md section 10). Agent steps come from the
//! session's stream log, followed while the call runs.

use fvs_store::{events, Pool};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Shorten to at most `n` characters, marking the cut.
pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
}

/// Where each draft stands after a check, for the live view's pending nodes,
/// or `None` if the check says nothing about drafts.
/// A specs check gives `bounded`: `ok` (held on every bounded run), `cex` (a
/// bounded run breaks it) or `unchecked`. A proofs check gives `proof`:
/// `proved`, `refuted` or `none`.
pub fn draft_states(kind: crate::check::Kind, report: &[String], v: &str) -> Option<Value> {
    use crate::check::{self, Kind};
    match kind {
        Kind::Specs => {
            let drafts: Vec<Value> = serde_json::from_str(report.iter().find_map(|l| l.strip_prefix("info drafts "))?).ok()?;
            Some(Value::Array(
                drafts
                    .into_iter()
                    .map(|mut d| {
                        let name = d["name"].as_str().unwrap_or("").to_string();
                        let lines: Vec<&String> = report
                            .iter()
                            .filter(|l| l.contains(&format!("bounded run: {name} |")) || l.contains(&format!("bounded runs: {name} |")))
                            .collect();
                        let bounded = if lines.iter().any(|l| l.starts_with("FAIL")) {
                            "cex"
                        } else if lines.is_empty() {
                            "unchecked"
                        } else {
                            "ok"
                        };
                        d["bounded"] = json!(bounded);
                        d
                    })
                    .collect(),
            ))
        }
        Kind::Proofs => {
            let names: Vec<String> = serde_json::from_str(report.iter().find_map(|l| l.strip_prefix("info draft names "))?).ok()?;
            let (proved, refuted) = (check::proved(report, v, &names), check::refuted(report));
            Some(Value::Array(
                names
                    .iter()
                    .map(|n| {
                        let proof = if proved.contains(n) { "proved" } else if refuted.contains(n) { "refuted" } else { "none" };
                        json!({ "name": n, "proof": proof })
                    })
                    .collect(),
            ))
        }
        Kind::Model | Kind::Reprove | Kind::Mutants => None,
    }
}

/// The step events in one line of `claude -p` stream output (kind, data).
/// `names` maps tool-use ids to tool names, so a result can name its tool.
pub fn steps(line: &Value, stage: &str, round: u32, names: &mut HashMap<String, String>) -> Vec<(&'static str, Value)> {
    let mut out = vec![];
    let Some(content) = line["message"]["content"].as_array() else { return out };
    match line["type"].as_str() {
        Some("assistant") => {
            for c in content {
                match c["type"].as_str() {
                    Some("text") => {
                        let text = c["text"].as_str().unwrap_or_default().trim();
                        if !text.is_empty() {
                            out.push(("agent_text", json!({ "stage": stage, "round": round, "text": clip(text, 1000) })));
                        }
                    }
                    Some("tool_use") => {
                        let tool = c["name"].as_str().unwrap_or_default().to_string();
                        let i = &c["input"];
                        let target = ["file_path", "command", "pattern", "path"]
                            .iter()
                            .find_map(|k| i[*k].as_str())
                            .unwrap_or_default();
                        names.insert(c["id"].as_str().unwrap_or_default().to_string(), tool.clone());
                        out.push(("agent_tool", json!({ "stage": stage, "round": round, "tool": tool, "target": clip(target, 300) })));
                    }
                    _ => {}
                }
            }
        }
        Some("user") => {
            for c in content.iter().filter(|c| c["type"] == "tool_result") {
                let text = match &c["content"] {
                    Value::String(s) => s.clone(),
                    Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                    _ => String::new(),
                };
                let tool = names.get(c["tool_use_id"].as_str().unwrap_or_default()).cloned().unwrap_or_default();
                let ok = !c["is_error"].as_bool().unwrap_or(false);
                out.push(("agent_tool_result", json!({ "stage": stage, "round": round, "tool": tool, "ok": ok, "preview": clip(text.trim(), 600) })));
            }
        }
        _ => {}
    }
    out
}

/// Follows a session log while the agent call runs, writing step events. `stop`
/// it after the call returns; it reads what is left, then ends.
pub struct Follower {
    stop: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Follower {
    pub fn start(pool: Pool, run: String, pr: u32, stage: String, round: u32, log: PathBuf) -> Follower {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let task = tokio::spawn(async move {
            let (mut offset, mut partial, mut names) = (0u64, String::new(), HashMap::new());
            loop {
                let done = flag.load(Ordering::SeqCst);
                let mut chunk = String::new();
                if let Ok(mut f) = std::fs::File::open(&log) {
                    if f.seek(SeekFrom::Start(offset)).is_ok() {
                        if let Ok(n) = f.read_to_string(&mut chunk) {
                            offset += n as u64;
                        }
                    }
                }
                partial.push_str(&chunk);
                while let Some(i) = partial.find('\n') {
                    let line: String = partial.drain(..=i).collect();
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        for (kind, data) in steps(&v, &stage, round, &mut names) {
                            // The live view is a convenience: a failed write never stops a run.
                            let _ = events::add(&pool, &run, Some(pr), kind, data).await;
                        }
                    }
                }
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });
        Follower { stop, task }
    }

    pub async fn finish(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_states_from_reports() {
        use crate::check::Kind;
        let specs: Vec<String> = [
            r#"info drafts [{"name": "a", "level": "external", "covers": ["R1"], "doc": "A."}, {"name": "b", "level": "external", "covers": [], "doc": "B."}]"#,
            "ok holds on bounded runs: a | { n := 1 } | cex none | explored 5 | complete true",
            "FAIL the model breaks this draft on a bounded run: b | { n := 1 } | cex (some [x]) | explored 5 | complete false. Either ...",
        ]
        .map(String::from)
        .to_vec();
        let d = draft_states(Kind::Specs, &specs, "V1").unwrap();
        assert_eq!(d[0]["bounded"], "ok");
        assert_eq!(d[1]["bounded"], "cex");
        assert_eq!(d[0]["doc"], "A.");
        let proofs: Vec<String> = [
            r#"info draft names ["a","b","c"]"#,
            "ok 'Graph.Proofs.a_V1' depends on axioms: [propext]",
            "ok statement Graph.Proofs.a_V1",
            "ok refuted b: Graph.Proofs.b_V1_false",
        ]
        .map(String::from)
        .to_vec();
        let d = draft_states(Kind::Proofs, &proofs, "V1").unwrap();
        assert_eq!(d, json!([{"name": "a", "proof": "proved"}, {"name": "b", "proof": "refuted"}, {"name": "c", "proof": "none"}]));
        assert!(draft_states(Kind::Model, &[], "V1").is_none());
    }

    #[test]
    fn turns_stream_lines_into_steps() {
        let mut names = HashMap::new();
        let a: Value = serde_json::from_str(r#"{"type":"assistant","message":{"content":[
            {"type":"text","text":"Writing the model."},
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"/x/fvs-check model"}}]}}"#).unwrap();
        let s = steps(&a, "model", 0, &mut names);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0], ("agent_text", json!({"stage": "model", "round": 0, "text": "Writing the model."})));
        assert_eq!(s[1].1["target"], "/x/fvs-check model");
        let u: Value = serde_json::from_str(r#"{"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","is_error":false,"content":[{"type":"text","text":"FAIL x\n1 FAIL"}]}]}}"#).unwrap();
        let s = steps(&u, "model", 0, &mut names);
        assert_eq!(s[0], ("agent_tool_result", json!({"stage": "model", "round": 0, "tool": "Bash", "ok": true, "preview": "FAIL x\n1 FAIL"})));
        assert!(steps(&json!({"type": "system"}), "model", 0, &mut names).is_empty());
    }

    #[tokio::test]
    async fn follows_a_log_while_it_grows() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let pool = fvs_store::open(&d.path().join("fvs.db")).await.unwrap();
        fvs_store::graph::add_run(&pool, "r", "full", 0, "x", "{}").await.unwrap();
        let log = d.path().join("model-0.jsonl");
        let mut f = std::fs::File::create(&log).unwrap();
        let follower = Follower::start(pool.clone(), "r".into(), 1, "model".into(), 0, log.clone());
        let text = |t: &str| format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{t}"}}]}}}}"#);
        writeln!(f, "{}", text("first")).unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
        // Seen while the call is still running.
        assert_eq!(events::after(&pool, "r", 0, 10).await.unwrap().len(), 1);
        // A line written in two pieces counts once, when it is complete.
        let second = text("second");
        write!(f, "{}", &second[..20]).unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        writeln!(f, "{}", &second[20..]).unwrap();
        follower.finish().await;
        let evs = events::after(&pool, "r", 0, 10).await.unwrap();
        assert_eq!(evs.iter().map(|e| e.data["text"].as_str().unwrap()).collect::<Vec<_>>(), vec!["first", "second"]);
        assert!(evs.iter().all(|e| e.pr == Some(1) && e.kind == "agent_text"));
    }

    #[test]
    fn clips_long_text() {
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("abc", 4), "abc");
    }
}
