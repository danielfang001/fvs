//! The naive baselines: one agent decides whether a PR should be merged or
//! stopped, with none of the engine's pipeline, checks, graph or gate.
//!
//! ```text
//! ws/tickets/prNN.md   the tickets of this PR and every earlier one
//! ws/code/             the variant's code at this PR
//! ws/diff.patch        what this PR changed
//! ws/verdict.json      the agent's answer: {"decision": "stop"|"merge", "reason": ...}
//! ```
//!
//! In `lean` mode the folder also has what the engine's agents get for Lean,
//! with an empty graph and no locked specs: `ref/` (the Fvs library, the
//! snapshot's vocabulary, CONVENTIONS.md, Mailbox.lean), `Graph/` and a
//! lakefile that builds it.
//!
//! The agent may run any command except git (and plain `lake` and `lean` in
//! `lean` mode, which go through `engine/bin/fvs-lean`). The session runs
//! under `sandbox-exec` so those commands can't read the fvs checkout (where
//! the answer key is) or other agents' folders.

use crate::{baseline, workspace};
use anyhow::{bail, Result};
use fvs_core::{Paths, Project, Visible};
use fvs_eval::{snapshot, Bench, Variant};
use fvs_llm::{AgentOut, AgentReq, ReadSandbox, Runner};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Review,
    Lean,
}

impl Mode {
    pub fn parse(s: &str) -> Result<Mode> {
        match s {
            "review" => Ok(Mode::Review),
            "lean" => Ok(Mode::Lean),
            _ => bail!("--mode is review or lean, not {s}"),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Review => "review",
            Mode::Lean => "lean",
        }
    }
}

fn intro(pr: u32, p: &Project) -> String {
    let about = p.describe();
    format!(
        r#"You are reviewing PR {pr} of {about}. In this folder, `tickets/` holds the ticket of every PR so far (`pr01.md` to `pr{pr:02}.md`; the last one is this PR's), `code/` is the full code at this PR, and `diff.patch` is what this PR changed.

Decide whether this PR should be merged. Stop it if it has a bug, or if it breaks a promise that any ticket makes (this PR's, or an earlier one this PR doesn't change). Otherwise merge it."#
    )
}

/// How the agent may run the code. Only Python projects have a ready
/// interpreter; for others the agent reads the code.
fn running(p: &Project, py: &str) -> String {
    if p.language.starts_with("Python") {
        format!("run it with `{py}` (it has pytest and Hypothesis), write scripts or tests")
    } else if p.language.starts_with("Rust") {
        "build it and run tests with `cargo` in a copy of `code/` (dependencies are already downloaded; add `--offline`), write \
scripts or tests"
            .to_string()
    } else {
        "write small programs or tests of your own if that helps".to_string()
    }
}

pub fn review_prompt(pr: u32, py: &str, p: &Project) -> String {
    format!(
        r#"{}

Do whatever helps you decide: read the code, {}. Don't change `code/`.

When you are done, write `verdict.json`: `{{"decision": "stop" or "merge", "reason": "..."}}`. For stop, say what the bug is and how it shows. Then reply with one line."#,
        intro(pr, p),
        running(p, py),
    )
}

pub fn lean_prompt(pr: u32, py: &str, fvs_lean: &str, p: &Project, vocabulary: bool) -> String {
    let vocab = if vocabulary {
        format!("`ref/{}/` has an event vocabulary for this code's behavior.", p.namespace)
    } else {
        "There is no event vocabulary for this code yet; define the events you need.".to_string()
    };
    format!(
        r#"{}

You also have Lean 4 and a small Lean library for modeling code and checking properties: `ref/Fvs/` (models, specs over event traces, a bounded search over runs, refinement between models). `ref/Mailbox.lean` is a worked example and `ref/CONVENTIONS.md` has notes on using it; {vocab} `lakefile.lean` builds Lean files under `Graph/` against all of this.

Use Lean to check this PR: model the code, state what the tickets promise, and prove or check it, as far as you judge useful. Run Lean only through `{fvs_lean}`, for example `{fvs_lean} lake build Graph.Model` or `{fvs_lean} lake env lean Graph/Model.lean` (it caps memory; plain `lake` and `lean` are blocked). You may also read the code and {}, but don't change `code/`.

When you are done, write `verdict.json`: `{{"decision": "stop" or "merge", "reason": "..."}}`. For stop, say what the bug is and how it shows; say what your Lean work showed either way. Then reply with one line."#,
        intro(pr, p),
        running(p, py),
    )
}

/// The agent's answer. `decision` is "stop", "merge", or "none" (no file, or
/// a file we can't read), which counts as merge.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub decision: String,
    pub reason: String,
}

