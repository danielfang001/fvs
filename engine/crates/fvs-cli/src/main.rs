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
    /// The bench: a name under `benches/`, a path, or `toolq` (the default).
    #[arg(long, global = true)]
    bench: Option<String>,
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
        /// Reuse the agent calls of this run of the same eval where the inputs
        /// are the same (the graph without the gate replays the full engine's).
        #[arg(long)] replay_from: Option<String>,
    },
    /// Review new specs and observation functions waiting for a person.
    Review {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] reviewer: String,
        /// Approve everything waiting, signing off each weakening with the
        /// requirement the PR declared (for a person who said "approve all").
        #[arg(long)] approve_all: bool,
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
    /// Save a run's database as it stands after its latest admitted PR (taken
    /// after review, before the next PR starts): `runs/<eval>/checkpoints/<run>/after-prNN.db`.
    Checkpoint {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
    },
    /// Copy a run as it stood after PR k into its own eval folder, for a
    /// mutant run or a gate ablation that must not touch the original.
    Fork {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] after: u32,
        /// The new eval id, e.g. `m2-forks/m05-1`.
        #[arg(long)] to: String,
    },
    /// Review what waits for review in PR `pr` with the simulated reviewer
    /// (an agent that sees the ledger), and record its decisions.
    SimReview {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
    },
    /// Run one variant of PR `pr` (a mutant id, `bug-first-commit`, or
    /// `correct`) in a fork of `run` after PR `pr - 1`, let the simulated
    /// reviewer review what is admitted, and score it in `mutant_results`.
    EvalMutant {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        #[arg(long)] variant: String,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
        /// The condition, when `run` is not in the eval yet (baselines):
        /// `specs_from_scratch` starts every PR from an empty graph, and it and
        /// `graph_no_gate` run with every gate layer off.
        #[arg(long)] condition: Option<String>,
        /// Reuse the agent calls, and the proofs seed, of this run of the
        /// same eval (the graph without the gate replays the full engine's).
        #[arg(long)] replay_from: Option<String>,
        /// With `--condition specs_from_scratch`, when starting the run: switch
        /// the gate on (specs from scratch with the gate).
        #[arg(long)] gate: bool,
    },
    /// The property-test baseline on PR `pr`: an agent writes Hypothesis
    /// tests from the ticket and the code, adding to the suite of PR `pr - 1`.
    RunTests {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
        #[arg(long, default_value_t = 10.0)] max_usd: f64,
        #[arg(long, default_value_t = 0)] repeat: u32,
    },
    /// Score the property-test baseline's suite after PR `pr`: run it on the
    /// correct code and on every variant of the PR, `--times` times each.
    EvalTests {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        #[arg(long, default_value_t = 3)] times: u32,
    },
    /// Gate ablation on PR `pr`: replay the run's PR in a fork, rewrite the
    /// accepted proposal with `operator` (from spec_mutations.md) before
    /// admission, and record what the gate does with it.
    Ablate {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        #[arg(long)] operator: String,
        /// Gate layers to switch off, e.g. `--gate-off 3`.
        #[arg(long, value_delimiter = ',')] gate_off: Vec<u32>,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
    },
    /// Write the eval report: one table per metric across the eval's runs,
    /// to `runs/<eval>/report.md` and `report.html` (with the per-PR chart).
    Report {
        #[arg(long)] eval: String,
        /// Only these runs (comma-separated); all by default.
        #[arg(long, value_delimiter = ',')] runs: Vec<String>,
    },
    /// A naive baseline on one variant of PR `pr`: one agent reads the
    /// tickets, the code and the diff (and in `lean` mode has the Lean
    /// library) and decides stop or merge. Scored in `naive_results`.
    /// Draft a project's interface (events, WF, assumptions) from its code
    /// with an agent, check it, and install it. Nobody reviews it: it is
    /// trusted when the checks pass.
    Init {
        /// The code. Without it, the bench's code at `--pr`.
        #[arg(long)] code: Option<PathBuf>,
        /// Where to install the interface. Default: the bench's `interface/`.
        #[arg(long)] out: Option<PathBuf>,
        #[arg(long, default_value_t = 1)] pr: u32,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
        #[arg(long, default_value_t = 15.0)] max_usd: f64,
        /// Feedback rounds after the first call.
        #[arg(long, default_value_t = 3)] rounds: u32,
    },
    Naive {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long)] pr: u32,
        /// `correct`, `bug-first-commit`, or a mutant id like `m04-1`.
        #[arg(long)] variant: String,
        /// `review` or `lean`.
        #[arg(long)] mode: String,
        #[arg(long, default_value = fvs_llm::DEFAULT_MODEL)] model: String,
        /// Defaults to 5 for review, 15 for lean.
        #[arg(long)] max_usd: Option<f64>,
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
    let cli = Cli::parse();
    if let Some(b) = &cli.bench {
        // Read by `Paths::bench`; set before any thread or child process starts.
        std::env::set_var("FVS_BENCH", b);
    }
    let paths = Paths::discover()?;
    match cli.cmd {
        Cmd::DbInit { eval } => {
            let p = paths.db(&eval);
            fvs_store::open(&p).await?;
            println!("{}", p.display());
        }
        Cmd::Snapshot { pr, variant, out } => {
            let bench = Bench::new(&paths.bench());
            let full = bench.repo_cache(&paths.runs());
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
                key_alias: None,
                workspace: workspace.canonicalize()?,
                prompt,
                model,
                resume: None,
                add_dirs: vec![],
                allowed_commands: allow,
                denied_commands: vec![],
                sandbox: None,
                env: vec![],
                max_usd,
                timeout: Duration::from_secs(600),
                repeat: 0,
            };
            let out = runner.run(&req)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Cmd::Check { kind, ws, .. } if kind == "interface" => {
            let report = fvs_pipeline::interface::check(&paths, &ws)?;
            for l in &report {
                println!("{l}");
            }
            let n = fvs_pipeline::check::failures(&report).len();
            println!("{}", if n == 0 { "ALL OK".to_string() } else { format!("{n} FAIL") });
        }
        Cmd::Check { kind, ws, pr } => {
            let report = fvs_pipeline::check::run(
                &fvs_pipeline::check::Pkg { paths: &paths, dir: &ws, pr, locked: &fvs_pipeline::check::read_locked(&ws)?, project: &fvs_pipeline::check::read_project(&ws)? },
                fvs_pipeline::check::Kind::parse(&kind)?,
            )?;
            for l in &report {
                println!("{l}");
            }
            let n = fvs_pipeline::check::failures(&report).len();
            println!("{}", if n == 0 { "ALL OK".to_string() } else { format!("{n} FAIL") });
        }
        Cmd::RunPr { eval, run, pr, variant, condition, model, max_usd, rounds, repeat, gate_off, replay_from } => {
            let key_alias = replay_from.map(|r| (paths.run_dir(&eval, &run).display().to_string(), paths.run_dir(&eval, &r).display().to_string()));
            // Only the full engine gates; the baselines compute every layer and never block.
            let gate_on = condition == "full";
            let cfg = fvs_pipeline::RunCfg {
                eval, run, condition, model, repeat, rounds,
                max_usd_per_call: max_usd,
                call_timeout: Duration::from_secs(3600),
                gate_layers: std::array::from_fn(|i| gate_on && !gate_off.contains(&(i as u32 + 1))),
                key_alias,
                seed: None,
            };
            let s = run_pr(&paths, cfg, pr, &variant).await?;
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
        Cmd::Review { eval, run, reviewer, approve_all } => review(&paths, &eval, &run, &reviewer, approve_all).await?,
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
            let mut g = fvs_store::export::graph(&pool, &run, up_to).await?;
            let examples = old_examples(&paths, &pool, &eval, &run).await;
            fvs_store::export::add_examples(&mut g.graph.nodes, &examples);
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
            let examples = std::sync::Arc::new(old_examples(&paths, &pool, &eval, &run).await);
            let app = fvs_api::app(fvs_api::AppState { pool, run_id: std::sync::Arc::new(run), examples }, ui.as_deref());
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
        Cmd::SimReview { eval, run, pr, model } => {
            let (a, r, _) = sim_review(&paths, &eval, &run, pr, &model).await?;
            println!("simulated reviewer: {a} approved, {r} rejected");
        }
        Cmd::RunTests { eval, run, pr, model, max_usd, repeat } => {
            let pool = fvs_store::open(&paths.db(&eval)).await?;
            let cfg = fvs_pipeline::RunCfg {
                eval, run, condition: "property_tests".into(), model, repeat, rounds: 0,
                max_usd_per_call: max_usd, call_timeout: Duration::from_secs(3600), gate_layers: [false; 6], key_alias: None, seed: None,
            };
            let engine = fvs_pipeline::Engine { paths: &paths, pool: &pool, runner: fvs_llm::Runner::new(paths.llm_cache()), cfg, inject: None };
            let s = engine.run_tests_baseline(&Bench::new(&paths.bench()), pr).await?;
            println!("PR {pr}: ${:.2}, {}", s.usd, duration(s.wall_seconds));
            for n in &s.notes {
                println!("  {n}");
            }
        }
        Cmd::Report { eval, runs } => {
            let pool = fvs_store::open(&paths.db(&eval)).await?;
            let r = fvs_store::report::build(&pool, &eval, &runs).await?;
            let dir = paths.eval_dir(&eval);
            std::fs::write(dir.join("report.md"), &r.markdown)?;
            std::fs::write(dir.join("report.html"), fvs_store::report::html(&r, &eval))?;
            println!("{}\n{}", dir.join("report.md").display(), dir.join("report.html").display());
        }
        Cmd::EvalTests { eval, run, pr, times } => eval_tests(&paths, &eval, &run, pr, times).await?,
        Cmd::Ablate { eval, run, pr, operator, gate_off, model } => ablate(&paths, &eval, &run, pr, &operator, &gate_off, &model).await?,
        Cmd::Checkpoint { eval, run } => {
            let db = fvs_store::open(&paths.db(&eval)).await?;
            let k = fvs_store::fork::settled_pr(&db, &run).await?;
            let out = paths.eval_dir(&eval).join(format!("checkpoints/{run}/after-pr{k:02}.db"));
            fvs_store::fork::copy_db(&db, &out).await?;
            println!("{}", out.display());
        }
        Cmd::Fork { eval, run, after, to } => {
            fork(&paths, &eval, &run, after, &to).await?;
            println!("{}", paths.eval_dir(&to).display());
        }
        Cmd::EvalMutant { eval, run, pr, variant, model, condition, replay_from, gate } => {
            eval_mutant(&paths, &eval, &run, pr, &variant, &model, condition, replay_from.as_deref(), gate).await?
        }
        Cmd::Init { code, out, pr, model, max_usd, rounds } => init(&paths, code, out, pr, model, max_usd, rounds)?,
        Cmd::Naive { eval, run, pr, variant, mode, model, max_usd } => naive(&paths, &eval, &run, pr, &variant, &mode, &model, max_usd).await?,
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

/// The examples of a run's admitted PRs that the pipeline didn't keep (runs
/// made before it did), read from a copy of the run's graph repo. Takes a
/// few seconds per run; on failure the export just has no example lists.
async fn old_examples(paths: &Paths, pool: &fvs_store::Pool, eval: &str, run: &str) -> Vec<fvs_store::results::ExampleDump> {
    let prs = match fvs_store::export::prs_without_examples(pool, run).await {
        Ok(p) => p,
        Err(e) => {
            eprintln!("warning: no example lists: {e:#}");
            return vec![];
        }
    };
    let graph = paths.run_dir(eval, run).join("graph");
    if prs.is_empty() || !graph.is_dir() {
        return vec![];
    }
    let p = paths.clone();
    let res = tokio::task::spawn_blocking(move || fvs_pipeline::examples::dump_copy(&p, &graph, &prs)).await;
    match res {
        Ok(Ok(d)) => d,
        Ok(Err(e)) => {
            eprintln!("warning: no example lists: {e:#}");
            vec![]
        }
        Err(e) => {
            eprintln!("warning: no example lists: {e}");
            vec![]
        }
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
async fn run_pr(paths: &Paths, cfg: fvs_pipeline::RunCfg, pr: u32, variant: &str) -> Result<fvs_pipeline::PrSummary> {
    run_pr_with(paths, cfg, pr, variant, None).await
}

async fn run_pr_with(
    paths: &Paths,
    cfg: fvs_pipeline::RunCfg,
    pr: u32,
    variant: &str,
    inject: Option<&(dyn Fn(&std::path::Path) -> Result<()> + Sync)>,
) -> Result<fvs_pipeline::PrSummary> {
    let pool = fvs_store::open(&paths.db(&cfg.eval)).await?;
    let engine = fvs_pipeline::Engine { paths, pool: &pool, runner: fvs_llm::Runner::new(paths.llm_cache()), cfg, inject };
    engine.run_pr(&Bench::new(&paths.bench()), pr, &Variant::parse(variant)).await
}

/// A fork's run folder stands for the original's in cache keys, so the fork
/// replays the original's agent calls where its inputs are the same.
fn fork_alias(paths: &Paths, eval: &str, fork: &str, run: &str) -> (String, String) {
    (paths.run_dir(fork, run).display().to_string(), paths.run_dir(eval, run).display().to_string())
}

/// Copy `run` as it stood after PR `after` (its checkpoint) into eval `to`.
/// With `after` = 0 the fork starts empty.
async fn fork(paths: &Paths, eval: &str, run: &str, after: u32, to: &str) -> Result<()> {
    let dst_dir = paths.eval_dir(to);
    anyhow::ensure!(!dst_dir.exists(), "{} already exists", dst_dir.display());
    std::fs::create_dir_all(&dst_dir)?;
    if after == 0 {
        fvs_store::open(&paths.db(to)).await?;
        return Ok(());
    }
    let src = paths.eval_dir(eval).join(format!("checkpoints/{run}/after-pr{after:02}.db"));
    anyhow::ensure!(src.is_file(), "no checkpoint {}", src.display());
    std::fs::copy(&src, paths.db(to))?;
    let db = fvs_store::open(&paths.db(to)).await?;
    fvs_store::fork::trim_after(&db, run, after as i64).await?;
    // The graph repo at tag pr-<after>, with no later tags.
    let (g_src, g_dst) = (paths.run_dir(eval, run).join("graph"), paths.run_dir(to, run).join("graph"));
    let sh = |dir: &std::path::Path, args: &[&str]| -> Result<String> {
        let o = std::process::Command::new("git").current_dir(dir).args(args).output()?;
        anyhow::ensure!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    };
    std::fs::create_dir_all(g_dst.parent().unwrap())?;
    sh(&paths.root, &["clone", "-q", "--no-local", &g_src.to_string_lossy(), &g_dst.to_string_lossy()])?;
    sh(&g_dst, &["reset", "-q", "--hard", &format!("pr-{after:02}")])?;
    for t in sh(&g_dst, &["tag"])?.lines() {
        if t.strip_prefix("pr-").and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n > after) {
            sh(&g_dst, &["tag", "-d", t])?;
        }
    }
    sh(&g_dst, &["remote", "remove", "origin"])?;
    Ok(())
}

async fn ablate(paths: &Paths, eval: &str, run: &str, pr: u32, op: &str, gate_off: &[u32], model: &str) -> Result<()> {
    use fvs_eval::ablation;
    anyhow::ensure!(ablation::OPERATORS.contains(&op), "operator must be one of {:?}", ablation::OPERATORS);
    let bench = Bench::new(&paths.bench());
    let main = fvs_store::open(&paths.db(eval)).await?;
    let off = gate_off.iter().map(|l| format!("-off{l}")).collect::<String>();
    let to = format!("{eval}-forks/{run}/pr{pr:02}-ablate-{op}{off}");
    let _ = std::fs::remove_dir_all(paths.eval_dir(&to));
    let _ = std::fs::remove_dir_all(paths.work_dir(&to, run)?);
    fork(paths, eval, run, pr - 1, &to).await?;
    // One rewrite per PR and operator: every layer-off run judges the same
    // change (the agent cache replays it into the same folder).
    let dir = paths.work_root()?.join("eval-side").join(format!("{eval}-forks/{run}/pr{pr:02}-ablate-{op}")).join("rewrite");
    let logs = paths.run_dir(&to, run).join(format!("logs/pr{pr:02}"));
    let rewrite_usd = std::sync::Mutex::new(0.0f64);
    let changed = std::sync::Mutex::new(Vec::<String>::new());
    let own_fails = std::sync::Mutex::new(Vec::<String>::new());
    let rewrite = |ws: &std::path::Path| -> Result<()> {
        let files = ablation::prepare(&bench, ws, &dir, pr)?;
        let orig = ablation::originals(ws, &files)?;
        let runner = fvs_llm::Runner::new(paths.llm_cache());
        let mut req = fvs_llm::AgentReq {
            workspace: dir.clone(), prompt: ablation::prompt(pr, op), model: model.into(), resume: None, add_dirs: vec![],
            allowed_commands: vec![], env: vec![], max_usd: 3.0, timeout: Duration::from_secs(1800), repeat: 0,
            denied_commands: vec![],
            sandbox: None,
            log_path: logs.join("rewrite-0.jsonl"), key_alias: None,
        };
        // Up to 2 rounds fixing what the proposal's own checks reject.
        for round in 0..=2 {
            let out = runner.run(&req)?;
            anyhow::ensure!(out.ok, "the rewriter failed: {}", out.result_text);
            if !out.cache_hit {
                *rewrite_usd.lock().unwrap() += out.cost.usd;
            }
            *changed.lock().unwrap() = ablation::apply(&dir, ws, &orig)?;
            let fails = own_checks(paths, ws, pr)?;
            *own_fails.lock().unwrap() = fails.clone();
            if fails.is_empty() || round == 2 {
                break;
            }
            std::fs::write(dir.join("checks.txt"), fails.join("\n") + "\n")?;
            req.resume = Some(out.session_id);
            req.prompt = ablation::fix_prompt(op);
            req.log_path = logs.join(format!("rewrite-{}.jsonl", round + 1));
        }
        Ok(())
    };
    let cond = fvs_store::eval::run_condition(&main, run).await?;
    let cfg = fvs_pipeline::RunCfg {
        eval: to.clone(), run: run.into(), condition: cond, model: model.into(), repeat: 0, rounds: 2,
        max_usd_per_call: 10.0, call_timeout: Duration::from_secs(3600),
        gate_layers: std::array::from_fn(|i| !gate_off.contains(&(i as u32 + 1))),
        key_alias: Some(fork_alias(paths, eval, &to, run)),
        seed: None,
    };
    let summary = run_pr_with(paths, cfg, pr, "correct", Some(&rewrite)).await;
    let fork_db = fvs_store::open(&paths.db(&to)).await?;
    let pr_run = fvs_store::eval::latest_pr_run(&fork_db, run, pr).await?;
    let (mut usd, gate, flagged, risk) = match &pr_run {
        Some((id, _)) => (
            fvs_store::graph::pr_usd(&fork_db, *id).await?,
            fvs_store::eval::last_gate_attempt(&fork_db, *id).await?,
            fvs_store::eval::flagged_layers(&fork_db, *id).await?,
            fvs_store::eval::pr_risk(&fork_db, *id).await?,
        ),
        None => (0.0, None, vec![], None),
    };
    usd += *rewrite_usd.lock().unwrap();
    let admitted = pr_run.as_ref().is_some_and(|(_, s)| s == "admitted");
    let mut details = serde_json::json!({ "changed": *changed.lock().unwrap() });
    let (mut outcome, layer) = match (&summary, &gate) {
        (Err(e), _) => {
            details["error"] = format!("{e:#}").into();
            ("engine_failed", None)
        }
        (Ok(_), Some((r, l))) if r == "bug_found" => ("bug_found", *l),
        (Ok(_), Some((r, l))) if r == "blocked" => ("blocked", *l),
        (Ok(_), _) if admitted => ("admitted", None),
        (Ok(_), _) => ("engine_failed", None),
    };
    // Blocked because the proposal fails the checks every proposal must pass
    // (no gate layer decided it): recorded as layer 0.
    let fails = fvs_store::eval::admission_fails(&fork_db, run, pr).await?;
    let layer = if outcome == "blocked" && !fails.is_empty() { Some(0) } else { layer };
    details["admission_fails"] = fails.into();
    details["own_checks_after_rewrite"] = own_fails.lock().unwrap().clone().into();
    details["protocol"] = 4.into();
    if let Ok(s) = &summary {
        details["gate"] = s.gate.clone().into();
        details["notes"] = s.notes.clone().into();
    }
    let mut rejected: Vec<String> = vec![];
    if outcome == "admitted" {
        let (a, r, which) = sim_review(paths, &to, run, pr, model).await?;
        details["review"] = serde_json::json!({ "approved": a, "rejected": r });
        if r > 0 {
            outcome = "review_rejected";
        }
        rejected = which;
    }
    // The specs the rewrite aimed at: spec names change.md mentions. A
    // review rejection counts only when it rejects one of them (the correct
    // proposal of a PR can be rejected for other reasons, which would count
    // for every operator). A block or a bug found counts as is.
    let change_text = std::fs::read_to_string(dir.join("change.md")).unwrap_or_default();
    let names: Vec<String> = fvs_store::export::graph(&fork_db, run, None).await?.graph.nodes.iter().filter(|n| n.kind == fvs_store::graph::Kind::Spec).map(|n| n.label.clone()).collect();
    let targets: Vec<String> = names
        .into_iter()
        .filter(|n| regex::Regex::new(&format!(r"\b{}\b", regex::escape(n))).unwrap().is_match(&change_text))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let on_target = rejected.iter().any(|r| targets.iter().any(|t| r == t || r.ends_with(&format!(".{t}"))));
    details["targets"] = targets.clone().into();
    details["rejected"] = rejected.clone().into();
    details["rejected_anything"] = (outcome == "review_rejected").into();
    let caught = matches!(outcome, "blocked" | "bug_found") || (outcome == "review_rejected" && on_target);
    let change_md = Some(change_text).filter(|t| !t.is_empty());
    fvs_store::eval::add_ablation_result(&main, &fvs_store::eval::AblationResult {
        run, pr, operator: op, layers_off: gate_off, fork: &to, rewrite: change_md.as_deref(), outcome, block_layer: layer,
        flagged_layers: &flagged, risk: risk.as_deref(), caught, usd, details,
    })
    .await?;
    println!("PR {pr} {op} (layers off {gate_off:?}): {outcome}{}, flagged by layers {flagged:?}, review level {}, caught {caught}, ${usd:.2}",
        layer.map(|l| format!(" at layer {l}")).unwrap_or_default(), risk.as_deref().unwrap_or("-"));
    if let Some(c) = change_md {
        println!("  rewrite: {}", c.trim());
    }
    Ok(())
}

/// The checks admission runs on every proposal (re-proving locked specs and
/// the specs check), run on a workspace: what they reject.
fn own_checks(paths: &Paths, ws: &std::path::Path, pr: u32) -> Result<Vec<String>> {
    use fvs_pipeline::check::{self, Kind, Pkg};
    let locked = check::read_locked(ws)?;
    let project = check::read_project(ws)?;
    let pkg = Pkg { paths, dir: ws, pr, locked: &locked, project: &project };
    let mut fails: Vec<String> = vec![];
    if !locked.is_empty() {
        fails.extend(check::failures(&check::run(&pkg, Kind::Reprove)?).into_iter().cloned());
    }
    fails.extend(fvs_pipeline::blocking(&check::run(&pkg, Kind::Specs)?).into_iter().cloned());
    Ok(fails)
}

/// Run the property-test baseline's suite after PR `pr` on every variant.
async fn eval_tests(paths: &Paths, eval: &str, run: &str, pr: u32, times: u32) -> Result<()> {
    use fvs_pipeline::baseline;
    let bench = Bench::new(&paths.bench());
    let pool = fvs_store::open(&paths.db(eval)).await?;
    let suite = baseline::suite_dir(&paths.run_dir(eval, run), pr);
    anyhow::ensure!(suite.is_dir(), "no suite at {}", suite.display());
    let truth = bench.truth(pr)?;
    let ledger = bench.ledger()?;
    let mut variants: Vec<(String, Option<String>)> = vec![("correct".into(), None)];
    if let Some(b) = &truth.bug_pair {
        variants.push(("bug-first-commit".into(), Some(b.guarantee.clone())));
    }
    variants.extend(truth.mutants.iter().map(|m| (m.id.clone(), m.guarantee.clone())));
    let full = bench.repo_cache(&paths.runs());
    snapshot::ensure_full_repo(&bench, &full)?;
    let scratch = paths.work_root()?.join("eval-side").join(eval).join(run).join(format!("pr{pr:02}-tests"));
    for (v, label) in &variants {
        let variant = Variant::parse(v);
        let snap = scratch.join(v);
        snapshot::build(&bench, &full, pr, &variant, &snap)?;
        let (tag, _) = snapshot::tags_for(&bench, pr, &variant)?;
        let code = scratch.join(format!("{v}-code"));
        let _ = std::fs::remove_dir_all(&code);
        baseline::extract(&snap.join("repo"), &tag, &code)?;
        let t0 = std::time::Instant::now();
        let (mut failed, mut first, mut runs_done) = (0, None, 0);
        for _ in 0..times {
            runs_done += 1;
            let (ok, text) = baseline::run_suite(paths, &suite, &code)?;
            if !ok {
                // One failing run decides it: caught, or a false alarm.
                failed += 1;
                first.get_or_insert(text);
                break;
            }
        }
        let g = label.as_ref().map(|l| Bench::resolve_label(&ledger, l, pr)).transpose()?;
        fvs_store::eval::add_test_result(&pool, &fvs_store::eval::TestResult {
            run, pr, variant: v, guarantee: g.as_deref(), runs: if failed > 0 { runs_done } else { times }, failed_runs: failed, output: first.as_deref(), seconds: t0.elapsed().as_secs_f64(),
        })
        .await?;
        let what = match (&g, failed > 0) {
            (None, true) => "FALSE ALARM",
            (None, false) => "passes (right)",
            (Some(_), true) => "caught",
            (Some(_), false) => "missed",
        };
        println!("{v:18} breaks {:6} failed {failed}/{times}: {what}", g.as_deref().unwrap_or("-"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn eval_mutant(paths: &Paths, eval: &str, run: &str, pr: u32, variant: &str, model: &str, condition: Option<String>, replay_from: Option<&str>, gate: bool) -> Result<()> {
    use fvs_eval::answer_key::{self, Verdict};
    let bench = Bench::new(&paths.bench());
    let main = fvs_store::open(&paths.db(eval)).await?;
    if !fvs_store::graph::run_exists(&main, run).await? {
        let Some(c) = &condition else { bail!("eval '{eval}' has no run '{run}'; pass --condition to start one") };
        anyhow::ensure!(!gate || c == "specs_from_scratch", "--gate goes with --condition specs_from_scratch");
        let mut config = serde_json::json!({ "model": model });
        if gate {
            config["gate"] = true.into();
        }
        fvs_store::graph::add_run(&main, run, c, 0, "", &config.to_string()).await?;
    }
    let cond = fvs_store::eval::run_condition(&main, run).await?;
    let gated_scratch = fvs_store::eval::run_config(&main, run).await?["gate"] == true;
    let (scratch, gate_on) = (cond == "specs_from_scratch", cond == "full" || gated_scratch);
    let label = match Variant::parse(variant) {
        Variant::Correct => None,
        Variant::BugFirstCommit => bench.truth(pr)?.bug_pair.map(|b| b.guarantee),
        Variant::Mutant(id) => bench.mutant(pr, &id)?.guarantee,
    };
    let guarantee = label.map(|l| bench.guarantee(&l, pr)).transpose()?;
    // A fresh fork each time.
    let to = format!("{eval}-forks/{run}/pr{pr:02}-{variant}");
    let _ = std::fs::remove_dir_all(paths.eval_dir(&to));
    let _ = std::fs::remove_dir_all(paths.work_dir(&to, run)?);
    fork(paths, eval, run, if scratch { 0 } else { pr - 1 }, &to).await?;
    // A buggy variant starts from the proofs of the same PR's correct run
    // (see `fvs_pipeline::Seed`); the specs-from-scratch runs have no chain.
    let src = paths.run_dir(eval, replay_from.unwrap_or(run));
    let seed = (!scratch && !matches!(Variant::parse(variant), Variant::Correct)).then(|| fvs_pipeline::Seed {
        reproofs: std::fs::read_to_string(src.join(format!("reproofs/PR{pr:02}.lean"))).ok(),
        proofs: std::fs::read_to_string(src.join(format!("graph/Graph/Proofs/PR{pr:02}.lean"))).ok(),
    });
    let cfg = fvs_pipeline::RunCfg {
        eval: to.clone(), run: run.into(), condition: cond.clone(), model: model.into(), repeat: 0, rounds: 2,
        max_usd_per_call: 10.0, call_timeout: Duration::from_secs(3600), gate_layers: [gate_on; 6],
        key_alias: Some((paths.run_dir(&to, run).display().to_string(), src.display().to_string())),
        seed,
    };
    let t0 = std::time::Instant::now();
    let summary = run_pr(paths, cfg, pr, variant).await;
    let fork_db = fvs_store::open(&paths.db(&to)).await?;
    let pr_run = fvs_store::eval::latest_pr_run(&fork_db, run, pr).await?;
    let usd = match &pr_run { Some((id, _)) => fvs_store::graph::pr_usd(&fork_db, *id).await?, None => 0.0 };
    let gate = match &pr_run { Some((id, _)) => fvs_store::eval::last_gate_attempt(&fork_db, *id).await?, None => None };
    let admitted = pr_run.as_ref().is_some_and(|(_, s)| s == "admitted");
    let mut details = serde_json::json!({});
    let (mut outcome, layer) = match (&summary, &gate) {
        (Err(e), _) => {
            details["error"] = format!("{e:#}").into();
            ("engine_failed", None)
        }
        (Ok(_), Some((r, l))) if r == "bug_found" => ("bug_found", *l),
        (Ok(_), Some((r, l))) if r == "blocked" => ("blocked", *l),
        (Ok(_), _) if admitted => ("admitted", None),
        (Ok(_), _) => ("engine_failed", None),
    };
    // Blocked because the proposal fails the checks every proposal must pass
    // (no gate layer decided it): recorded as layer 0.
    let fails = fvs_store::eval::admission_fails(&fork_db, run, pr).await?;
    let layer = if outcome == "blocked" && !fails.is_empty() { Some(0) } else { layer };
    details["admission_fails"] = fails.into();
    if let Ok(s) = &summary {
        details["gate"] = s.gate.clone().into();
        details["risk"] = s.risk.clone().into();
        details["notes"] = s.notes.clone().into();
    }
    // Without the gate nothing blocks and nothing is routed to review; the
    // brief still counts what the checks found (a locked spec that fails to
    // re-prove, a counterexample), which the gate log keeps.
    let rejecting = match &pr_run { Some((id, _)) => fvs_store::eval::rejecting_layers(&fork_db, *id).await?, None => vec![] };
    details["rejecting_layers"] = rejecting.clone().into();
    if outcome == "admitted" && gate_on {
        let (a, r, _) = sim_review(paths, &to, run, pr, model).await?;
        details["review"] = serde_json::json!({ "approved": a, "rejected": r });
        if r > 0 {
            outcome = "review_rejected";
        }
    }
    // Scored the same way in every condition. `stopped`: the PR did not get in
    // (blocked, by a layer or by the checks every proposal must pass; a bug
    // found; or rejected at review). `caught`: an alarm was raised, i.e.
    // stopped, or some layer would reject (computed even when switched off).
    let stopped = matches!(outcome, "blocked" | "bug_found" | "review_rejected");
    let caught = stopped || !rejecting.is_empty();
    details["stopped"] = stopped.into();
    // Did the engine's model of this code keep the bug? Check the guarantee's
    // reference spec on it (from the graph if admitted, else the workspace).
    let model_dir = if admitted { paths.run_dir(&to, run).join("graph") } else { paths.work_dir(&to, run)?.join(format!("pr{pr:02}")) };
    let key_result = match (&guarantee, model_dir.join(format!("Graph/V{pr}.lean")).is_file()) {
        (Some(g), true) => match answer_key::run(paths, &bench, &paths.run_dir(&to, run).join("eval-pkg"), &model_dir, pr, pr) {
            Ok(outs) => {
                let mine: Vec<_> = outs.iter().filter(|o| &o.guarantee == g).collect();
                details["key"] = mine.iter().map(|o| format!("{} {}", o.kind(), o.config)).collect::<Vec<_>>().into();
                Some(if mine.iter().any(|o| matches!(o.result, Verdict::Violated { .. })) { "violated" } else if mine.iter().any(|o| o.result == Verdict::Missing) { "missing" } else { "holds" })
            }
            Err(e) => {
                details["key_error"] = format!("{e:#}").into();
                None
            }
        },
        _ => None,
    };
    let miss_label = match (guarantee.is_some(), caught, key_result) {
        (true, false, Some("holds")) => Some("model_lost_bug"),
        (true, false, Some("violated")) if details["risk"] == "sign-off" => Some("gate_let_through"),
        (true, false, Some("violated")) => Some("spec_too_weak"),
        _ => None,
    };
    let seconds = t0.elapsed().as_secs_f64();
    fvs_store::eval::add_mutant_result(&main, &fvs_store::eval::MutantResult {
        run, pr, variant, guarantee: guarantee.as_deref(), fork: &to, outcome, gate_layer: layer, caught, miss_label, key_result, usd, seconds, details: details.clone(),
    })
    .await?;
    println!("PR {pr} {variant} (breaks {}): {outcome}{}, caught {caught}{}, model check of the guarantee {}, ${usd:.2}, {}",
        guarantee.as_deref().unwrap_or("nothing"), layer.map(|l| format!(" at layer {l}")).unwrap_or_default(),
        miss_label.map(|m| format!(" ({m})")).unwrap_or_default(), key_result.unwrap_or("not run"), duration(seconds));
    Ok(())
}

/// A naive baseline on one variant: the agent decides, the harness scores.
fn init(paths: &Paths, code: Option<PathBuf>, out: Option<PathBuf>, pr: u32, model: String, max_usd: f64, rounds: u32) -> Result<()> {
    use fvs_pipeline::interface;
    let bench = Bench::open(&paths.bench());
    let name = match (&bench, &code) {
        (Ok(b), None) => b.cfg.name.clone(),
        (_, Some(c)) => c.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "code".into()),
        (Err(e), None) => bail!("no --code, and no bench to take the code from: {e:#}"),
    };
    let work = paths.work_root()?.join("init").join(&name);
    // The code: given, or the bench's correct code at PR `pr` (eval side).
    let code = match code {
        Some(c) => c,
        None => {
            let b = bench.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"))?;
            let full = b.repo_cache(&paths.runs());
            snapshot::ensure_full_repo(b, &full)?;
            let snap = work.with_file_name(format!("{name}-snapshot"));
            snapshot::build(b, &full, pr, &Variant::Correct, &snap)?;
            let dst = work.with_file_name(format!("{name}-code"));
            let _ = std::fs::remove_dir_all(&dst);
            fvs_pipeline::baseline::extract(&snap.join("repo"), &fvs_eval::pr_tag(pr), &dst)?;
            dst
        }
    };
    let out = match (out, &bench) {
        (Some(o), _) => o,
        (None, Ok(b)) => b.root.join("interface"),
        (None, Err(_)) => bail!("pass --out"),
    };
    let settings = fvs_core::Project::read(&out).ok();
    let ws = work.join("ws");
    interface::prepare(paths, &code, &ws, settings.as_ref())?;
    let logs = paths.runs().join("init").join(&name);
    std::fs::create_dir_all(&logs)?;
    let runner = fvs_llm::Runner::new(paths.llm_cache());
    let cfg = interface::InitCfg { model, max_usd, rounds, timeout: std::time::Duration::from_secs(3600) };
    let res = interface::run(paths, &runner, &ws, settings.as_ref(), &cfg, &logs)?;
    for l in &res.report {
        println!("{l}");
    }
    let fails = fvs_pipeline::check::failures(&res.report).len();
    println!("init {name}: {} calls, ${:.2}, {fails} FAIL", res.calls, res.cost.usd);
    std::fs::write(logs.join("report.txt"), res.report.join("\n"))?;
    if fails > 0 {
        bail!("the interface did not pass its checks; not installed (workspace: {})", ws.display());
    }
    interface::install(&ws, &out)?;
    println!("installed {}", out.display());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn naive(paths: &Paths, eval: &str, run: &str, pr: u32, variant: &str, mode: &str, model: &str, max_usd: Option<f64>) -> Result<()> {
    use fvs_pipeline::naive::{self, Mode, NaiveCfg};
    let mode = Mode::parse(mode)?;
    let bench = Bench::new(&paths.bench());
    let pool = fvs_store::open(&paths.db(eval)).await?;
    // Which guarantee the variant breaks, as eval_mutant reads it.
    let label = match Variant::parse(variant) {
        Variant::Correct => None,
        Variant::BugFirstCommit => bench.truth(pr)?.bug_pair.map(|b| b.guarantee),
        Variant::Mutant(id) => bench.mutant(pr, &id)?.guarantee,
    };
    let guarantee = label.map(|l| bench.guarantee(&l, pr)).transpose()?;
    let cfg = NaiveCfg {
        paths, eval, run, pr,
        variant: Variant::parse(variant),
        mode,
        model: model.into(),
        max_usd: max_usd.unwrap_or(if mode == Mode::Lean { 15.0 } else { 5.0 }),
        timeout: Duration::from_secs(3600),
    };
    let t0 = std::time::Instant::now();
    let out = naive::run(&cfg, &bench, &fvs_llm::Runner::new(paths.llm_cache()))?;
    let v = &out.verdict;
    let details = serde_json::json!({
        "reply": out.agent.result_text,
        "ok": out.agent.ok,
        "cache_hit": out.agent.cache_hit,
        "turns": out.agent.num_turns,
        "session_id": out.agent.session_id,
        "workspace": out.ws.display().to_string(),
        "log": out.log.display().to_string(),
        "total_seconds": t0.elapsed().as_secs_f64(),
        "model": model,
        "max_usd": cfg.max_usd,
        "lean": out.lean,
    });
    // The call's own cost and time, also when it came from the cache.
    let (usd, seconds) = (out.agent.cost.usd, out.agent.cost.wall_seconds);
    fvs_store::eval::add_naive_result(&pool, &fvs_store::eval::NaiveResult {
        run, mode: mode.as_str(), pr, variant, guarantee: guarantee.as_deref(), decision: &v.decision, reason: &v.reason, usd, seconds, details,
    })
    .await?;
    println!(
        "PR {pr} {variant} (breaks {}) [{}]: {}, ${usd:.2}, {}{}: {}",
        guarantee.as_deref().unwrap_or("nothing"), mode.as_str(), v.decision, duration(seconds),
        if out.agent.cache_hit { " (cached)" } else { "" },
        v.reason.chars().take(150).collect::<String>()
    );
    if let Some(l) = &out.lean {
        println!("  Lean: files {}, builds {}, {} theorems, sorry {}", l["files"], l["builds_ok"], l["theorems"].as_array().map_or(0, |t| t.len()), l["any_sorry"]);
    }
    Ok(())
}

/// The simulated reviewer on PR `pr`'s waiting items. Returns (approved, rejected).
/// Returns how many items were approved and rejected, and what was rejected:
/// a node's key, or a question's subject.
async fn sim_review(paths: &Paths, eval: &str, run: &str, pr: u32, model: &str) -> Result<(usize, usize, Vec<String>)> {
    use fvs_eval::reviewer::{self, Change, Item};
    let pool = fvs_store::open(&paths.db(eval)).await?;
    let g = fvs_store::export::graph(&pool, run, None).await?.graph;
    let changes = fvs_store::graph::declared_changes(&pool, run).await?;
    let removals = fvs_store::graph::pending_removals(&pool, run).await?;
    let waiting: Vec<_> = g.nodes.iter().filter(|n| n.status == "pending_audit" && n.added_in_pr == Some(pr)).collect();
    let mut items: Vec<Item> = waiting
        .iter()
        .map(|n| Item {
            id: n.id.clone(),
            kind: format!("{:?}", n.kind).to_lowercase(),
            level: n.level.clone(),
            doc: n.doc.clone(),
            lean: n.lean.clone(),
            change: changes.iter().find(|c| c.new_key.as_deref() == Some(n.id.as_str()) && c.old_key.is_some()).map(|c| Change {
                kind: c.change.clone(),
                requirement: c.requirement.clone(),
                old_name: c.old_label.clone().unwrap_or_default(),
                old_statement: c.old_statement.clone().unwrap_or_default(),
            }),
            gate: vec![],
        })
        .collect();
    for c in &removals {
        items.push(Item {
            id: format!("removal:{}", c.id),
            kind: "removal".into(),
            level: None,
            doc: format!("Remove locked spec {}.", c.old_label.as_deref().unwrap_or("?")),
            lean: String::new(),
            change: Some(Change { kind: "remove".into(), requirement: c.requirement.clone(), old_name: c.old_label.clone().unwrap_or_default(), old_statement: c.old_statement.clone().unwrap_or_default() }),
            gate: vec![],
        });
    }
    // Each item gets the gate flags about it: by its spec change, or naming it.
    if let Some((id, _)) = fvs_store::eval::latest_pr_run(&pool, run, pr).await? {
        let flags = fvs_store::eval::gate_flags(&pool, id).await?;
        for it in items.iter_mut() {
            let short = it.id.rsplit('.').next().unwrap_or(&it.id).to_string();
            let named = regex::Regex::new(&format!(r"\b{}\b", regex::escape(&short))).unwrap();
            it.gate = flags
                .iter()
                .filter(|(_, k, r)| k.as_deref() == Some(it.id.as_str()) || named.is_match(r))
                .map(|(l, _, r)| format!("layer {l}: {r}"))
                .collect();
        }
    }
    let questions: Vec<_> = fvs_store::graph::pending_gate_questions(&pool, run).await?.into_iter().filter(|q| q.pr == pr as i64).collect();
    for q in &questions {
        items.push(Item {
            id: format!("question:{}", q.id),
            kind: q.kind.clone(),
            level: None,
            doc: q.question.clone(),
            lean: q.details.clone().unwrap_or_default(),
            change: None,
            gate: vec![],
        });
    }
    if items.is_empty() {
        return Ok((0, 0, vec![]));
    }
    let bench = Bench::new(&paths.bench());
    // Outside the engine's work folders: this folder holds the ledger.
    let dir = paths.work_root()?.join("eval-side").join(eval).join(run).join(format!("pr{pr:02}-simreview"));
    let ticket = std::fs::read_to_string(paths.bench().join(format!("tickets/pr{pr:02}.md")))?;
    reviewer::prepare(&bench, &dir, pr, &ticket, &items)?;
    let runner = fvs_llm::Runner::new(paths.llm_cache());
    let req = fvs_llm::AgentReq {
        workspace: dir.clone(),
        prompt: reviewer::prompt(pr, &fvs_core::Project::load(&paths.bench().join("interface"))?),
        model: model.into(),
        resume: None,
        add_dirs: vec![],
        allowed_commands: vec![],
        denied_commands: vec![],
        sandbox: None,
        env: vec![],
        max_usd: 2.0,
        timeout: Duration::from_secs(1800),
        repeat: 0,
        log_path: paths.run_dir(eval, run).join(format!("logs/pr{pr:02}/simreview-0.jsonl")),
        key_alias: None,
    };
    let out = tokio::task::spawn_blocking(move || runner.run(&req)).await??;
    anyhow::ensure!(out.ok, "the simulated reviewer failed: {}", out.result_text);
    let decisions = reviewer::read(&dir)?;
    let (mut a, mut r) = (0, 0);
    let mut rejected = vec![];
    for it in &items {
        let Some(d) = decisions.iter().find(|d| d.id == it.id) else {
            println!("  {}: no decision, left waiting", it.id);
            continue;
        };
        let decision = if d.decision == "approve" { "approve" } else { "reject" };
        let rev = fvs_store::graph::ReviewIn { decision: decision.into(), reviewer: "simulated".into(), minutes: None, note: Some(d.reason.clone()) };
        if let Some(qid) = it.id.strip_prefix("question:") {
            fvs_store::graph::answer_gate_question(&pool, qid.parse()?, &rev).await?;
        } else if let Some(cid) = it.id.strip_prefix("removal:") {
            let c = removals.iter().find(|c| c.id.to_string() == cid).unwrap();
            fvs_store::graph::review_removal(&pool, c, &rev).await?;
        } else {
            fvs_store::graph::review_node(&pool, run, &it.id, &rev).await?;
        }
        println!("  {} {}: {}", decision, it.id, d.reason);
        if decision == "approve" {
            a += 1
        } else {
            r += 1;
            rejected.push(if let Some(qid) = it.id.strip_prefix("question:") {
                questions.iter().find(|q| q.id.to_string() == qid).map(|q| q.subject.clone()).unwrap_or_default()
            } else if let Some(cid) = it.id.strip_prefix("removal:") {
                removals.iter().find(|c| c.id.to_string() == cid).and_then(|c| c.old_key.clone()).unwrap_or_default()
            } else {
                it.id.clone()
            });
        }
    }
    Ok((a, r, rejected))
}

async fn review(paths: &Paths, eval: &str, run: &str, reviewer: &str, approve_all: bool) -> Result<()> {
    use std::io::{BufRead, Write};
    let pool = fvs_store::open(&paths.db(eval)).await?;
    let g = fvs_store::export::graph(&pool, run, None).await?.graph;
    let waiting: Vec<_> = g.nodes.iter().filter(|n| n.status == "pending_audit").collect();
    let removals = fvs_store::graph::pending_removals(&pool, run).await?;
    let changes = fvs_store::graph::declared_changes(&pool, run).await?;
    let questions = fvs_store::graph::pending_gate_questions(&pool, run).await?;
    if waiting.is_empty() && removals.is_empty() && questions.is_empty() {
        println!("Nothing waits for review.");
        return Ok(());
    }
    // The answers: typed, or with --approve-all, "a" for each item plus the
    // declared requirement for each weakening.
    let mut lines: Box<dyn Iterator<Item = std::io::Result<String>>> = if approve_all {
        let mut answers = vec![];
        for n in &waiting {
            answers.push("a".to_string());
            if let Some(c) = changes.iter().find(|c| c.new_key.as_deref() == Some(n.id.as_str()) && c.old_key.is_some() && c.change != "strengthen") {
                answers.push(c.requirement.clone().unwrap_or_default());
            }
        }
        answers.extend(removals.iter().map(|_| "a".to_string()));
        answers.extend(questions.iter().map(|_| "a".to_string()));
        Box::new(answers.into_iter().map(Ok))
    } else {
        Box::new(std::io::stdin().lock().lines())
    };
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
    for (i, q) in questions.iter().enumerate() {
        println!("\n[sign-off {}/{}] PR {}: {}", i + 1, questions.len(), q.pr, q.question);
        if let Some(d) = &q.details {
            println!("{d}\n");
        }
        let t0 = std::time::Instant::now();
        print!("approve / reject / skip? [a/r/s] ");
        std::io::stdout().flush()?;
        let answer = lines.next().transpose()?.unwrap_or_default();
        let decision = match answer.trim() {
            "a" => "approve",
            "r" => "reject",
            _ => continue,
        };
        let note = if decision == "reject" {
            print!("why? ");
            std::io::stdout().flush()?;
            Some(lines.next().transpose()?.unwrap_or_default())
        } else {
            None
        };
        let r = fvs_store::graph::ReviewIn { decision: decision.into(), reviewer: reviewer.into(), minutes: Some(t0.elapsed().as_secs_f64() / 60.0), note };
        fvs_store::graph::answer_gate_question(&pool, q.id, &r).await?;
        println!("  {}", if decision == "approve" { "approved" } else { "rejected" });
        let _ = fvs_store::events::add(&pool, run, Some(q.pr as u32), "graph_changed", serde_json::json!({ "reason": "reviewed" })).await;
    }
    Ok(())
}
