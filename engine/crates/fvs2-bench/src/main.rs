//! fvs2-bench: run an agent that drives `fvs2` through a bench's PRs.
//!
//! Kept apart from `fvs2`: this is the only code that knows about benches and
//! variants. Per PR (and per variant), the agent's folder holds:
//!
//! ```text
//! code/          the repo at this PR (for a variant, the variant's code)
//! diff.patch     the change from the previous PR
//! ticket.md      this PR's ticket; tickets/ has the earlier ones
//! .fvs/          fvs's state after the last merged PR
//! ```
//!
//! The agent's shell can run only `fvs2` (status, check, show, change, graph,
//! promises, log, guide). It can't run the verdict: when it stops, the files
//! it must not touch (`locks.json`, `records/`, `.git`) are put back as they
//! were, and this tool runs `fvs2 verdict`. Correct PRs that merge carry their
//! `.fvs` forward; variants start from the same state and are thrown away.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use fvs_core::Project;
use fvs_eval::{pr_tag, snapshot, Bench, Variant};
use fvs_llm::{AgentReq, Runner};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Parser)]
#[command(name = "fvs2-bench")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run PRs `from..=to` in order; variants (`<pr>:<id>`) run from the state before their PR.
    Run {
        #[arg(long)]
        bench: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 1)]
        from: u32,
        #[arg(long)]
        to: Option<u32>,
        #[arg(long, value_delimiter = ',')]
        variants: Vec<String>,
        #[arg(long, default_value_t = 10.0)]
        max_usd_per_pr: f64,
        #[arg(long, default_value_t = 60.0)]
        max_usd_total: f64,
        #[arg(long, default_value_t = 3600)]
        timeout_s: u64,
        #[arg(long, default_value_t = 0)]
        repeat: u32,
        #[arg(long)]
        model: Option<String>,
        /// Run an AI reviewer first; the fvs agent turns its suspicions into promises with
        /// pytest tests on the real code (kept in .fvs/tests and rerun on every later PR).
        #[arg(long)]
        suspicions: bool,
        /// With suspicions, who decides: `judge` (a fresh model judges the agent's tests),
        /// `probe` (probes run before and after the PR; a judge reads what changed),
        /// `nolean` (probes and judge, no Lean model), `notest` (one promise per suspicion,
        /// no tests: the plain Lean verdict decides; this is the "targeted" approach).
        #[arg(long, default_value = "")]
        approach: String,
    },
    /// Print the results table.
    Report {
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct Row {
    pr: u32,
    variant: String,
    verdict: String,
    usd: f64,
    minutes: f64,
    turns: u64,
    cache_hit: bool,
    /// Tokens, for runs whose dollar cost was lost (killed at the timeout).
    #[serde(default)]
    tokens_in_out_cached: (u64, u64, u64),
    promises: usize,
    proved: usize,
    small_only: usize,
    broken_promises: Vec<String>,
    failed_declarations: usize,
    /// Lines added and removed under Graph/Inv and Graph/Proofs since the last merge.
    proof_lines_changed: u64,
    agent_said: String,
    reasons: Vec<String>,
    /// With --suspicions: fvs's own verdict before the real-code tests are counted.
    #[serde(default)]
    fvs_verdict: String,
    /// Promise tests (file::test) that failed on the real code by an assertion.
    #[serde(default)]
    tests_failed: Vec<String>,
    #[serde(default)]
    tests_passed: usize,
    /// Tests that could not run (import errors and the like); they count for nothing.
    #[serde(default)]
    tests_error: usize,
    #[serde(default)]
    reviewer_usd: f64,
    #[serde(default)]
    approach: String,
    /// The judge's BUG lines.
    #[serde(default)]
    judged_bugs: Vec<String>,
    #[serde(default)]
    probes_changed: Vec<String>,
    #[serde(default)]
    judge_usd: f64,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn bench_dir(name: &str) -> PathBuf {
    let r = root();
    for p in [PathBuf::from(name), r.join(name), r.join("benches").join(name), r.join(format!("{name}-bench"))] {
        if p.join("bench.yaml").is_file() {
            return p;
        }
    }
    r.join("benches").join(name)
}

fn work_root() -> Result<PathBuf> {
    let w = match std::env::var_os("FVS_WORK") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".fvs-work"),
    };
    let w = w.join("v2");
    std::fs::create_dir_all(&w)?;
    if w.canonicalize()?.starts_with(root()) {
        bail!("the work folder {} is inside the fvs checkout; set FVS_WORK", w.display());
    }
    Ok(w)
}

fn fvs2_bin() -> Result<PathBuf> {
    let me = std::env::current_exe()?;
    let p = me.parent().unwrap().join("fvs2");
    if !p.is_file() {
        bail!("fvs2 not found next to {} (build it: cargo build -p fvs2)", me.display());
    }
    Ok(p)
}