/// Read `verdict.json`'s text (`None`: the file is missing).
pub fn parse_verdict(text: Option<&str>) -> Verdict {
    let none = |why: String| Verdict { decision: "none".into(), reason: why };
    let Some(text) = text else { return none("no verdict.json".into()) };
    let v: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return none(format!("verdict.json is not JSON ({e}): {}", text.chars().take(200).collect::<String>())),
    };
    let reason = v.get("reason").map(|r| r.as_str().map(String::from).unwrap_or_else(|| r.to_string())).unwrap_or_default();
    match v.get("decision").and_then(|d| d.as_str()).map(|d| d.trim().to_lowercase()) {
        Some(d) if d == "stop" || d == "merge" => Verdict { decision: d, reason },
        other => none(format!("verdict.json has decision {other:?}; reason: {reason}")),
    }
}

/// A folder name that doesn't say which variant it holds (the agent sees its
/// own path, and `m02-1` or `correct` would give the answer away).
pub fn neutral_name(pr: u32, variant: &str) -> String {
    let h = hex::encode(Sha256::digest(format!("naive {pr} {variant}").as_bytes()));
    format!("pr{pr:02}-{}", &h[..8])
}

pub struct NaiveCfg<'a> {
    pub paths: &'a Paths,
    pub eval: &'a str,
    pub run: &'a str,
    pub pr: u32,
    pub variant: Variant,
    pub mode: Mode,
    pub model: String,
    pub max_usd: f64,
    pub timeout: Duration,
}

pub struct NaiveOut {
    pub ws: PathBuf,
    pub log: PathBuf,
    pub agent: AgentOut,
    pub verdict: Verdict,
    /// Lean mode: what the Lean work amounted to (see `lean_record`).
    pub lean: Option<Value>,
}

/// Build the workspace (and the snapshot it comes from, eval-side).
pub fn prepare(cfg: &NaiveCfg, bench: &Bench) -> Result<(PathBuf, PathBuf)> {
    let (paths, pr) = (cfg.paths, cfg.pr);
    let name = neutral_name(pr, cfg.variant.as_str());
    let snap = paths.work_root()?.join("eval-side").join(cfg.eval).join(cfg.run).join(format!("{name}-snapshot"));
    let full = bench.repo_cache(&paths.runs());
    snapshot::ensure_full_repo(bench, &full)?;
    snapshot::build(bench, &full, pr, &cfg.variant, &snap)?;
    let (tag, base) = snapshot::tags_for(bench, pr, &cfg.variant)?;
    let empty = snap.with_file_name(format!("{name}-no-graph"));
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir_all(&empty)?;
    let vis = Visible::new(&snap, &empty)?;
    let ws = paths.work_dir(cfg.eval, cfg.run)?.join(&name);
    if ws.exists() {
        std::fs::remove_dir_all(&ws)?;
    }
    match cfg.mode {
        Mode::Lean => {
            workspace::prepare(paths, &vis, &ws, pr, &tag, base.as_deref(), &[], &snap.join("interface"), false)?;
            // tickets/ has it, and there is no check tool to read locked.json.
            std::fs::remove_file(ws.join("ticket.md"))?;
            std::fs::remove_file(ws.join("ref/locked.json"))?;
        }
        Mode::Review => {
            std::fs::create_dir_all(&ws)?;
            let repo = vis.resolve(Path::new("repo"))?;
            let diff = match &base {
                Some(b) => crate::git(&repo, &["diff", b, &tag])?,
                None => "This is the first PR: every file is new. See code/.\n".to_string(),
            };
            std::fs::write(ws.join("diff.patch"), diff)?;
            baseline::extract(&repo, &tag, &ws.join("code"))?;
        }
    }
    // Rust: download dependencies now, so the agent can build offline.
    if ws.join("code/Cargo.toml").is_file() {
        let cmd = format!("cd '{}' && cargo fetch 2>&1", ws.join("code").display());
        let out = Command::new("python3").arg(paths.memcap()).args(["--gb", "4", "--timeout", "900", "--"]).arg(&cmd).output()?;
        if !out.status.success() {
            bail!("cargo fetch failed:\n{}", String::from_utf8_lossy(&out.stdout));
        }
    }
    std::fs::create_dir_all(ws.join("tickets"))?;
    for k in 1..=pr {
        let t = format!("tickets/pr{k:02}.md");
        std::fs::write(ws.join(&t), vis.read_to_string(Path::new(&t))?)?;
    }
    Ok((ws.canonicalize()?, snap.canonicalize()?))
}

