//! The property-test baseline: what industry does today. Each PR, an agent
//! reads the ticket and the code and writes Hypothesis tests; the suite
//! carries over from PR to PR. No Lean, no graph, no gate. The eval harness
//! scores it by running the suite on the PR's mutants.

use crate::{git, Engine, PrSummary};
use anyhow::{bail, Result};
use fvs_core::Visible;
use fvs_eval::{snapshot, Bench, Variant};
use fvs_llm::AgentReq;
use fvs_store::graph::{self, NewPr};
use std::path::Path;
use std::process::Command;

/// Where the suite after PR `pr` is kept: `runs/<eval>/<run>/tests/after-prNN/`.
pub fn suite_dir(run_dir: &Path, pr: u32) -> std::path::PathBuf {
    run_dir.join(format!("tests/after-pr{pr:02}"))
}

/// The Python the tests run with (pytest and Hypothesis installed).
pub fn python() -> String {
    std::env::var("FVS_PY").unwrap_or_else(|_| format!("{}/.fvs-work/py/bin/python", std::env::var("HOME").unwrap_or_default()))
}

pub fn prompt(pr: u32, script: &str) -> String {
    format!(
        r#"You are working on PR {pr} of a Python codebase, in this folder. `ticket.md` is the PR's ticket, `code/` is the code at this PR (the package is importable as it is laid out there), and `diff.patch` is what this PR changed. `tests/` holds the tests written for earlier PRs; it is empty at PR 1.

Write property-based tests with Hypothesis and pytest, in `tests/test_*.py`, that check the code does what this ticket asks and still does everything the earlier tests check. Keep the earlier tests unless this ticket changes the behavior they test; then update them to the new behavior.
- Test behavior a caller can see through the public API, including under concurrency (several threads submitting, several workers) where the code is concurrent.
- The suite must pass on the code in `code/`. Do not edit `code/`.
- Keep the whole suite under 2 minutes, and make each test deterministic enough that it does not fail at random on correct code.

Run the suite with `{script}` (no arguments). Finish with a short list of what the tests check."#
    )
}

