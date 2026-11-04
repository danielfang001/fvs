//! `fvs` command line. M0 exposes the building blocks; `ingest`, `run-pr`,
//! `review`, `eval` and `report` arrive with their milestones.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use fvs_core::Paths;
use fvs_eval::{snapshot, Bench, Variant};
use fvs_lean::{hygiene, PoolConfig, ReplPool};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
#[command(name = "fvs")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create (or migrate) the database of an eval run: runs/<eval>/fvs.db.
    DbInit { #[arg(long)] eval: String },
    /// Build what the engine may see for one PR run.
    Snapshot {
        #[arg(long)] pr: u32,
        /// `correct`, a mutant id like `m04-1`, or `bug-first-commit`.
        #[arg(long, default_value = "correct")] variant: String,
        #[arg(long)] out: PathBuf,
    },
    /// Run one Lean command in a REPL started in a Lean package.
    Repl {
        #[arg(long)] package: PathBuf,
        #[arg(long)] header: String,
        cmd: String,
        #[arg(long, default_value_t = 120)] timeout: u64,
    },
    /// Soundness checks on a Lean file: banned text, then `#print axioms` on the given theorems.
    Hygiene {
        #[arg(long)] package: PathBuf,
        file: PathBuf,
        #[arg(long = "theorem")] theorems: Vec<String>,
        #[arg(long = "allow-import", default_values_t = ["Fvs".to_string(), "Toolq".to_string(), "Graph".to_string()])]
        imports: Vec<String>,
    },
    /// Which reference specs (held out) are still stubs.
    ReferenceStatus,
    /// Bounded-check every reference spec in force at a PR on the engine's model
    /// of the correct code, and record it. Must be clean before that PR is scored.
    AnswerKeyCheck {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        /// Model to check, `Graph.V<n>`. Defaults to the PR number.
        #[arg(long)] version: Option<u32>,
    },
    /// Build the example graph (hand-written PR 1 model) into runs/<eval>/fvs.db.
    ExampleGraph { #[arg(long, default_value = "example")] eval: String },
    /// Write one run's graph in the frontend's JSON format.
    Export {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long = "up-to")] up_to: Option<u32>,
        #[arg(long)] out: PathBuf,
    },
    /// The agent's check tool (engine/bin/fvs-check calls this).
    Check {
        kind: String,
        #[arg(long)] ws: PathBuf,
        #[arg(long)] pr: u32,
    },
    /// Run one PR through the engine.
    RunPr {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        #[arg(long, default_value = "correct")] variant: String,
        #[arg(long, default_value = "full")] condition: String,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
        #[arg(long, default_value_t = 10.0)] max_usd: f64,
        #[arg(long, default_value_t = 2)] rounds: u32,
        #[arg(long, default_value_t = 0)] repeat: u32,
        /// Gate layers to switch off (still computed and logged, never blocking), e.g. `--gate-off 1,2`.
        #[arg(long, value_delimiter = ',')] gate_off: Vec<u32>,
    },
    /// Review new specs and observation functions waiting for a person.
    Review {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] reviewer: String,
    },
    /// Serve one run's graph in the Spec Graph Explorer. Prints the URL to open.
    Serve {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long, default_value_t = 8787)] port: u16,
        /// The spec-graph-explorer folder (rebuilt when its sources changed),
        /// or a built dist/ folder. Defaults to $FVS_UI.
        #[arg(long)] ui: Option<PathBuf>,
        /// Serve only the API, under /api.
        #[arg(long)] api_only: bool,
    },
    /// One agent call in a workspace folder (through the cache).
    Agent {
        #[arg(long)] workspace: PathBuf,
        #[arg(long)] prompt: String,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
        #[arg(long, default_value_t = 1.0)] max_usd: f64,
        /// Exact shell command the agent may run (repeatable).
        #[arg(long = "allow-command")] allow: Vec<String>,
    },
}

fn pool(paths: &Paths, package: PathBuf, header: String) -> ReplPool {
    ReplPool::new(paths.clone(), PoolConfig { package, header, size: 1, mem_gb: 4.0 })
}

