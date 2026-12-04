//! fvs: keeps a project's promises in Lean and checks each PR against them.
//!
//! Like git, it keeps its state in a `.fvs` folder and every command reads
//! and updates that state. An agent (or a person) runs:
//!
//! ```text
//! fvs pr open 7 --ticket ticket.md     start checking PR 7
//! fvs status                           what changed, what broke, what to do next
//! fvs check                            compile, reuse old proofs, check every promise
//! fvs show <name>                      a declaration, its error, what imports it
//! fvs change <promise> --quote "..."   declare that the ticket changes a promise
//! fvs verdict                          merge or stop, recorded and tagged
//! fvs log                              one line per PR
//! fvs promises                         every promise and where it stands
//! fvs graph                            what each promise rests on, read from Lean
//! ```

mod check;
mod graph;
mod lean;
mod repo;

use anyhow::{bail, Context, Result};
use check::{Bounded, Proof, Report, Verdict};
use clap::{Parser, Subcommand};
use repo::{Change, Lock, OpenPr, Repo};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "fvs", about = "Keep a codebase's promises in Lean and check every PR against them")]
struct Cli {
    /// Work in this folder instead of the current one.
    #[arg(short = 'C', global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Make `.fvs` here from an interface folder (project.yaml and <Ns>/Events.lean, WF.lean).
    Init {
        #[arg(long)]
        interface: PathBuf,
    },
    /// Start or inspect the PR being checked.
    Pr {
        #[command(subcommand)]
        cmd: PrCmd,
    },
    /// What changed, what broke, and what to do next.
    Status,
    /// Compile everything, reuse old proofs, check every promise.
    Check {
        /// Print the full report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show a declaration (a lemma, promise or proof), its last error and what imports it.
    Show { name: String },
    /// Declare that this PR changes or removes a locked promise, quoting the ticket.
    Change {
        promise: String,
        #[arg(long)]
        quote: String,
    },
    /// Decide merge or stop from the checks, record it and tag it.
    Verdict {
        /// Record "unsure" when the checks can't be finished.
        #[arg(long)]
        give_up: bool,
    },
    /// One line per PR.
    Log,
    /// Every promise, when it was made, and where it stands.
    Promises,
    /// How to write the model, promises, invariants and proofs.
    Guide,
    /// What each promise, proof and lemma uses, read from Lean.
    Graph {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum PrCmd {
    Open {
        pr: u32,
        #[arg(long)]
        ticket: PathBuf,
        #[arg(long)]
        title: Option<String>,
        /// Files of the project's code this PR changes, comma-separated.
        #[arg(long, value_delimiter = ',')]
        changed: Option<Vec<String>>,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("fvs: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let here = cli.dir.clone().unwrap_or_else(|| PathBuf::from("."));
    if let Cmd::Guide = &cli.cmd {
        print!("{}", include_str!("guide.md"));
        return Ok(());
    }
    if let Cmd::Init { interface } = &cli.cmd {
        let r = repo::init(&here, interface)?;
        println!("Made {} for {}. Next: `fvs pr open 1 --ticket <file>`.", r.root.display(), r.project.describe());
        return Ok(());
    }
    let repo = Repo::find(&here)?;
    match cli.cmd {
        Cmd::Init { .. } | Cmd::Guide => unreachable!(),
        Cmd::Pr { cmd: PrCmd::Open { pr, ticket, title, changed } } => pr_open(&repo, pr, &ticket, title, changed),
        Cmd::Status => status(&repo),
        Cmd::Check { json } => {
            let pr = need_pr(&repo)?;
            let r = run_check(&repo, &pr)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print_report(&r, &pr);
            }
            Ok(())
        }
        Cmd::Show { name } => show(&repo, &name),
        Cmd::Change { promise, quote } => change(&repo, &promise, &quote),
        Cmd::Verdict { give_up } => verdict(&repo, give_up),
        Cmd::Log => log(&repo),
        Cmd::Promises => promises(&repo),
        Cmd::Graph { json } => {
            let broken: std::collections::BTreeSet<String> = match last_check(&repo)? {
                Some(r) => r.broken.iter().map(|b| lean::module_of(&b.file)).chain(r.blocked.keys().cloned()).collect(),
                None => Default::default(),
            };
            let g = graph::graph(&repo, &broken)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&g)?);
            } else {
                print!("{}", g.render());
            }
            Ok(())
        }
    }
}

fn need_pr(repo: &Repo) -> Result<OpenPr> {
    repo.open_pr()?.context("no PR open; run `fvs pr open <n> --ticket <file>`")
}

fn pr_open(repo: &Repo, pr: u32, ticket: &PathBuf, title: Option<String>, changed: Option<Vec<String>>) -> Result<()> {
    if let Some(p) = repo.open_pr()? {
        bail!("PR {} is open; finish it with `fvs verdict` first", p.pr);
    }
    let last = repo.last_merged()?;
    if pr <= last {
        bail!("PR {pr} is not after the last merged PR ({last})");
    }
    let text = std::fs::read_to_string(ticket).with_context(|| format!("reading {}", ticket.display()))?;
    let title = title.unwrap_or_else(|| text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim_start_matches('#').trim().to_string());
    let p = OpenPr { pr, title, ticket: text, base: format!("pr-{last}"), changed, changes: vec![] };
    repo.save_pr(&p)?;
    println!("PR {pr} open: {}", p.title);
    status(repo)
}

fn run_check(repo: &Repo, pr: &OpenPr) -> Result<Report> {
    let r = check::check(repo, pr)?;
    std::fs::write(repo.root.join("last-check.json"), serde_json::to_string_pretty(&r)?)?;
    Ok(r)
}

fn last_check(repo: &Repo) -> Result<Option<Report>> {
    let f = repo.root.join("last-check.json");
    if !f.exists() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&std::fs::read_to_string(f)?)?))
}