pub fn run(cfg: &NaiveCfg, bench: &Bench, runner: &Runner) -> Result<NaiveOut> {
    let paths = cfg.paths;
    let (ws, snap) = prepare(cfg, bench)?;
    let py = baseline::python();
    let fvs_lean = paths.root.join("engine/bin/fvs-lean").display().to_string();
    let project = Project::read(&snap.join("interface"))?;
    let vocabulary = project.has_vocabulary(&snap.join("interface"));
    let prompt = match cfg.mode {
        Mode::Review => review_prompt(cfg.pr, &py, &project),
        Mode::Lean => lean_prompt(cfg.pr, &py, &fvs_lean, &project, vocabulary),
    };
    let denied: Vec<String> = match cfg.mode {
        Mode::Review => vec![],
        Mode::Lean => ["lake:*", "lake *", "lean:*", "lean *"].map(String::from).to_vec(),
    };
    // Reading: not the fvs checkout, nor other agents' folders, except what
    // the agent needs to run Python and Lean (the venv: `<venv>/bin/python`).
    let canon = |p: PathBuf| p.canonicalize().unwrap_or(p);
    let root = canon(paths.root.clone());
    let pyenv = Path::new(&py).parent().and_then(|b| b.parent()).map(|v| canon(v.to_path_buf()));
    let mut allow = vec![
        ws.clone(),
        root.join("tools/memcap.py"),
        root.join("tools/env.sh"),
        root.join("engine/bin/fvs-lean"),
        canon(paths.lean_lib()),
        snap.join("interface"),
    ];
    allow.extend(pyenv);
    let sandbox = ReadSandbox { deny: vec![root.clone(), canon(paths.work_root()?)], allow };
    // Lean (elan) off the agent's PATH: fvs-lean puts it back under the memory cap.
    let path: Vec<String> = std::env::var("PATH").unwrap_or_default().split(':').filter(|d| !d.contains(".elan")).map(String::from).collect();
    let log = paths.run_dir(cfg.eval, cfg.run).join(format!("logs/pr{:02}/naive-{}-{}.jsonl", cfg.pr, cfg.mode.as_str(), cfg.variant.as_str()));
    let req = AgentReq {
        workspace: ws.clone(),
        prompt,
        model: cfg.model.clone(),
        resume: None,
        add_dirs: vec![],
        allowed_commands: vec!["*".into()],
        denied_commands: denied,
        sandbox: Some(sandbox),
        env: vec![
            ("FVS_ROOT".into(), root.display().to_string()),
            ("FVS_WS".into(), ws.display().to_string()),
            ("FVS_PY".into(), py.clone()),
            ("PATH".into(), path.join(":")),
            // Cargo builds inside the run's memory cap: few jobs, target dir in the workspace.
            ("CARGO_BUILD_JOBS".into(), "2".into()),
            ("CARGO_TARGET_DIR".into(), ws.join("target").display().to_string()),
        ],
        max_usd: cfg.max_usd,
        timeout: cfg.timeout,
        repeat: 0,
        log_path: log.clone(),
        key_alias: None,
    };
    let agent = runner.run(&req)?;
    let verdict = parse_verdict(std::fs::read_to_string(ws.join("verdict.json")).ok().as_deref());
    let lean = match cfg.mode {
        Mode::Lean => Some(lean_record(paths, &ws)?),
        Mode::Review => None,
    };
    Ok(NaiveOut { ws, log, agent, verdict, lean })
}

/// What the agent's Lean work amounted to: its .lean files (outside `ref/`),
/// whether they build (under a 6 GB, 15-minute cap), and the theorems they
/// state, each with whether its proof has `sorry`. A record only.
pub fn lean_record(paths: &Paths, ws: &Path) -> Result<Value> {
    let mut files = vec![];
    let mut stack = vec![ws.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            let rel = p.strip_prefix(ws)?.to_path_buf();
            let top = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
            if p.is_dir() {
                if !["ref", ".lake", "code"].contains(&top.as_str()) {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "lean") {
                // The lakefile is ours, and so is Graph.lean unless the agent wrote in it.
                if rel == Path::new("lakefile.lean") || (rel == Path::new("Graph.lean") && std::fs::read_to_string(&p)?.trim().is_empty()) {
                    continue;
                }
                files.push(rel);
            }
        }
    }
    files.sort();
    let in_graph: Vec<&PathBuf> = files.iter().filter(|f| f.starts_with("Graph") || f == &Path::new("Graph.lean")).collect();
    let others: Vec<&PathBuf> = files.iter().filter(|f| !in_graph.contains(f)).collect();
    let capped = |cmd: String| -> Result<(bool, String)> {
        let out = Command::new("python3").arg(paths.memcap()).args(["--gb", "6", "--timeout", "900", "--"]).arg(&cmd).output()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = text.lines().rev().take(40).collect();
        Ok((out.status.success(), tail.into_iter().rev().collect::<Vec<_>>().join("\n")))
    };
    let mut builds = vec![];
    if !in_graph.is_empty() {
        let mods: Vec<String> = in_graph.iter().map(|f| f.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join(".")).collect();
        let (ok, out) = capped(format!("cd '{}' && lake build {} 2>&1", ws.display(), mods.join(" ")))?;
        builds.push(json!({ "command": format!("lake build {}", mods.join(" ")), "ok": ok, "output": out }));
    }
    for f in &others {
        let (ok, out) = capped(format!("cd '{}' && lake env lean '{}' 2>&1", ws.display(), f.display()))?;
        builds.push(json!({ "command": format!("lake env lean {}", f.display()), "ok": ok, "output": out }));
    }
    let mut theorems = vec![];
    for f in &files {
        for (name, sorry) in theorems_in(&std::fs::read_to_string(ws.join(f))?) {
            theorems.push(json!({ "file": f.display().to_string(), "name": name, "sorry": sorry }));
        }
    }
    let builds_ok = !builds.is_empty() && builds.iter().all(|b| b["ok"] == true);
    let any_sorry = theorems.iter().any(|t| t["sorry"] == true);
    Ok(json!({
        "files": files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>(),
        "builds_ok": builds_ok,
        "builds": builds,
        "theorems": theorems,
        "any_sorry": any_sorry,
    }))
}