#[tokio::main]
async fn main() -> Result<()> {
    let paths = Paths::discover()?;
    match Cli::parse().cmd {
        Cmd::DbInit { eval } => {
            let p = paths.db(&eval);
            fvs_store::open(&p).await?;
            println!("{}", p.display());
        }
        Cmd::Snapshot { pr, variant, out } => {
            let bench = Bench::new(&paths.bench());
            let full = paths.runs().join("bench-repo");
            snapshot::ensure_full_repo(&bench, &full)?;
            snapshot::build(&bench, &full, pr, &Variant::parse(&variant), &out)?;
            println!("{}", out.display());
        }
        Cmd::Repl { package, header, cmd, timeout } => {
            let out = pool(&paths, package, header).run(&cmd, Duration::from_secs(timeout))?;
            for m in &out.messages {
                println!("{}: {}", m.severity, m.data);
            }
            println!("cpu {:.2}s, wall {:.2}s, ok {}", out.cpu_seconds, out.wall_seconds, out.ok());
        }
        Cmd::Hygiene { package, file, theorems, imports } => {
            let src = std::fs::read_to_string(&file)?;
            let allowed: Vec<&str> = imports.iter().map(|s| s.as_str()).collect();
            let mut problems = hygiene::check_text(&src, &allowed);
            if problems.is_empty() && !theorems.is_empty() {
                let p = pool(&paths, package, String::new());
                let names: Vec<&str> = theorems.iter().map(|s| s.as_str()).collect();
                problems = hygiene::check_axioms(&p, &src, &names, Duration::from_secs(600))?;
            }
            if problems.is_empty() {
                println!("ok");
            } else {
                for p in &problems {
                    println!("{p}");
                }
                bail!("{} problems", problems.len());
            }
        }
        Cmd::Agent { workspace, prompt, model, max_usd, allow } => {
            let runner = fvs_llm::Runner::new(paths.llm_cache());
            let req = fvs_llm::AgentReq {
                log_path: paths.runs().join("agent-logs").join(format!("{}.jsonl", std::process::id())),
                workspace: workspace.canonicalize()?,
                prompt,
                model,
                resume: None,
                add_dirs: vec![],
                allowed_commands: allow,
                env: vec![],
                max_usd,
                timeout: Duration::from_secs(600),
                repeat: 0,
            };
            let out = runner.run(&req)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::Check { kind, ws, pr } => {
            let report = fvs_pipeline::check::run(
                &fvs_pipeline::check::Pkg { paths: &paths, dir: &ws, pr, locked: &fvs_pipeline::check::read_locked(&ws)? },
                fvs_pipeline::check::Kind::parse(&kind)?,
            )?;
            for l in &report {
                println!("{l}");
            }
            let n = fvs_pipeline::check::failures(&report).len();
            println!("{}", if n == 0 { "ALL OK".to_string() } else { format!("{n} FAIL") });
        }
        Cmd::RunPr { eval, run, pr, variant, condition, model, max_usd, rounds, repeat, gate_off } => {
            let pool = fvs_store::open(&paths.db(&eval)).await?;
            let engine = fvs_pipeline::Engine {
                paths: &paths,
                pool: &pool,
                runner: fvs_llm::Runner::new(paths.llm_cache()),
                cfg: fvs_pipeline::RunCfg {
                    eval, run, condition, model, repeat, rounds,
                    max_usd_per_call: max_usd,
                    call_timeout: Duration::from_secs(3600),
                    gate_layers: std::array::from_fn(|i| !gate_off.contains(&(i as u32 + 1))),
                },
            };
            let s = engine.run_pr(&Bench::new(&paths.bench()), pr, &Variant::parse(&variant)).await?;
            println!("PR {pr}: drafts {:?}", s.drafts);
            println!("  proved {:?}\n  bounded only {:?}\n  counterexamples {:?}", s.proved, s.bounded, s.counterexamples);
            if !s.reproved.is_empty() || !s.locked_broken.is_empty() {
                println!("  locked specs re-proved {:?}, broken {:?}", s.reproved, s.locked_broken);
            }
            println!("  gate {}", if s.gate.is_empty() { "not reached" } else { &s.gate });
            if !s.risk.is_empty() {
                println!("  review level {}", s.risk);
            }
            for f in &s.intent {
                println!("  intent: {f}");
            }
            for m in &s.survivors {
                println!("  mutant no spec rejects: {m}");
            }
            println!("  model: every run well-formed {}, behaves like the previous model {}", if s.wf_proved { "proved" } else { "not proved" }, s.preserves.as_deref().unwrap_or("not proved"));
            println!("  {} model calls, ${:.2}", s.calls, s.usd);
            let other = (s.wall_seconds - s.agent_seconds - s.check_seconds).max(0.0);
            println!(
                "  took {}: agent {}, Lean checks {}, other {}",
                duration(s.wall_seconds), duration(s.agent_seconds), duration(s.check_seconds), duration(other)
            );
            for n in &s.notes {
                println!("  note: {n}");
            }
        }
        Cmd::Review { eval, run, reviewer } => review(&paths, &eval, &run, &reviewer).await?,
        Cmd::ExampleGraph { eval } => {
            let db = paths.db(&eval);
            if db.exists() {
                bail!("{} exists; pick another --eval or delete it", db.display());
            }
            let pool = fvs_store::open(&db).await?;
            let list: Vec<fvs_store::graph::Assumption> =
                serde_yaml::from_str(&std::fs::read_to_string(paths.bench().join("interface/assumptions.yaml"))?)?;
            fvs_store::example::build(&pool, &list).await?;
            println!("{} (run {})", db.display(), fvs_store::example::RUN);
        }
        Cmd::Export { eval, run, up_to, out } => {
            let pool = fvs_store::open(&paths.db(&eval)).await?;
            let g = fvs_store::export::graph(&pool, &run, up_to).await?;
            std::fs::write(&out, serde_json::to_string_pretty(&g)?)?;
            println!("{}", out.display());
        }
        Cmd::Serve { eval, run, port, ui, api_only } => {
            let db = paths.db(&eval);
            if !db.exists() {
                bail!("no database for eval '{eval}' at {}", db.display());
            }
            let pool = fvs_store::open(&db).await?;
            if !fvs_store::graph::run_exists(&pool, &run).await? {
                bail!("eval '{eval}' has no run '{run}'");
            }
            let ui = if api_only { None } else { Some(explorer_dist(&paths, ui)?) };
            let app = fvs_api::app(fvs_api::AppState { pool, run_id: std::sync::Arc::new(run) }, ui.as_deref());
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
                .await
                .with_context(|| format!("port {port} is taken; pass --port"))?;
            match ui {
                Some(_) => println!("http://127.0.0.1:{port}/"),
                None => println!("http://127.0.0.1:{port}/api/graph"),
            }
            fvs_api::serve(listener, app).await?;
        }
        Cmd::AnswerKeyCheck { eval, run, pr, version } => {
            use fvs_eval::answer_key::{self, Verdict};
            let pool = fvs_store::open(&paths.db(&eval)).await?;
            if !fvs_store::graph::run_exists(&pool, &run).await? {
                bail!("eval '{eval}' has no run '{run}'");
            }
            let bench = Bench::new(&paths.bench());
            let dir = paths.run_dir(&eval, &run);
            let outcomes = answer_key::run(&paths, &bench, &dir.join("eval-pkg"), &dir.join("graph"), pr, version.unwrap_or(pr))?;
            let key = answer_key::key_version(&bench)?;
            let rows: Vec<_> = outcomes
                .iter()
                .map(|o| fvs_store::eval::KeyRow {
                    guarantee: &o.guarantee,
                    config: &o.config,
                    result: o.kind(),
                    complete: match &o.result {
                        Verdict::Holds { complete } => Some(*complete),
                        Verdict::Violated { done, .. } => Some(*done),
                        Verdict::Missing => None,
                    },
                    trace: match &o.result {
                        Verdict::Violated { trace, .. } => Some(trace.as_str()),
                        _ => None,
                    },
                })
                .collect();
            fvs_store::eval::add_answer_key_check(&pool, &run, pr, &key, &rows).await?;
            for o in &outcomes {
                let extra = match &o.result {
                    Verdict::Holds { complete: false } => " (budget ran out before the search finished)".to_string(),
                    Verdict::Violated { done, trace } => format!("\n    {} run: {trace}", if *done { "complete" } else { "partial" }),
                    _ => String::new(),
                };
                println!("{:8} {:9} {}{extra}", o.guarantee, o.kind(), o.config);
            }
            match fvs_store::eval::answer_key_blocker(&pool, &run, pr, &key).await? {
                None => println!("clean: PR {pr} of {run} can be scored"),
                Some(why) => bail!("{why}"),
            }
        }
        Cmd::ReferenceStatus => {
            let pkg = paths.bench().join("ground_truth/reference");
            let missing = fvs_eval::reference::missing(&pool(&paths, pkg, "import Reference".into()))?;
            if missing.is_empty() {
                println!("all reference specs written");
            } else {
                println!("stubs: {}", missing.join(", "));
            }
        }
    }
    Ok(())
}

/// `754.2` -> `12m 34s`.
fn duration(secs: f64) -> String {
    let s = secs.round() as u64;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, x) => format!("{x}s"),
        (0, m, x) => format!("{m}m {x:02}s"),
        (h, m, x) => format!("{h}h {m:02}m {x:02}s"),
    }
}