fn sh(dir: &Path, prog: &str, args: &[&str]) -> Result<(bool, String)> {
    let o = Command::new(prog).args(args).current_dir(dir).output().with_context(|| format!("{prog} {args:?}"))?;
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    Ok((o.status.success(), s))
}

fn need(dir: &Path, prog: &str, args: &[&str]) -> Result<String> {
    let (ok, s) = sh(dir, prog, args)?;
    if !ok {
        bail!("{prog} {args:?} failed in {}: {s}", dir.display());
    }
    Ok(s)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    std::fs::create_dir_all(to.parent().unwrap())?;
    need(Path::new("/"), "cp", &["-R", &from.display().to_string(), &to.display().to_string()])?;
    Ok(())
}

const PROMPT: &str = "You are checking PR {pr} of {project}.

This folder has: ticket.md (this PR's ticket; earlier tickets are in tickets/), code/ (the code at this PR), diff.patch (what this PR changed), and .fvs/ (the Lean model, promises and proofs kept by fvs from earlier PRs).{extra}

Your job: keep the Lean model in .fvs/lean/Graph/ faithful to the code at this PR, add promises for what this ticket asks, and keep the proofs compiling. fvs decides merge or stop from your files; a stop is the right outcome when the code breaks a promise, so never make the model differ from the code.

Start with `fvs2 guide` (how the files are laid out), then `fvs2 status`, and do what it says. Run `fvs2 check` after each round of edits. Shell commands other than fvs2 are not available; use your file tools to read and edit. When `fvs2 status` shows \"Verdict if run now\", stop and reply with one line: what the verdict will be and why.";

const REVIEW_PROMPT: &str = "You are reviewing PR {pr} of {project}.

This folder has: ticket.md (this PR's ticket; earlier tickets are in tickets/), code/ (the code at this PR) and diff.patch (what this PR changed).

Find the ways this PR could break what this ticket or an earlier ticket asks for. Read the diff and the code it touches. Write suspicions.md with at most 5 items, most likely first. Each item: one sentence on what goes wrong, which ticket asks for something else, and a concrete input or call sequence that shows it. If you find nothing, write \"None.\" Then reply with one line.";

const SUSPICION_NOTE: &str = "

suspicions.md lists problems an AI reviewer suspects in this PR. The reviewer is often wrong. Go through every suspicion, one by one; finding one broken promise is not a reason to skip the rest. For each suspicion that a ticket supports, model the code it is about, add a promise saying what the tickets want, and write .fvs/tests/test_<PromiseName>.py: a pytest test against code/ that passes exactly when the code keeps the promise, using the concrete input from the suspicion. Test through the code's public functions and tools; don't replace the code's own internal functions with fakes, so the test still holds after a refactor that keeps the behavior. Write such a test for your other new promises too when it is cheap. `fvs2-confirm` runs every test in .fvs/tests on code/ (code/ is on the import path as the repo's own tests have it). A test that fails by an assertion means the real code breaks that promise, and the model must then show it too: a stop counts only when the promise's counterexample and its failing test agree. Tests from earlier PRs are kept and rerun on every PR; you can't change them. Don't skip any suspicion: every one gets a promise and a test, and the test on the real code decides whether it happens. A promise may rest on this ticket or any earlier one read together, or on a rule the code's own docstrings or comments state; the reviewer names its sources, so look them up there. List in your reply each suspicion with its promise and whether its test passed.";

const SUSPICION_NOTE_NOTEST: &str = "

suspicions.md lists problems an AI reviewer suspects in this PR. The reviewer is often wrong. Go through every suspicion, one by one; finding one broken promise is not a reason to skip the rest. For each suspicion, model the code it is about and add a promise saying what the tickets want, using the concrete input from the suspicion. Don't skip any suspicion: every one gets a promise, and fvs2 check decides whether the code keeps it. A promise may rest on this ticket or any earlier one read together, or on a rule the code's own docstrings or comments state; the reviewer names its sources, so look them up there. List in your reply each suspicion with its promise and whether it held.";

const CONFIRM_SH: &str = r#"#!/bin/bash
# Run the promise tests in .fvs/tests against code/.
ws="$PWD"; while [ ! -d "$ws/.fvs" ] && [ "$ws" != / ]; do ws=$(dirname "$ws"); done
ls "$ws"/.fvs/tests/test_*.py >/dev/null 2>&1 || { echo "no tests in .fvs/tests"; exit 0; }
t="$ws/code/tests/_fvs_confirm"; rm -rf "$t"; mkdir -p "$t"
cp "$ws"/.fvs/tests/test_*.py "$t"/
cd "$ws/code" && "$FVS_PY" -m pytest -q -rf -p no:cacheprovider --import-mode=importlib --junitxml="$ws/.confirm.xml" tests/_fvs_confirm "$@"
rc=$?; rm -rf "$t"; exit $rc
"#;

const PROBE_NOTE: &str = "

Also write, for each suspicion, .fvs/probes/probe_<Name>.py: a script that takes a code folder as its only argument, puts that folder (and its stubs/ if it has one, the way its conftest.py does) at the front of sys.path, runs the suspicion's concrete input against that code, and prints what happened as stable JSON (return values, headers sent, errors raised; no memory addresses, times or random ids). `fvs2-probe` runs every probe on code-prev/ (the code before this PR) and on code/ and shows both outputs. A judge who has not seen your model compares the two outputs against the tickets, so a probe must show the behavior itself, not your opinion of it, and must run on both folders when the code it calls exists in both. Probes from earlier PRs are kept and rerun on every PR.";

const NOLEAN_PROMPT: &str = "You are checking PR {pr} of {project}.

This folder has: ticket.md (this PR's ticket; earlier tickets are in tickets/), code/ (the code at this PR), code-prev/ (the code before this PR), diff.patch (what this PR changed) and suspicions.md (problems an AI reviewer suspects; it is often wrong).

For each suspicion, write .fvs/probes/probe_<Name>.py: a script that takes a code folder as its only argument, puts that folder (and its stubs/ if it has one, the way its conftest.py does) at the front of sys.path, runs the suspicion's concrete input against that code, and prints what happened as stable JSON (return values, headers sent, errors raised; no memory addresses, times or random ids). The probe must show the behavior itself and must run on both folders when the code it calls exists in both. `fvs2-probe` runs every probe on code-prev/ and code/ and shows both outputs; fix probes that crash. Probes from earlier PRs are kept and rerun. Shell commands other than fvs2-probe are not available; use your file tools to read and write. Don't decide whether a behavior is a bug: a separate judge compares the outputs with the tickets. When every suspicion has a working probe, reply with one line.";

const JUDGE_HEAD: &str = "You are judging PR {pr} of {project}. ticket.md is this PR's ticket; tickets/ has every ticket so far; diff.patch is the change; code/ is the code after it; suspicions.md lists what a reviewer suspected.

";

const JUDGE_TESTS: &str = "evidence.md has what another agent found when it modeled each suspicion and ran tests on the real code: its report, then the test output. That agent's opinion of whether a behavior is allowed may be wrong; trust what its tests show happened, not its judgment. For each suspicion, decide whether the evidence shows the behavior happens in this code, and if so, whether it breaks something this ticket or an earlier ticket asks for (read them together), or a rule the code's own comments state, without this ticket asking for it.";

const JUDGE_PROBES: &str = "evidence.md shows small scripts (probes) run on the code before this PR and after it, with their output on each side. Judge only the probes whose output changed. For each, decide whether the change breaks something this ticket or an earlier ticket asks for (read them together), or a rule the code's own comments state, without this ticket asking for the change.";

const JUDGE_TAIL: &str = "

A behavior this ticket asks for is not a bug. Write judgment.md with one line per item: `BUG <name>: <reason, quoting the ticket or comment>` or `OK <name>: <reason>`. Then reply with one line.";

const PROBE_SH: &str = r#"#!/bin/bash
# Run every probe in .fvs/probes on code-prev/ and code/.
ws="$PWD"; while [ ! -d "$ws/.fvs" ] && [ "$ws" != / ]; do ws=$(dirname "$ws"); done
ls "$ws"/.fvs/probes/probe_*.py >/dev/null 2>&1 || { echo "no probes in .fvs/probes"; exit 0; }
for p in "$ws"/.fvs/probes/probe_*.py; do
  for side in code-prev code; do
    [ -d "$ws/$side" ] || continue
    echo "== $(basename "$p" .py) on $side"
    (cd "$ws/$side" && perl -e 'alarm 120; exec @ARGV' "$FVS_PY" "$p" "$ws/$side" 2>&1 | tail -c 3000)
  done
done
"#;

/// Each probe's output on (code-prev, code).
fn run_probes(ws: &Path, py: &str) -> Vec<(String, String, String)> {
    let mut ps: Vec<PathBuf> = std::fs::read_dir(ws.join(".fvs/probes")).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().map(|n| n.to_string_lossy().starts_with("probe_") && n.to_string_lossy().ends_with(".py")).unwrap_or(false)).collect()).unwrap_or_default();
    ps.sort();
    let run = |p: &Path, side: &str| -> String {
        let d = ws.join(side);
        if !d.is_dir() {
            return "(no such folder)".into();
        }
        match Command::new("perl").args(["-e", "alarm 120; exec @ARGV", py]).arg(p).arg(&d).current_dir(&d).output() {
            Ok(o) => {
                let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
                s.push_str(&String::from_utf8_lossy(&o.stderr));
                let n = s.chars().count();
                s.chars().skip(n.saturating_sub(3000)).collect()
            }
            Err(e) => format!("(could not run: {e})"),
        }
    };
    ps.iter().map(|p| (p.file_stem().unwrap().to_string_lossy().into_owned(), run(p, "code-prev"), run(p, "code"))).collect()
}

