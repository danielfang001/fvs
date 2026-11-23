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

#[allow(clippy::too_many_arguments)]
fn run_case(bench: &Bench, full: &Path, out: &Path, runner: &Runner, pr: u32, variant: &Variant, model: &str, max_usd: f64, timeout: Duration, repeat: u32) -> Result<Row> {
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
    for f in ["locks.json", "records", ".git"] {
        copy_dir(&lean.join(f), &guard.join(f)).or_else(|_| std::fs::copy(lean.join(f), guard.join(f)).map(|_| ()).map_err(anyhow::Error::from))?;
    }

    let bin_dir = fvs2.parent().unwrap().display().to_string();
    let home = std::env::var("HOME").unwrap_or_default();
    // fvs2 first; the rest is inherited (claude itself must be found). The
    // agent's shell is limited to fvs2 by its permissions, not by PATH.
    let path = format!("{bin_dir}:{home}/.elan/bin:{}", std::env::var("PATH").unwrap_or_default());
    let allowed = ["guide", "status", "check", "show", "change", "graph", "promises", "log"].iter().map(|c| format!("fvs2 {c}:*")).collect();
    let req = AgentReq {
        workspace: ws.clone(),
        prompt: PROMPT.replace("{pr}", &pr.to_string()).replace("{project}", &project.describe()).replace("{extra}", &extra),
        model: model.to_string(),
        resume: None,
        add_dirs: vec![],
        allowed_commands: allowed,
        denied_commands: vec!["fvs2 verdict:*".into(), "fvs2 init:*".into(), "fvs2 pr:*".into()],
        sandbox: None,
        env: vec![("PATH".into(), path)],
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
    let tag = if verdict == "merge" { format!("pr-{pr}") } else { format!("{verdict}/pr-{pr}") };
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
        usd: if a.cache_hit { 0.0 } else { a.cost.usd },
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
    };
    if *variant == Variant::Correct {
        let state = out.join("state").join(format!("pr-{pr:02}"));
        if verdict == "merge" {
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
        Cmd::Run { bench, out, from, to, variants, max_usd_per_pr, max_usd_total, timeout_s, repeat, model } => {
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
                    let row = run_case(&bench, &full, &out, &runner, pr, &v, &model, max_usd_per_pr, Duration::from_secs(timeout_s), repeat)?;
                    spent += row.usd;
                    println!(
                        "PR {} {}: {} (${:.2}, {:.0} min; {} promises, {} proved, {} small cases only; {} proof lines changed){}",
                        row.pr, row.variant, row.verdict, row.usd, row.minutes, row.promises, row.proved, row.small_only, row.proof_lines_changed,
                        if row.broken_promises.is_empty() { String::new() } else { format!(" broken: {}", row.broken_promises.join(", ")) }
                    );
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