impl Engine<'_> {
    pub async fn run_tests_baseline(&self, bench: &Bench, pr: u32) -> Result<PrSummary> {
        let mut summary = PrSummary::default();
        let rd = self.run_dir();
        let snap = rd.join("snapshot");
        let full = bench.repo_cache(&self.paths.runs());
        snapshot::ensure_full_repo(bench, &full)?;
        snapshot::build(bench, &full, pr, &Variant::Correct, &snap)?;
        let (tag, base) = snapshot::tags_for(bench, pr, &Variant::Correct)?;
        if !graph::run_exists(self.pool, &self.cfg.run).await? {
            let config = serde_json::json!({ "model": self.cfg.model, "max_usd_per_call": self.cfg.max_usd_per_call, "condition": "property_tests" });
            let commit = git(&self.paths.root, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
            graph::add_run(self.pool, &self.cfg.run, &self.cfg.condition, self.cfg.repeat, commit.trim(), &config.to_string()).await?;
        }
        let empty = rd.join("no-graph");
        std::fs::create_dir_all(&empty)?;
        let vis = Visible::new(&snap, &empty)?;
        let ticket = crate::parse_ticket(&vis.read_to_string(Path::new(&format!("tickets/pr{pr:02}.md")))?);
        let pr_run_id = graph::add_pr(self.pool, &self.cfg.run, &NewPr {
            pr,
            tag: tag.clone(),
            base_tag: base.clone(),
            variant: "correct".into(),
            kind: if base.is_none() { "initial" } else { "feature" }.into(),
            title: ticket.title.clone(),
            description: ticket.description.clone(),
        })
        .await?;
        summary.pr_run_id = pr_run_id;
        graph::set_pr_started(self.pool, pr_run_id).await?;
        let t0 = std::time::Instant::now();

        // The workspace: ticket, diff, code, and the suite so far.
        let ws = self.paths.work_dir(&self.cfg.eval, &self.cfg.run)?.join(format!("pr{pr:02}"));
        if ws.exists() {
            std::fs::remove_dir_all(&ws)?;
        }
        std::fs::create_dir_all(ws.join("tests"))?;
        let repo = vis.resolve(Path::new("repo"))?;
        std::fs::write(ws.join("ticket.md"), vis.read_to_string(Path::new(&format!("tickets/pr{pr:02}.md")))?)?;
        let diff = match &base {
            Some(b) => git(&repo, &["diff", b, &tag])?,
            None => "This is the first PR: every file is new. See code/.\n".to_string(),
        };
        std::fs::write(ws.join("diff.patch"), diff)?;
        extract(&repo, &tag, &ws.join("code"))?;
        if pr > 1 {
            let prev = suite_dir(&rd, pr - 1);
            if !prev.is_dir() {
                bail!("no test suite after PR {} in this run; run that PR first", pr - 1);
            }
            copy_tests(&prev, &ws.join("tests"))?;
        }

        let script = self.paths.root.join("engine/bin/fvs-pytest").display().to_string();
        let log = rd.join(format!("logs/pr{pr:02}/tests-0.jsonl"));
        let req = AgentReq {
            workspace: ws.clone(),
            prompt: prompt(pr, &script),
            model: self.cfg.model.clone(),
            resume: None,
            add_dirs: vec![],
            allowed_commands: vec![script.clone()],
            denied_commands: vec![],
            sandbox: None,
            env: vec![
                ("FVS_ROOT".into(), self.paths.root.display().to_string()),
                ("FVS_WS".into(), ws.display().to_string()),
                ("FVS_PY".into(), python()),
            ],
            max_usd: self.cfg.max_usd_per_call,
            timeout: self.cfg.call_timeout,
            repeat: self.cfg.repeat,
            log_path: log.clone(),
            key_alias: None,
        };
        let started_at = fvs_store::iso(std::time::SystemTime::now());
        let (runner, call) = (self.runner.clone(), req.clone());
        let out = tokio::task::spawn_blocking(move || runner.run(&call)).await??;
        self.log_call(pr_run_id, "tests", &out, &log, started_at).await?;
        summary.calls = 1;
        summary.agent_seconds = out.cost.wall_seconds;
        summary.usd = if out.cache_hit { 0.0 } else { out.cost.usd };
        if !out.ok {
            graph::set_pr_status(self.pool, pr_run_id, "failed", None).await?;
            bail!("the test-writing agent failed: {}", out.result_text);
        }
        // Keep the suite for the next PR, and run it once on the correct code.
        let keep = suite_dir(&rd, pr);
        let _ = std::fs::remove_dir_all(&keep);
        copy_tests(&ws.join("tests"), &keep)?;
        let (passed, text) = run_suite(self.paths, &keep, &ws.join("code"))?;
        summary.notes.push(format!("suite on the correct code: {}", if passed { "passes".to_string() } else { format!("FAILS:\n{text}") }));
        summary.notes.push(format!("agent said: {}", out.result_text));
        graph::set_pr_status(self.pool, pr_run_id, if passed { "admitted" } else { "failed" }, None).await?;
        summary.wall_seconds = t0.elapsed().as_secs_f64();
        Ok(summary)
    }
}

/// The code at `tag` (no .git) into `dst`.
pub fn extract(repo: &Path, tag: &str, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    let st = Command::new("sh").arg("-c").arg(format!("git -C '{}' archive {tag} | tar -x -C '{}'", repo.display(), dst.display())).status()?;
    if !st.success() {
        bail!("extracting the code at {tag} failed");
    }
    Ok(())
}

/// Copy `test_*.py` files and helpers (every .py and conftest), not caches.
pub fn copy_tests(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let p = e?.path();
        if p.is_file() && p.extension().is_some_and(|x| x == "py") {
            std::fs::copy(&p, dst.join(p.file_name().unwrap()))?;
        }
    }
    Ok(())
}

/// Run a suite on a code folder: (passed, last lines of output). Capped at
/// 4 GB and 2 minutes (the suite's own limit); a timeout counts as a failure.
pub fn run_suite(paths: &fvs_core::Paths, tests: &Path, code: &Path) -> Result<(bool, String)> {
    let tmp = tempdir_near(tests)?;
    copy_tests(tests, &tmp.join("tests"))?;
    let cmd = format!(
        "cd '{}' && PYTHONPATH='{}' PYTHONDONTWRITEBYTECODE=1 '{}' -m pytest -q -p no:cacheprovider tests 2>&1",
        tmp.display(),
        code.display(),
        python()
    );
    let out = Command::new("python3").arg(paths.memcap()).args(["--gb", "4", "--timeout", "120", "--"]).arg(&cmd).output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let _ = std::fs::remove_dir_all(&tmp);
    let tail: Vec<&str> = text.lines().rev().take(40).collect();
    Ok((out.status.success(), tail.into_iter().rev().collect::<Vec<_>>().join("\n")))
}

fn tempdir_near(p: &Path) -> Result<std::path::PathBuf> {
    let base = std::env::temp_dir().join(format!("fvs-suite-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
    let _ = p;
    std::fs::create_dir_all(&base)?;
    Ok(base)
}
