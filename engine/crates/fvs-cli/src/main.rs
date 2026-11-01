//! `fvs` command line. M0 exposes the building blocks; `ingest`, `run-pr`,
//! `review`, `eval` and `report` arrive with their milestones.

use anyhow::{bail, Result};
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
    /// Build the example graph (hand-written PR 1 model) into runs/<eval>/fvs.db.
    ExampleGraph { #[arg(long, default_value = "example")] eval: String },
    /// Write one run's graph in the frontend's JSON format.
    Export {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long = "up-to")] up_to: Option<u32>,
        #[arg(long)] out: PathBuf,
    },
    /// Serve one run's graph over HTTP for the frontend.
    Serve {
        #[arg(long)] eval: String,
        #[arg(long)] run: String,
        #[arg(long, default_value_t = 8787)] port: u16,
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
                max_usd,
                timeout: Duration::from_secs(600),
                repeat: 0,
            };
            let out = runner.run(&req)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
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
        Cmd::Serve { eval, run, port } => {
            let pool = fvs_store::open(&paths.db(&eval)).await?;
            let app = fvs_api::router(fvs_api::AppState { pool, run_id: std::sync::Arc::new(run) });
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
            println!("serving on http://127.0.0.1:{port}");
            fvs_api::serve(listener, app).await?;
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