/// The explorer's built files. Given the explorer's source folder, rebuild
/// `dist/` first when anything it is built from is newer (build output goes to stderr).
fn explorer_dist(paths: &Paths, ui: Option<PathBuf>) -> Result<PathBuf> {
    let dir = ui
        .or_else(|| std::env::var_os("FVS_UI").map(PathBuf::from))
        .context("pass --ui <spec-graph-explorer folder>, or set FVS_UI to it")?;
    if !dir.join("package.json").exists() {
        if dir.join("index.html").exists() {
            return Ok(dir);
        }
        bail!("{} is neither the spec-graph-explorer folder nor a built dist/", dir.display());
    }
    let dist = dir.join("dist");
    let built = std::fs::metadata(dist.join("index.html")).and_then(|m| m.modified()).ok();
    let sources = ["src", "index.html", "package.json", "vite.config.ts"].map(|p| dir.join(p));
    if built.is_none_or(|b| sources.iter().any(|p| newer_than(p, b))) {
        eprintln!("building the explorer in {}", dir.display());
        // npm writes its progress to stdout; send it to stderr so stdout holds only the URL.
        let ok = std::process::Command::new("python3")
            .arg(paths.memcap())
            .args(["--gb", "2", "--", "npm", "run", "build"])
            .current_dir(&dir)
            .stdout(std::io::stderr())
            .status()?
            .success();
        if !ok {
            bail!("npm run build failed in {}", dir.display());
        }
    }
    Ok(dist)
}