/// The files of `changed` the model covers (all of them when `source` is empty).
fn modeled<'a>(repo: &Repo, changed: &'a [String]) -> Vec<&'a String> {
    let src = &repo.project.source;
    changed.iter().filter(|f| src.is_empty() || src.iter().any(|s| f.starts_with(s.as_str()))).collect()
}

fn status(repo: &Repo) -> Result<()> {
    let Some(pr) = repo.open_pr()? else {
        let last = repo.last_merged()?;
        println!("No PR open. Last merged: PR {last}.");
        println!("Next: `fvs pr open {} --ticket <file>`.", last + 1);
        return Ok(());
    };
    println!("PR {}: {}", pr.pr, pr.title);
    if let Some(ch) = &pr.changed {
        let m = modeled(repo, ch);
        if m.is_empty() {
            println!("Nothing the model covers changed ({} files changed, none under {:?}).", ch.len(), repo.project.source);
        } else {
            println!("Modeled files changed: {}", m.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
        }
    }
    for c in &pr.changes {
        println!("Declared change to {}: \"{}\"", c.promise, c.quote);
    }
    let fresh = match last_check(repo)? {
        Some(r) if r.pr == pr.pr && r.tree == repo.tree_hash()? => Some(r),
        Some(_) => {
            println!("Files changed since the last check.");
            println!("Next: `fvs check`.");
            return Ok(());
        }
        None => None,
    };
    let Some(r) = fresh else {
        let unchanged = pr.changed.as_ref().is_some_and(|c| modeled(repo, c).is_empty());
        let ns = &repo.project.namespace;
        if !repo.project.has_vocabulary(&repo.lean()) {
            println!("No event vocabulary yet. Next: write .fvs/lean/{ns}/Events.lean and {ns}/WF.lean (`fvs2 guide`, \"The event vocabulary\"), then Graph/Model.lean and promises, then `fvs2 check`.");
        } else if !repo.graph().join("Model.lean").exists() {
            println!("No model yet. Next: write Graph/Model.lean for the code (see the conventions), then promises for the ticket, then `fvs check`.");
        } else if unchanged {
            println!("Next: `fvs check` (it should reuse everything), then `fvs verdict`.");
        } else {
            println!("Next: update Graph/Model.lean so it matches the PR's code, add promises for what the ticket asks, then `fvs check`.");
        }
        return Ok(());
    };
    print_report(&r, &pr);
    Ok(())
}

fn print_report(r: &Report, pr: &OpenPr) {
    let proved = r.promises.iter().filter(|p| p.proof == Proof::Proved).count();
    let small = r.promises.iter().filter(|p| p.proof != Proof::Proved && matches!(p.bounded, Bounded::Ok { .. })).count();
    println!("Promises: {} ({} proved, {} checked on small cases only)", r.promises.len(), proved, small);
    for p in &r.promises {
        let proof = match &p.proof {
            Proof::Proved => "proved".to_string(),
            Proof::Missing => "no proof".to_string(),
            Proof::Broken => "proof has errors".to_string(),
            Proof::Blocked { by } => format!("proof waits on {by}"),
            Proof::Rejected { why } => format!("proof rejected: {why}"),
        };
        let b = match &p.bounded {
            Bounded::Ok { complete, cases } => {
                if *complete {
                    "no breaking run in small cases".to_string()
                } else if let Some(t) = cases.iter().find(|c| c.starts_with("search ran out of time")) {
                    format!("no breaking run found ({t})")
                } else {
                    "no breaking run found (search budget ran out)".to_string()
                }
            }
            Bounded::Counterexample { config, steps, .. } => format!("BREAKS on {config}: {steps}"),
            Bounded::NotRun { why } => format!("not checked: {why}"),
        };
        let tag = if p.new { "new" } else { "old" };
        println!("  {} [{tag}] {proof}; {b}", p.name);
        for e in &p.examples {
            println!("      examples: {e}");
        }
    }
    if !r.broken.is_empty() {
        println!("Broken declarations ({}): the rest compiled as they were.", r.broken.len());
        for b in &r.broken {
            println!("  {} ({}:{}): {}", b.name, b.file, b.line, b.msg.lines().next().unwrap_or(""));
        }
    }
    if !r.blocked.is_empty() {
        println!("Not built, waiting on a failed import: {}", r.blocked.keys().cloned().collect::<Vec<_>>().join(", "));
    }
    let v = check::verdict(r, pr);
    match &v {
        Verdict::NeedsWork { todo } => {
            println!("Not ready for a verdict:");
            for t in todo {
                println!("  - {t}");
            }
        }
        Verdict::Stop { reasons } => {
            println!("Verdict if run now: STOP");
            for t in reasons {
                println!("  - {t}");
            }
        }
        Verdict::Merge { notes } => {
            println!("Verdict if run now: MERGE");
            for t in notes {
                println!("  - {t}");
            }
        }
    }
    println!("Next: {}", next_step(r, &v));
}

fn next_step(r: &Report, v: &Verdict) -> String {
    if !r.model.is_empty() {
        return "fix Graph/Model.lean, then `fvs check`.".into();
    }
    if let Some(b) = r.broken.first() {
        let more = if r.broken.len() > 1 { format!(" (and {} more)", r.broken.len() - 1) } else { String::new() };
        return format!("repair {}{more}: `fvs show {}`, edit, then `fvs check`.", b.name, b.name);
    }
    match v {
        Verdict::NeedsWork { todo } => format!("{}, then `fvs check`.", todo[0]),
        _ => {
            let unproved: Vec<&str> = r.promises.iter().filter(|p| !p.new && p.proof != Proof::Proved).map(|p| p.name.as_str()).collect();
            if !unproved.is_empty() && !matches!(v, Verdict::Stop { .. }) {
                format!("try to repair the proofs of {} first; if you can't, the verdict accepts their small-case checks.", unproved.join(", "))
            } else {
                "`fvs verdict`.".into()
            }
        }
    }
}

fn show(repo: &Repo, name: &str) -> Result<()> {
    let mut files = vec![];
    repo::walk(&repo.lean(), &mut files);
    let r = last_check(repo)?;
    for f in files {
        let rel = f.strip_prefix(repo.lean())?.display().to_string();
        if rel.starts_with(".lake") || rel.starts_with("FvsCheck") {
            continue;
        }
        let src = std::fs::read_to_string(&f)?;
        let ds = lean::decls(&src);
        let Some(i) = ds.iter().position(|d| d.2 == name || d.2.ends_with(&format!(".{name}"))) else { continue };
        let start = ds[i].0 as usize;
        let end = ds.get(i + 1).map(|d| d.0 as usize - 1).unwrap_or(src.lines().count());
        println!("{rel}:{start}");
        for l in src.lines().skip(start - 1).take(end + 1 - start) {
            println!("  {l}");
        }
        if let Some(b) = r.as_ref().and_then(|r| r.broken.iter().find(|b| b.name == ds[i].2)) {
            println!("Last error ({}:{}):", b.file, b.line);
            for l in b.msg.lines() {
                println!("  {l}");
            }
        }
        let module = lean::module_of(&rel);
        let mut users = vec![];
        let mut all = vec![];
        repo::walk(&repo.graph(), &mut all);
        for g in all {
            if std::fs::read_to_string(&g)?.lines().any(|l| l.trim() == format!("import {module}")) {
                users.push(lean::module_of(&g.strip_prefix(repo.lean())?.display().to_string()));
            }
        }
        if !users.is_empty() {
            println!("Imported by: {}", users.join(", "));
        }
        return Ok(());
    }
    bail!("no declaration named {name}")
}

fn change(repo: &Repo, promise: &str, quote: &str) -> Result<()> {
    let mut pr = need_pr(repo)?;
    if !repo.locks()?.contains_key(promise) {
        bail!("{promise} is not a locked promise; new promises need no declaration");
    }
    if !check::quote_ok(&pr.ticket, quote) {
        bail!("the quote must be a sentence copied from the ticket");
    }
    pr.changes.retain(|c| c.promise != promise);
    pr.changes.push(Change { promise: promise.into(), quote: quote.into(), judge: None });
    repo.save_pr(&pr)?;
    println!("Recorded: PR {} changes {promise}, because the ticket says \"{quote}\".", pr.pr);
    println!("Edit or delete Graph/Promises/{promise}.lean, then `fvs check`.");
    Ok(())
}

fn verdict(repo: &Repo, give_up: bool) -> Result<()> {
    let pr = need_pr(repo)?;
    let r = match last_check(repo)? {
        Some(r) if r.pr == pr.pr && r.tree == repo.tree_hash()? => r,
        _ => run_check(repo, &pr)?,
    };
    let v = check::verdict(&r, &pr);
    let word = match (&v, give_up) {
        (Verdict::NeedsWork { todo }, false) => {
            println!("Not ready for a verdict:");
            for t in todo {
                println!("  - {t}");
            }
            bail!("fix these and run `fvs check`, or `fvs verdict --give-up` to record unsure");
        }
        (Verdict::NeedsWork { .. }, true) => "unsure",
        (Verdict::Stop { .. }, _) => "stop",
        (Verdict::Merge { .. }, _) => "merge",
    };
    // Lock new and changed promises on merge.
    if word == "merge" {
        let mut locks = repo.locks()?;
        for c in pr.changes.iter().filter(|c| check::quote_ok(&pr.ticket, &c.quote)) {
            locks.remove(&c.promise);
        }
        for p in &r.promises {
            if p.new {
                let hash = repo.promise_hash(&p.name).context("promise file vanished")?;
                locks.insert(p.name.clone(), Lock { hash, since: pr.pr });
            }
        }
        repo.save_locks(&locks)?;
    }
    let record = serde_json::json!({
        "pr": pr.pr, "title": pr.title, "verdict": word, "base": pr.base,
        "changes": pr.changes, "outcome": v, "report": r,
    });
    let rec = format!("records/pr-{:03}.json", pr.pr);
    std::fs::write(repo.lean().join(&rec), serde_json::to_string_pretty(&record)? + "\n")?;
    repo.git(&["add", "-A"])?;
    repo.git(&["commit", "-q", "--allow-empty", "-m", &format!("PR {}: {word}\n\n{}", pr.pr, pr.title)])?;
    let tag = if word == "merge" { format!("pr-{}", pr.pr) } else { format!("{word}/pr-{}", pr.pr) };
    repo.git(&["tag", "-f", &tag])?;
    if word != "merge" {
        // Like a rejected PR: the main line goes back to the last merge.
        repo.git(&["reset", "-q", "--hard", &pr.base])?;
        repo.git(&["clean", "-q", "-fd", "Graph"])?;
    }
    repo.close_pr()?;
    match &v {
        Verdict::Stop { reasons } => {
            println!("PR {}: STOP (tagged {tag}; the model and promises are back at {})", pr.pr, pr.base);
            for t in reasons {
                println!("  - {t}");
            }
        }
        Verdict::Merge { notes } => {
            println!("PR {}: MERGE (tagged {tag})", pr.pr);
            for t in notes {
                println!("  - {t}");
            }
        }
        Verdict::NeedsWork { .. } => println!("PR {}: UNSURE (tagged {tag}; back at {})", pr.pr, pr.base),
    }
    Ok(())
}

fn record(repo: &Repo, tag: &str, pr: u32) -> Option<serde_json::Value> {
    let s = repo.git(&["show", &format!("{tag}:records/pr-{pr:03}.json")]).ok()?;
    serde_json::from_str(&s).ok()
}

fn log(repo: &Repo) -> Result<()> {
    let mut rows = vec![];
    for (prefix, word) in [("pr-", "merge"), ("stop/pr-", "stop"), ("unsure/pr-", "unsure")] {
        for n in repo.tags(prefix)? {
            if n == 0 {
                continue;
            }
            rows.push((n, word, format!("{prefix}{n}")));
        }
    }
    rows.sort();
    if rows.is_empty() {
        println!("No PRs yet.");
    }
    for (n, word, tag) in rows {
        let rec = record(repo, &tag, n);
        let title = rec.as_ref().and_then(|r| r["title"].as_str().map(String::from)).unwrap_or_default();
        let ps = rec.as_ref().and_then(|r| r["report"]["promises"].as_array().cloned()).unwrap_or_default();
        let proved = ps.iter().filter(|p| p["proof"]["status"] == "proved").count();
        let broke = ps.iter().filter(|p| p["bounded"]["status"] == "counterexample").count();
        let lemmas = rec.as_ref().and_then(|r| r["report"]["broken"].as_array().map(|a| a.len())).unwrap_or(0);
        println!("PR {n:>3}  {word:<6}  {title}  [{} promises, {proved} proved, {broke} broken; {lemmas} declarations failed at the last check]", ps.len());
    }
    Ok(())
}

fn promises(repo: &Repo) -> Result<()> {
    let locks = repo.locks()?;
    let last = repo.last_merged()?;
    let rec = record(repo, &format!("pr-{last}"), last);
    if locks.is_empty() {
        println!("No promises yet.");
    }
    for (name, l) in &locks {
        let st = rec
            .as_ref()
            .and_then(|r| r["report"]["promises"].as_array()?.iter().find(|p| p["name"] == name.as_str()).map(|p| p["proof"]["status"].as_str().unwrap_or("?").to_string()))
            .unwrap_or_else(|| "?".into());
        let doc = std::fs::read_to_string(repo.graph().join("Promises").join(format!("{name}.lean")))
            .ok()
            .and_then(|s| {
                let i = s.find("def spec")?;
                let before = &s[..i];
                let d = before.rfind("/--")?;
                Some(before[d + 3..].trim().trim_end_matches("-/").trim().replace('\n', " "))
            })
            .unwrap_or_default();
        println!("{name}  (since PR {}, at PR {last}: {st})  {doc}", l.since);
    }
    Ok(())
}