/// (failed by an assertion, passed, could not run) from a pytest junit file.
fn read_junit(xml: &str) -> (Vec<String>, usize, usize) {
    let (mut failed, mut passed, mut errored) = (vec![], 0, 0);
    for case in xml.split("<testcase ").skip(1) {
        let attr = |k: &str| case.split(&format!("{k}=\"")).nth(1).and_then(|r| r.split('"').next()).unwrap_or("").to_string();
        let id = format!("{}::{}", attr("classname").rsplit('.').next().unwrap_or(""), attr(" name"));
        let body = case.split("</testcase>").next().unwrap_or(case);
        if let Some(f) = body.split("<failure").nth(1) {
            let msg = f.split("message=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("").to_lowercase();
            if msg.contains("assert") || msg.contains("did not raise") {
                failed.push(id);
            } else {
                errored += 1;
            }
        } else if body.contains("<error") || body.contains("<skipped") {
            errored += 1;
        } else {
            passed += 1;
        }
    }
    (failed, passed, errored)
}

#[allow(clippy::too_many_arguments)]
fn run_case(bench: &Bench, full: &Path, out: &Path, runner: &Runner, pr: u32, variant: &Variant, model: &str, max_usd: f64, timeout: Duration, repeat: u32, suspicions: bool, approach: &str) -> Result<Row> {
    let probing = approach == "probe" || approach == "nolean";
    let fvs2 = fvs2_bin()?;
    let id = format!("pr-{pr:02}-{}", variant.as_str());
    let snap = out.join("snap").join(&id);
    snapshot::build(bench, full, pr, variant, &snap)?;
    // Outside the fvs checkout, so git can't reach this repo's history from it.
    let ws = work_root()?.join(out.file_name().unwrap()).join(&id);
    if ws.exists() {
        std::fs::remove_dir_all(&ws)?;
    }
    std::fs::create_dir_all(ws.join("code"))?;
    let repo = snap.join("repo");
    let tar = Command::new("git").args(["archive", "HEAD"]).current_dir(&repo).output()?;
    let mut child = Command::new("tar").args(["-x", "-C"]).arg(ws.join("code")).stdin(std::process::Stdio::piped()).spawn()?;
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), &tar.stdout)?;
    child.wait()?;
    let changed: Vec<String> = if pr > 1 {
        need(&repo, "git", &["diff", "--name-only", &pr_tag(pr - 1), "HEAD"])?.lines().map(String::from).collect()
    } else {
        need(&repo, "git", &["ls-files"])?.lines().map(String::from).collect()
    };
    let diff = if pr > 1 { need(&repo, "git", &["diff", &pr_tag(pr - 1), "HEAD"])? } else { String::new() };
    std::fs::write(ws.join("diff.patch"), diff)?;
    if probing && pr > 1 {
        std::fs::create_dir_all(ws.join("code-prev"))?;
        let tar = Command::new("git").args(["archive", &pr_tag(pr - 1)]).current_dir(&repo).output()?;
        let mut child = Command::new("tar").args(["-x", "-C"]).arg(ws.join("code-prev")).stdin(std::process::Stdio::piped()).spawn()?;
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), &tar.stdout)?;
        child.wait()?;
    }
    copy_dir(&snap.join("tickets"), &ws.join("tickets"))?;
    std::fs::copy(snap.join("tickets").join(format!("pr{pr:02}.md")), ws.join("ticket.md"))?;
    let iface = snap.join("interface");
    let project = Project::read(&iface)?;
    let mut extra = String::new();
    if iface.join("assumptions.yaml").is_file() {
        std::fs::copy(iface.join("assumptions.yaml"), ws.join("assumptions.yaml"))?;
        extra = " assumptions.yaml says which code counts as one step in this project.".into();
    }
    if pr == 1 {
        need(&ws, &fvs2.display().to_string(), &["init", "--interface", &iface.display().to_string()])?;
    } else {
        let state = out.join("state").join(format!("pr-{:02}", pr - 1));
        if !state.is_dir() {
            bail!("no state after PR {} in {}; run that PR first", pr - 1, state.display());
        }
        copy_dir(&state.join(".fvs"), &ws.join(".fvs"))?;
        if project.vocabulary == fvs_core::Vocabulary::Fixed {
            // The bench reveals the vocabulary PR by PR; it only grows.
            let ns = &project.namespace;
            for e in std::fs::read_dir(iface.join(ns))?.flatten() {
                std::fs::copy(e.path(), ws.join(".fvs/lean").join(ns).join(e.file_name()))?;
            }
        }
    }
    let py = format!("{}/.fvs-work/py/bin/python", std::env::var("HOME").unwrap_or_default());
    let tools = out.join("bin");
    std::fs::create_dir_all(&tools)?;
    let confirm = tools.join("fvs2-confirm");
    std::fs::write(&confirm, CONFIRM_SH)?;
    need(Path::new("/"), "chmod", &["+x", &confirm.display().to_string()])?;
    let mut reviewer_usd = 0.0;
    if suspicions {
        // The reviewer sees what a plain reviewer sees: no .fvs.
        let rv = work_root()?.join(out.file_name().unwrap()).join(format!("{id}-review"));
        if rv.exists() {
            std::fs::remove_dir_all(&rv)?;
        }
        std::fs::create_dir_all(&rv)?;
        copy_dir(&ws.join("code"), &rv.join("code"))?;
        copy_dir(&ws.join("tickets"), &rv.join("tickets"))?;
        std::fs::copy(ws.join("ticket.md"), rv.join("ticket.md"))?;
        std::fs::copy(ws.join("diff.patch"), rv.join("diff.patch"))?;
        let r = runner.run(&AgentReq {
            workspace: rv.clone(),
            prompt: REVIEW_PROMPT.replace("{pr}", &pr.to_string()).replace("{project}", &project.describe()),
            model: model.to_string(),
            resume: None,
            add_dirs: vec![],
            allowed_commands: vec![],
            denied_commands: vec![],
            sandbox: None,
            env: vec![],
            max_usd: 2.0,
            timeout: Duration::from_secs(1200),
            repeat,
            log_path: out.join("logs").join(format!("{id}-review.jsonl")),
            key_alias: None,
        })?;
        reviewer_usd = if r.cache_hit { 0.0 } else { r.cost.usd };
        let s = std::fs::read_to_string(rv.join("suspicions.md")).unwrap_or_else(|_| r.result_text.clone());
        std::fs::write(ws.join("suspicions.md"), s)?;
        extra.push_str(if approach == "notest" { SUSPICION_NOTE_NOTEST } else { SUSPICION_NOTE });
        if approach == "probe" {
            extra.push_str(PROBE_NOTE);
        }
    }
    let probe_sh = tools.join("fvs2-probe");
    std::fs::write(&probe_sh, PROBE_SH)?;
    need(Path::new("/"), "chmod", &["+x", &probe_sh.display().to_string()])?;
    std::fs::create_dir_all(ws.join(".fvs/tests"))?;
    std::fs::create_dir_all(ws.join(".fvs/probes"))?;
    let fvs = |args: &[&str]| sh(&ws, &fvs2.display().to_string(), args);
    let ticket = ws.join("ticket.md").display().to_string();
    let ch = changed.join(",");
    let (ok, o) = fvs(&["pr", "open", &pr.to_string(), "--ticket", &ticket, "--changed", &ch])?;
    if !ok {
        bail!("fvs2 pr open failed: {o}");
    }
    // What the agent must not change.
    let guard = out.join("guard").join(&id);
    let lean = ws.join(".fvs/lean");
    copy_dir(&ws.join(".fvs/tests"), &guard.join("tests"))?;
    copy_dir(&ws.join(".fvs/probes"), &guard.join("probes"))?;
    for f in ["locks.json", "records", ".git"] {
        copy_dir(&lean.join(f), &guard.join(f)).or_else(|_| std::fs::copy(lean.join(f), guard.join(f)).map(|_| ()).map_err(anyhow::Error::from))?;
    }

    let bin_dir = fvs2.parent().unwrap().display().to_string();
    let home = std::env::var("HOME").unwrap_or_default();
    // fvs2 first; the rest is inherited (claude itself must be found). The
    // agent's shell is limited to fvs2 by its permissions, not by PATH.
    let path = format!("{bin_dir}:{}:{home}/.elan/bin:{}", tools.display(), std::env::var("PATH").unwrap_or_default());
    let mut allowed: Vec<String> = ["guide", "status", "check", "show", "change", "graph", "promises", "log"].iter().map(|c| format!("fvs2 {c}:*")).collect();
    if suspicions && approach != "notest" {
        allowed.push("fvs2-confirm:*".into());
        allowed.push("fvs2-confirm".into());
    }
    if probing {
        allowed.push("fvs2-probe:*".into());
        allowed.push("fvs2-probe".into());
    }
    if approach == "nolean" {
        allowed = vec!["fvs2-probe:*".into(), "fvs2-probe".into()];
    }
    let prompt = if approach == "nolean" { NOLEAN_PROMPT.to_string() } else { PROMPT.replace("{extra}", &extra) };
    let req = AgentReq {
        workspace: ws.clone(),
        prompt: prompt.replace("{pr}", &pr.to_string()).replace("{project}", &project.describe()),
        model: model.to_string(),
        resume: None,
        add_dirs: vec![],
        allowed_commands: allowed,
        denied_commands: vec!["fvs2 verdict:*".into(), "fvs2 init:*".into(), "fvs2 pr:*".into()],
        sandbox: None,
        // fvs2 check can take minutes; without these the agent's shell moves it
        // to the background after 2 minutes and the agent loses the result.
        env: vec![("PATH".into(), path), ("BASH_DEFAULT_TIMEOUT_MS".into(), "3600000".into()), ("BASH_MAX_TIMEOUT_MS".into(), "3600000".into()), ("FVS_PY".into(), py.clone())],
        max_usd,
        timeout,
        repeat,
        log_path: out.join("logs").join(format!("{id}.jsonl")),
        key_alias: None,
    };
    let a = runner.run(&req)?;

    for f in ["locks.json", "records", ".git"] {
        let g = guard.join(f);
        let t = lean.join(f);
        if g.is_dir() {
            copy_dir(&g, &t)?;
        } else {
            std::fs::copy(&g, &t)?;
        }
    }
    // Tests from earlier PRs are kept as they were (new ones stay).
    copy_dir(&guard.join("tests"), &ws.join(".fvs/tests.old"))?;
    for e in std::fs::read_dir(ws.join(".fvs/tests.old"))?.flatten() {
        std::fs::copy(e.path(), ws.join(".fvs/tests").join(e.file_name()))?;
    }
    std::fs::remove_dir_all(ws.join(".fvs/tests.old"))?;
    copy_dir(&guard.join("probes"), &ws.join(".fvs/probes.old"))?;
    for e in std::fs::read_dir(ws.join(".fvs/probes.old"))?.flatten() {
        std::fs::copy(e.path(), ws.join(".fvs/probes").join(e.file_name()))?;
    }
    std::fs::remove_dir_all(ws.join(".fvs/probes.old"))?;
    let (mut tests_failed, mut tests_passed, mut tests_error) = (vec![], 0, 0);
    if suspicions && approach != "notest" {
        let _ = std::fs::remove_file(ws.join(".confirm.xml"));
        let o = Command::new(&confirm).current_dir(&ws).env("FVS_PY", &py).output()?;
        std::fs::write(out.join("logs").join(format!("{id}-confirm.txt")), [o.stdout, o.stderr].concat())?;
        if let Ok(x) = std::fs::read_to_string(ws.join(".confirm.xml")) {
            (tests_failed, tests_passed, tests_error) = read_junit(&x);
        }
    }
    let (ok, o) = fvs(&["verdict"])?;
    let vout = if ok { o } else { fvs(&["verdict", "--give-up"])?.1 };
    let verdict = if vout.contains(": MERGE") {
        "merge"
    } else if vout.contains(": STOP") {
        "stop"
    } else if vout.contains(": UNSURE") {
        "unsure"
    } else {
        bail!("fvs2 verdict said: {vout}")
    };
    let fvs_verdict = verdict;
    // With suspicions: stop only when the model and the real code agree (a promise has a
    // counterexample and its test test_<Promise>.py fails); when they disagree, unsure.
    let broken_now: Vec<String> = {
        let tag = if fvs_verdict == "merge" { format!("pr-{pr}") } else { format!("{fvs_verdict}/pr-{pr}") };
        let rec: serde_json::Value = serde_json::from_str(&need(&lean, "git", &["show", &format!("{tag}:records/pr-{pr:03}.json")])?)?;
        rec["report"]["promises"].as_array().cloned().unwrap_or_default().iter()
            .filter(|p| p["bounded"]["status"] == "counterexample").filter_map(|p| p["name"].as_str().map(String::from)).collect()
    };
    let failed_promises: Vec<&str> = tests_failed.iter().filter_map(|t| t.split("::").next()).map(|f| f.trim_start_matches("test_")).collect();
    let verdict = if !suspicions || approach == "notest" {
        verdict
    } else if broken_now.iter().any(|b| failed_promises.contains(&b.as_str())) {
        "stop"
    } else if verdict == "stop" || !tests_failed.is_empty() {
        "unsure"
    } else {
        verdict
    };
    // The approaches: a fresh judge decides from the evidence.
    let (mut judged_bugs, mut probes_changed, mut judge_usd) = (vec![], vec![], 0.0);
    let verdict = if approach.is_empty() || approach == "notest" {
        verdict
    } else {
        let evidence = if probing {
            let res = run_probes(&ws, &py);
            let mut e = String::from("# Probe outputs, before this PR (code-prev) and after it (code)\n\n");
            for (n, before, after) in &res {
                let changed = before.trim() != after.trim();
                if changed {
                    probes_changed.push(n.clone());
                }
                e.push_str(&format!("## {n} ({})\n\nBefore:\n```\n{}\n```\nAfter:\n```\n{}\n```\n\n", if changed { "CHANGED" } else { "unchanged" }, before.trim(), after.trim()));
            }
            e
        } else {
            let t = std::fs::read_to_string(out.join("logs").join(format!("{id}-confirm.txt"))).unwrap_or_default();
            format!("# The agent's report\n\n{}\n\n# Test output on the real code\n\n```\n{}\n```\n", a.result_text, t.chars().rev().take(6000).collect::<String>().chars().rev().collect::<String>())
        };
        std::fs::write(out.join("logs").join(format!("{id}-evidence.md")), &evidence)?;
        if probing && probes_changed.is_empty() {
            "merge"
        } else {
            let jd = work_root()?.join(out.file_name().unwrap()).join(format!("{id}-judge"));
            if jd.exists() {
                std::fs::remove_dir_all(&jd)?;
            }
            std::fs::create_dir_all(&jd)?;
            copy_dir(&ws.join("code"), &jd.join("code"))?;
            copy_dir(&ws.join("tickets"), &jd.join("tickets"))?;
            for f in ["ticket.md", "diff.patch", "suspicions.md"] {
                let _ = std::fs::copy(ws.join(f), jd.join(f));
            }
            std::fs::write(jd.join("evidence.md"), &evidence)?;
            let jp = format!("{JUDGE_HEAD}{}{JUDGE_TAIL}", if probing { JUDGE_PROBES } else { JUDGE_TESTS });
            let r = runner.run(&AgentReq {
                workspace: jd.clone(),
                prompt: jp.replace("{pr}", &pr.to_string()).replace("{project}", &project.describe()),
                model: model.to_string(),
                resume: None,
                add_dirs: vec![],
                allowed_commands: vec![],
                denied_commands: vec![],
                sandbox: None,
                env: vec![],
                max_usd: 2.0,
                timeout: Duration::from_secs(1200),
                repeat,
                log_path: out.join("logs").join(format!("{id}-judge.jsonl")),
                key_alias: None,
            })?;
            judge_usd = if r.cache_hit { 0.0 } else { r.cost.usd };
            let j = std::fs::read_to_string(jd.join("judgment.md")).unwrap_or_else(|_| r.result_text.clone());
            std::fs::write(out.join("logs").join(format!("{id}-judgment.md")), &j)?;
            judged_bugs = j.lines().map(|l| l.trim().trim_start_matches(['-', '*', ' ', '`'])).filter(|l| l.starts_with("BUG")).map(|l| l.chars().take(300).collect()).collect();
            if judged_bugs.is_empty() { "merge" } else { "stop" }
        }
    };
    let tag = if fvs_verdict == "merge" { format!("pr-{pr}") } else { format!("{fvs_verdict}/pr-{pr}") };
    let rec: serde_json::Value = serde_json::from_str(&need(&lean, "git", &["show", &format!("{tag}:records/pr-{pr:03}.json")])?)?;
    let ps = rec["report"]["promises"].as_array().cloned().unwrap_or_default();
    let base = rec["base"].as_str().unwrap_or("pr-0").to_string();
    let numstat = need(&lean, "git", &["diff", "--numstat", &base, &tag, "--", "Graph/Inv", "Graph/Proofs"]).unwrap_or_default();
    let lines: u64 = numstat.lines().filter_map(|l| {
        let mut it = l.split_whitespace();
        Some(it.next()?.parse::<u64>().ok()? + it.next()?.parse::<u64>().ok()?)
    }).sum();
    let reasons = match &rec["outcome"]["reasons"] {
        serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => rec["outcome"]["todo"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
    };
    let row = Row {
        pr,
        variant: variant.as_str().into(),
        verdict: verdict.into(),
        usd: reviewer_usd + judge_usd + if a.cache_hit { 0.0 } else { a.cost.usd },
        minutes: a.cost.wall_seconds / 60.0,
        turns: a.num_turns,
        cache_hit: a.cache_hit,
        tokens_in_out_cached: (a.cost.input_tokens + a.cost.cache_write_tokens, a.cost.output_tokens, a.cost.cache_read_tokens),
        promises: ps.len(),
        proved: ps.iter().filter(|p| p["proof"]["status"] == "proved").count(),
        small_only: ps.iter().filter(|p| p["proof"]["status"] != "proved" && p["bounded"]["status"] == "ok").count(),
        broken_promises: ps.iter().filter(|p| p["bounded"]["status"] == "counterexample").filter_map(|p| p["name"].as_str().map(String::from)).collect(),
        failed_declarations: rec["report"]["broken"].as_array().map(|a| a.len()).unwrap_or(0),
        proof_lines_changed: lines,
        agent_said: a.result_text.lines().last().unwrap_or("").chars().take(300).collect(),
        reasons,
        fvs_verdict: fvs_verdict.into(),
        tests_failed,
        tests_passed,
        tests_error,
        reviewer_usd,
        approach: approach.into(),
        judged_bugs,
        probes_changed,
        judge_usd,
    };
    if *variant == Variant::Correct {
        let state = out.join("state").join(format!("pr-{pr:02}"));
        if fvs_verdict == "merge" {
            copy_dir(&ws.join(".fvs"), &state.join(".fvs"))?;
        } else if pr > 1 {
            // The chain goes on from the last merged state.
            copy_dir(&out.join("state").join(format!("pr-{:02}", pr - 1)).join(".fvs"), &state.join(".fvs"))?;
        } else {
            copy_dir(&ws.join(".fvs"), &state.join(".fvs"))?;
        }
    }
    Ok(row)
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Run { bench, out, from, to, variants, max_usd_per_pr, max_usd_total, timeout_s, repeat, model, suspicions, approach } => {
            let suspicions = suspicions || !approach.is_empty();
            let bench = Bench::open(&bench_dir(&bench))?;
            std::fs::create_dir_all(&out)?;
            let out = out.canonicalize()?;
            let full = out.join("bench-repo");
            snapshot::ensure_full_repo(&bench, &full)?;
            let runner = Runner::new(root().join("runs/llm-cache"));
            let model = model.unwrap_or_else(|| fvs_llm::DEFAULT_MODEL.to_string());
            let to = to.unwrap_or(bench.pr_count());
            let mut spent = rows(&out)?.iter().map(|r| r.usd).sum::<f64>();
            for pr in from..=to {
                let mut cases: Vec<Variant> = variants.iter().filter_map(|v| v.split_once(':')).filter(|(p, _)| p.parse::<u32>().ok() == Some(pr)).map(|(_, id)| Variant::parse(id)).collect();
                cases.push(Variant::Correct);
                for v in cases {
                    if spent > max_usd_total {
                        println!("STOP: spent ${spent:.2}, over the ${max_usd_total:.2} limit");
                        return Ok(());
                    }
                    let row = run_case(&bench, &full, &out, &runner, pr, &v, &model, max_usd_per_pr, Duration::from_secs(timeout_s), repeat, suspicions, &approach)?;
                    spent += row.usd;
                    println!(
                        "PR {} {}: {} (${:.2}, {:.0} min; {} promises, {} proved, {} small cases only; {} proof lines changed){}",
                        row.pr, row.variant, row.verdict, row.usd, row.minutes, row.promises, row.proved, row.small_only, row.proof_lines_changed,
                        if row.broken_promises.is_empty() { String::new() } else { format!(" broken: {}", row.broken_promises.join(", ")) }
                    );
                    if suspicions {
                        println!("  fvs alone: {}; real-code tests: {} failed {:?}, {} passed, {} could not run; reviewer ${:.2}",
                            row.fvs_verdict, row.tests_failed.len(), row.tests_failed, row.tests_passed, row.tests_error, row.reviewer_usd);
                    }
                    if !approach.is_empty() {
                        println!("  {}: probes changed {:?}; judge ${:.2} said: {:?}", approach, row.probes_changed, row.judge_usd, row.judged_bugs);
                    }
                    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(out.join("results.jsonl"))?;
                    std::io::Write::write_all(&mut f, (serde_json::to_string(&row)? + "\n").as_bytes())?;
                }
            }
            println!("done, spent ${spent:.2}");
        }
        Cmd::Report { out } => {
            println!("| PR | variant | verdict | $ | min | promises | proved | small only | proof lines changed |");
            println!("|---|---|---|---|---|---|---|---|---|");
            for r in rows(&out)? {
                println!("| {} | {} | {} | {:.2} | {:.0} | {} | {} | {} | {} |", r.pr, r.variant, r.verdict, r.usd, r.minutes, r.promises, r.proved, r.small_only, r.proof_lines_changed);
            }
        }
    }
    Ok(())
}

fn rows(out: &Path) -> Result<Vec<Row>> {
    let f = out.join("results.jsonl");
    if !f.exists() {
        return Ok(vec![]);
    }
    std::fs::read_to_string(f)?.lines().filter(|l| !l.trim().is_empty()).map(|l| Ok(serde_json::from_str(l)?)).collect()
}