/// Whether any file at or under `p` was modified after `t`.
fn newer_than(p: &std::path::Path, t: std::time::SystemTime) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    if m.is_dir() {
        std::fs::read_dir(p).into_iter().flatten().flatten().any(|e| newer_than(&e.path(), t))
    } else {
        m.modified().is_ok_and(|x| x > t)
    }
}

/// Show each node waiting for review (new specs, observation functions) and
/// record approve / reject with the minutes spent.
async fn review(paths: &Paths, eval: &str, run: &str, reviewer: &str) -> Result<()> {
    use std::io::{BufRead, Write};
    let pool = fvs_store::open(&paths.db(eval)).await?;
    let g = fvs_store::export::graph(&pool, run, None).await?.graph;
    let waiting: Vec<_> = g.nodes.iter().filter(|n| n.status == "pending_audit").collect();
    let removals = fvs_store::graph::pending_removals(&pool, run).await?;
    let changes = fvs_store::graph::declared_changes(&pool, run).await?;
    if waiting.is_empty() && removals.is_empty() {
        println!("Nothing waits for review.");
        return Ok(());
    }
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut shown_pr = None;
    for (i, n) in waiting.iter().enumerate() {
        // Once per PR: the review level the gate routed it to, and why.
        if shown_pr != n.added_in_pr {
            shown_pr = n.added_in_pr;
            if let Some((risk, reason)) = fvs_store::graph::pr_gate(&pool, run, n.added_in_pr.unwrap_or(0)).await? {
                println!("\n=== PR {}: {} review ===", n.added_in_pr.unwrap_or(0), risk.as_deref().unwrap_or("standard"));
                for part in reason.split(" Layer ").filter(|p| !p.is_empty()) {
                    println!("  Layer {}", part.trim_start_matches("Layer "));
                }
            }
        }
        println!("\n[{}/{}] {} ({:?}{}), PR {}", i + 1, waiting.len(), n.id, n.kind,
            n.level.as_deref().map(|l| format!(", {l}")).unwrap_or_default(), n.added_in_pr.unwrap_or(0));
        println!("{}\n", n.doc);
        println!("{}\n", n.lean);
        for c in &n.checks {
            println!("  [{}] {}", c.kind, c.text);
        }
        // A declared replacement: show what it replaces, and what the gate found.
        if let Some(c) = changes.iter().find(|c| c.new_key.as_deref() == Some(n.id.as_str()) && c.old_key.is_some()) {
            println!("\n  DECLARED CHANGE: replaces locked spec {} ({}{}).", c.old_label.as_deref().unwrap_or("?"),
                if c.change == "strengthen" { "a strengthening, proved in Lean" } else { "a WEAKENING: it promises less" },
                c.requirement.as_deref().map(|r| format!(", justified by {r}")).unwrap_or_default());
            println!("  Approving it retires the old spec. The old statement:\n\n{}\n", c.old_statement.as_deref().unwrap_or(""));
        }
        let t0 = std::time::Instant::now();
        let weakening = changes.iter().find(|c| c.new_key.as_deref() == Some(n.id.as_str()) && c.old_key.is_some() && c.change != "strengthen");
        print!("approve / reject / skip? [a/r/s] ");
        std::io::stdout().flush()?;
        let answer = lines.next().transpose()?.unwrap_or_default();
        let mut decision = match answer.trim() {
            "a" => "approve",
            "r" => "reject",
            _ => continue,
        };
        // Signing off on a weakening means naming the requirement that justifies it.
        if let (Some(c), "approve") = (weakening, decision) {
            let req = c.requirement.clone().unwrap_or_default();
            print!("  sign off on the weakening: type the requirement that justifies it ({req}) ");
            std::io::stdout().flush()?;
            let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
            let typed = lines.next().transpose()?.unwrap_or_default();
            if norm(&typed) != norm(&req) {
                println!("  you typed {:?}, not {req}: not signed off, so it stays waiting for review", typed.trim());
                decision = "skip";
            }
        }
        if decision == "skip" {
            continue;
        }
        let minutes = t0.elapsed().as_secs_f64() / 60.0;
        let note = if decision == "reject" {
            print!("why? ");
            std::io::stdout().flush()?;
            Some(lines.next().transpose()?.unwrap_or_default())
        } else {
            None
        };
        let r = fvs_store::graph::ReviewIn { decision: decision.into(), reviewer: reviewer.into(), minutes: Some(minutes), note };
        match fvs_store::graph::review_node(&pool, run, &n.id, &r).await {
            Ok(()) => {
                println!("  {} ({minutes:.1} min)", if decision == "approve" { "approved" } else { "rejected" });
                let _ = fvs_store::events::add(&pool, run, n.added_in_pr, "graph_changed", serde_json::json!({ "reason": "reviewed" })).await;
            }
            Err(e) => println!("  not recorded: {e}"),
        }
    }
    for (i, c) in removals.iter().enumerate() {
        println!("\n[removal {}/{}] remove locked spec {}{}", i + 1, removals.len(), c.old_label.as_deref().unwrap_or("?"),
            c.requirement.as_deref().map(|r| format!(", justified by {r}")).unwrap_or_default());
        println!("{}\n", c.old_statement.as_deref().unwrap_or(""));
        let t0 = std::time::Instant::now();
        print!("approve (the spec is retired) / reject (it stays) / skip? [a/r/s] ");
        std::io::stdout().flush()?;
        let answer = lines.next().transpose()?.unwrap_or_default();
        let decision = match answer.trim() {
            "a" => "approve",
            "r" => "reject",
            _ => continue,
        };
        let r = fvs_store::graph::ReviewIn { decision: decision.into(), reviewer: reviewer.into(), minutes: Some(t0.elapsed().as_secs_f64() / 60.0), note: None };
        fvs_store::graph::review_removal(&pool, c, &r).await?;
        println!("  {}", if decision == "approve" { "removed" } else { "kept" });
        let _ = fvs_store::events::add(&pool, run, None, "graph_changed", serde_json::json!({ "reason": "reviewed" })).await;
    }
    Ok(())
}