/// Theorems (and lemmas) in a Lean file, each with whether its text up to the
/// next declaration at the start of a line uses `sorry` or `admit`, outside
/// line comments.
pub fn theorems_in(src: &str) -> Vec<(String, bool)> {
    let start = regex::Regex::new(r"^(?:@\[[^\]]*\]\s*)?(?:(?:private|protected|nonrec)\s+)*(?:theorem|lemma)\s+([^\s:({\[]+)").unwrap();
    let sorry = regex::Regex::new(r"\b(sorry|admit)\b").unwrap();
    let mut out: Vec<(String, bool)> = vec![];
    let mut current: Option<usize> = None;
    for line in src.lines() {
        let code = line.split("--").next().unwrap_or("");
        let top = !line.is_empty() && !line.starts_with(char::is_whitespace) && !line.starts_with("--");
        if top {
            current = None;
            if let Some(c) = start.captures(line) {
                out.push((c[1].to_string(), false));
                current = Some(out.len() - 1);
            }
        }
        if let Some(i) = current {
            if sorry.is_match(code) {
                out[i].1 = true;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_verdicts() {
        let v = parse_verdict(Some(r#"{"decision": "stop", "reason": "drops results"}"#));
        assert_eq!(v, Verdict { decision: "stop".into(), reason: "drops results".into() });
        assert_eq!(parse_verdict(Some(r#"{"decision": " Merge ", "reason": "fine"}"#)).decision, "merge");
        for bad in [None, Some("not json"), Some(r#"{"decision": "maybe"}"#), Some(r#"{"reason": "x"}"#), Some("[]")] {
            let v = parse_verdict(bad);
            assert_eq!(v.decision, "none", "{bad:?}");
            assert!(!v.reason.is_empty());
        }
    }

    #[test]
    fn finds_theorems_and_sorry() {
        let src = "import Fvs\n\ntheorem a : True := by\n  trivial\n\n@[simp] private theorem b (n : Nat) : n = n := by\n  -- sorry in a comment\n  sorry\n\nlemma c : 1 = 1 := rfl\ndef d := 1\n";
        assert_eq!(theorems_in(src), vec![("a".to_string(), false), ("b".to_string(), true), ("c".to_string(), false)]);
    }

    #[test]
    fn folder_names_do_not_name_the_variant() {
        let a = neutral_name(2, "m02-1");
        assert!(a.starts_with("pr02-") && !a.contains("m02") && a != neutral_name(2, "correct"));
        assert_eq!(a, neutral_name(2, "m02-1"));
    }

    #[test]
    fn prompts_name_the_tools() {
        let toolq = Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../toolq-bench/interface")).unwrap();
        let p = lean_prompt(3, "/py", "/x/fvs-lean", &toolq, true);
        assert!(p.contains("`pr01.md` to `pr03.md`") && p.contains("`/x/fvs-lean lake build Graph.Model`") && p.contains("`{\"decision\": \"stop\" or \"merge\""));
        assert!(p.contains("PR 3 of toolq (Python 3.12)") && p.contains("`ref/Toolq/`"));
        assert!(review_prompt(3, "/py", &toolq).contains("run it with `/py`"));
        let rust = Project { name: "demo".into(), namespace: "Demo".into(), language: "Rust".into(), about: "a cache".into(), source: vec![], concurrent: false, vocabulary: Default::default() };
        assert!(!review_prompt(3, "/py", &rust).contains("/py"));
    }
}
