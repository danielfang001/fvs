//! One PR through the engine (M2: no gate yet).
//!
//! 1. The harness builds the PR's snapshot; the engine only sees it through `Visible`.
//! 2. Ingest the ticket; seed the assumptions this PR can see.
//! 3. Agent stages, each in the PR's workspace with the check tool: model,
//!    specs and examples, proofs. After each, the engine runs the check
//!    itself and gives the agent the failures, up to `rounds` times. If the
//!    proofs agent proves a draft false (`<name>_V<k>_false`), the model agent
//!    gets the run once to decide whether the model is wrong; if it changes the
//!    model, the specs are checked again and the proofs agent tries again.
//! 4. Copy the files into the run's graph repo and run every check again
//!    there. Those results are the ones that count.
//! 5. Drafts without a proof get the bounded check; a counterexample is
//!    replayed by the kernel and recorded as a finding.
//! 6. Admit: nodes, edges, proof records, gate attempt, review summary; commit
//!    and tag the graph repo.

pub mod baseline;
pub mod check;
pub mod examples;
pub mod gate;
pub mod intent;
pub mod interface;
pub mod live;
pub mod naive;
pub mod prompts;
pub mod workspace;

use anyhow::{bail, Context, Result};
use check::{failures, Kind, Pkg};
use fvs_core::{Paths, Visible};
use fvs_eval::{snapshot, Bench, Variant};
use fvs_llm::{AgentOut, AgentReq, Runner};
use fvs_store::graph::{self, Check, EdgeKind, NewNode, NewPr, ProofRecord, Status};
use fvs_store::Pool;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct RunCfg {
    pub eval: String,
    pub run: String,
    pub condition: String,
    pub model: String,
    pub repeat: u32,
    pub max_usd_per_call: f64,
    pub call_timeout: Duration,
    /// Feedback rounds after the first attempt of a stage.
    pub rounds: u32,
    /// Gate layers 1 to 6 on or off (for the ablation). An off layer is still
    /// computed and logged, but does not block or raise the review level.
    pub gate_layers: [bool; 6],
    /// Set for a fork: see `AgentReq::key_alias`.
    pub key_alias: Option<(String, String)>,
    /// A variant of a PR whose correct code already ran: its proofs, to
    /// start from.
    pub seed: Option<Seed>,
}

/// Proofs from the run of the same PR on its correct code. The re-proofs are
/// checked first and the re-prove agent is called only if any fail; the
/// final proofs file is given to the proofs agent to read. Every proof is
/// still checked by Lean, so a seed can't make a false result, only save
/// the agents finding the same proofs again.
#[derive(Clone, Debug, Default)]
pub struct Seed {
    /// The proofs file right after the re-prove stage.
    pub reproofs: Option<String>,
    /// The proofs file as admitted.
    pub proofs: Option<String>,
}

const SEED_NOTE: &str = "\n`Graph/Proofs/{k}.lean` already holds proofs from an earlier run of this PR on slightly \
different code. Start from them: run the check, keep what passes, and fix or replace what fails.\n";

/// What a stage ends with: the engine's own report, the agent session (to
/// resume later), and the next round number.
struct StageOut {
    report: Vec<String>,
    session: Option<String>,
    next_round: u32,
}

#[derive(Debug, Default)]
pub struct PrSummary {
    pub pr_run_id: i64,
    pub drafts: Vec<String>,
    pub proved: Vec<String>,
    pub bounded: Vec<String>,
    pub counterexamples: Vec<String>,
    /// Locked specs re-proved on this PR's model, and those it breaks.
    pub reproved: Vec<String>,
    pub locked_broken: Vec<String>,
    /// `passed`, or why the gate blocked the PR.
    pub gate: String,
    /// Gate layer 6: `light`, `standard` or `sign-off`.
    pub risk: String,
    /// Gate layer 3's findings, and mutants no spec rejected.
    pub intent: Vec<String>,
    pub survivors: Vec<String>,
    /// Facts about the new model: every run well-formed, behaves like the previous model.
    pub wf_proved: bool,
    pub preserves: Option<String>,
    pub usd: f64,
    pub calls: u32,
    pub notes: Vec<String>,
    /// The whole PR run, start to finish.
    pub wall_seconds: f64,
    /// Inside it: agent calls (fresh ones; a cache hit takes about no time) and Lean checks.
    pub agent_seconds: f64,
    pub check_seconds: f64,
}

#[derive(Deserialize, Debug, Clone)]
pub struct DraftInfo {
    pub name: String,
    pub level: String,
    pub covers: Vec<String>,
    pub doc: String,
    /// The locked spec this draft replaces (a declared change).
    #[serde(default)]
    pub replaces: Option<String>,
}

#[derive(Deserialize, Debug)]
struct RemovalInfo {
    spec: String,
    requirement: String,
}

/// FAIL lines the agent should act on, but that don't stop a stage when they
/// remain: a draft the model breaks (a code bug, or a spec too strong) and a
/// mutant no spec rejects. The gate decides what they mean.
fn is_finding(l: &str) -> bool {
    l.contains("breaks this draft") || l.contains("no spec rejects mutant")
}

pub fn blocking(report: &[String]) -> Vec<&String> {
    failures(report).into_iter().filter(|l| !is_finding(l)).collect()
}

/// What gate layer 3 found.
#[derive(Default)]
struct Aligned {
    /// `None` when there was nothing to check.
    findings: Option<Vec<String>>,
    /// The checklist finished, so a draft with no finding passed.
    checked: bool,
    translations: std::collections::BTreeMap<String, String>,
}

/// What the model agent did after a spec was proved false on its model.
enum Recheck {
    /// The model failed its check afterwards.
    Failed(String),
    /// The model is unchanged: the refutations stand.
    Kept,
    Changed,
}

#[derive(Deserialize, Debug)]
struct MetaInfo {
    files: Vec<String>,
    commit: String,
    steps: serde_json::Value,
    assumptions: Vec<String>,
}

pub struct Ticket {
    pub title: String,
    pub description: String,
    pub requirements: Vec<(String, String)>,
}

/// `# #1 Title`, a description, then `- R1. text` lines.
/// Files under `dir`, recursively.
fn walk(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            if p.is_dir() { stack.push(p) } else { out.push(p) }
        }
    }
    Ok(out)
}

pub fn parse_ticket(text: &str) -> Ticket {
    let mut title = String::new();
    let mut desc = vec![];
    let mut reqs = vec![];
    let re = regex::Regex::new(r"^- (R\d+)\.\s*(.*)$").unwrap();
    let mut in_desc = true;
    for line in text.lines() {
        if let Some(t) = line.strip_prefix("# ") {
            title = t.trim_start_matches(|c: char| c == '#' || c.is_ascii_digit()).trim().to_string();
        } else if line.starts_with("**Requirements") {
            in_desc = false;
        } else if let Some(c) = re.captures(line) {
            reqs.push((c[1].to_string(), c[2].trim().to_string()));
        } else if let Some((_, last)) = reqs.last_mut().filter(|_| line.starts_with("  ")) {
            last.push(' ');
            last.push_str(line.trim());
        } else if in_desc && !line.trim().is_empty() {
            desc.push(line.trim().to_string());
        }
    }
    Ticket { title, description: desc.join(" "), requirements: reqs }
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let o = Command::new("git").current_dir(dir).args(args).output()?;
    if !o.status.success() {
        bail!("git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&o.stderr));
    }
    Ok(String::from_utf8(o.stdout)?)
}

/// The doc comment and body of the top-level declaration whose line contains `start`.
pub fn extract_decl(src: &str, start: &str) -> Option<String> {
    let lines: Vec<&str> = src.lines().collect();
    let i = lines.iter().position(|l| l.contains(start))?;
    let mut a = i;
    if a > 0 && lines[a - 1].trim_end().ends_with("-/") {
        a -= 1;
        while a > 0 && !lines[a].trim_start().starts_with("/--") {
            a -= 1;
        }
    }
    let top = ["def ", "theorem ", "structure ", "inductive ", "abbrev ", "instance ", "/--", "/-!", "namespace ", "end ", "-- @obs", "open ", "#"];
    let mut b = i + 1;
    while b < lines.len() && !top.iter().any(|t| lines[b].starts_with(t)) {
        b += 1;
    }
    Some(lines[a..b].join("\n").trim_end().to_string())
}

fn between(src: &str, a: &str, b: &str) -> Option<String> {
    let i = src.find(a)? + a.len();
    let j = src[i..].find(b)? + i;
    Some(src[i..j].trim().to_string())
}

pub struct Engine<'a> {
    pub paths: &'a Paths,
    pub pool: &'a Pool,
    pub cfg: RunCfg,
    pub runner: Runner,
    /// Eval harness only (gate ablation): called with the workspace after the
    /// agent stages and before admission, to rewrite the proposal there.
    pub inject: Option<&'a (dyn Fn(&Path) -> Result<()> + Sync)>,
}

impl Engine<'_> {
    fn run_dir(&self) -> PathBuf {
        self.paths.run_dir(&self.cfg.eval, &self.cfg.run)
    }

    async fn log_call(&self, pr_run_id: i64, stage: &str, out: &AgentOut, log: &Path, started_at: String) -> Result<()> {
        let c = graph::LlmCall {
            stage: stage.into(),
            model: self.cfg.model.clone(),
            cache_key: out.cache_key.clone(),
            cache_hit: out.cache_hit,
            input_tokens: out.cost.input_tokens,
            output_tokens: out.cost.output_tokens,
            cache_read_tokens: out.cost.cache_read_tokens,
            cache_write_tokens: out.cost.cache_write_tokens,
            usd: out.cost.usd,
            wall_seconds: out.cost.wall_seconds,
            log_path: log.display().to_string(),
            audit: serde_json::to_string(&out.audit)?,
            started_at: Some(started_at),
        };
        graph::add_llm_call(self.pool, &self.cfg.run, Some(pr_run_id), &c).await
    }

    /// Append a live-view event. Never fails the run.
    async fn event(&self, pr: u32, kind: &str, data: serde_json::Value) {
        let _ = fvs_store::events::add(self.pool, &self.cfg.run, Some(pr), kind, data).await;
    }

    /// The six `gate_layer` events of an admission (see `live::gate_layers`).
    async fn gate_events(&self, pr: u32, decision: Option<&gate::Decision>, routing: Option<&gate::Routing>, changes: &[gate::Change], later: &gate::Later) {
        for e in live::gate_layers(decision, routing, changes, later, self.cfg.gate_layers) {
            self.event(pr, "gate_layer", e).await;
        }
    }

    /// One agent stage with feedback rounds, numbered from `first_round`.
    /// `resume` continues an earlier session of the same stage. With no
    /// `prompt`, the engine runs the check first and calls the agent only if
    /// it fails.
    async fn stage(
        &self,
        ws: &workspace::Workspace,
        pr_run_id: i64,
        kind: Kind,
        prompt: Option<String>,
        resume: Option<String>,
        first_round: u32,
        summary: &mut PrSummary,
    ) -> Result<StageOut> {
        let name = kind.name();
        let check_cmd = format!("{} {}", self.paths.root.join("engine/bin/fvs-check").display(), name);
        let logs = self.run_dir().join(format!("logs/pr{:02}", ws.pr));
        let blocking_of = |report: &[String]| -> usize {
            // In the specs stage, findings don't block (see `is_finding`).
            if kind == Kind::Specs { blocking(report).len() } else { failures(report).len() }
        };
        let mut session = resume;
        let mut prompt = match prompt {
            Some(p) => p,
            None => {
                let pkg = Pkg { paths: self.paths, dir: &ws.dir, pr: ws.pr, locked: &ws.locked, project: &ws.project };
                let report = self.check(&pkg, kind, pr_run_id, name, first_round, None, summary).await?;
                if blocking_of(&report) == 0 {
                    return Ok(StageOut { report, session, next_round: first_round });
                }
                prompts::feedback(&report)
            }
        };
        let last = first_round + self.cfg.rounds;
        for round in first_round..=last {
            let log = logs.join(format!("{name}-{round}.jsonl"));
            let req = AgentReq {
                workspace: ws.dir.clone(),
                prompt: prompt.clone(),
                model: self.cfg.model.clone(),
                resume: session.clone(),
                add_dirs: vec![],
                allowed_commands: vec![check_cmd.clone()],
                denied_commands: vec![],
                sandbox: None,
                env: vec![
                    ("FVS_ROOT".into(), self.paths.root.display().to_string()),
                    ("FVS_WS".into(), ws.dir.display().to_string()),
                    ("FVS_PR".into(), ws.pr.to_string()),
                ],
                max_usd: self.cfg.max_usd_per_call,
                timeout: self.cfg.call_timeout,
                repeat: self.cfg.repeat,
                log_path: log.clone(),
                key_alias: self.cfg.key_alias.clone(),
            };
            self.event(ws.pr, "stage_started", serde_json::json!({ "stage": name, "round": round })).await;
            // Follow the session's log while it runs, unless the answer comes from the cache.
            let follower = if self.runner.is_cached(&req)? {
                None
            } else {
                // A log left by an earlier attempt at this PR would be replayed as if it were this session.
                let _ = std::fs::remove_file(&log);
                Some(live::Follower::start(self.pool.clone(), self.cfg.run.clone(), ws.pr, name.to_string(), round, log.clone()))
            };
            let started_at = fvs_store::iso(std::time::SystemTime::now());
            // The call blocks for minutes; run it off the async threads so the follower keeps going.
            let (runner, call) = (self.runner.clone(), req.clone());
            let result = tokio::task::spawn_blocking(move || runner.run(&call)).await?;
            if let Some(f) = follower {
                f.finish().await;
            }
            let out = result?;
            self.event(ws.pr, "agent_call_finished", serde_json::json!({
                "stage": name, "round": round, "seconds": out.cost.wall_seconds,
                "usd": if out.cache_hit { 0.0 } else { out.cost.usd }, "cacheHit": out.cache_hit,
            })).await;
            self.log_call(pr_run_id, name, &out, &log, started_at).await?;
            summary.calls += 1;
            summary.agent_seconds += out.cost.wall_seconds;
            if !out.cache_hit {
                summary.usd += out.cost.usd;
            }
            if !out.audit.clean() {
                summary.notes.push(format!("{name} round {round}: audit {:?}", out.audit));
            }
            let report_path = logs.join(format!("{name}-{round}.report.txt"));
            let report = self.check(&Pkg { paths: self.paths, dir: &ws.dir, pr: ws.pr, locked: &ws.locked, project: &ws.project }, kind, pr_run_id, name, round, Some(&report_path), summary).await?;
            std::fs::write(&report_path, report.join("\n"))?;
            session = Some(out.session_id.clone());
            let blocking = blocking_of(&report);
            if blocking == 0 || round == last {
                self.event(ws.pr, "stage_finished", serde_json::json!({ "stage": name, "ok": blocking == 0 })).await;
                summary.notes.push(format!("{name}: {} after round {round}; agent said: {}", if blocking == 0 { "passed" } else { "still failing" }, out.result_text.chars().take(600).collect::<String>()));
                return Ok(StageOut { report, session, next_round: round + 1 });
            }
            prompt = prompts::feedback(&report);
        }
        unreachable!()
    }

    /// Run `check::run`, timing it and logging it in `lean_calls`.
    async fn check(&self, pkg: &Pkg<'_>, kind: Kind, pr_run_id: i64, stage: &str, round: u32, log: Option<&Path>, summary: &mut PrSummary) -> Result<Vec<String>> {
        let (t0, started_at) = (std::time::Instant::now(), fvs_store::iso(std::time::SystemTime::now()));
        let report = check::run(pkg, kind)?;
        let secs = t0.elapsed().as_secs_f64();
        summary.check_seconds += secs;
        let fails = failures(&report);
        self.event(pkg.pr, "check_finished", serde_json::json!({
            "stage": stage, "round": round, "check": kind.name(), "seconds": secs, "ok": fails.is_empty(), "failCount": fails.len(),
            "fails": fails.iter().take(20).map(|l| live::clip(l, 300)).collect::<Vec<_>>(),
        })).await;
        if let Some(drafts) = live::draft_states(kind, &report, &pkg.v()) {
            self.event(pkg.pr, "drafts_updated", serde_json::json!({ "stage": stage, "round": round, "check": kind.name(), "drafts": drafts })).await;
        }
        let log = log.map(|p| p.display().to_string());
        let kind = format!("check {}", kind.name());
        graph::add_lean_call(self.pool, &self.cfg.run, pr_run_id, stage, &kind, secs, failures(&report).is_empty(), log.as_deref(), Some(&started_at)).await?;
        Ok(report)
    }

    /// One PR, start to finish. Records how long it took (`pr_runs.wall_seconds`)
    /// whether it admits, fails its checks or stops with an error.
    pub async fn run_pr(&self, bench: &Bench, pr: u32, variant: &Variant) -> Result<PrSummary> {
        let t0 = std::time::Instant::now();
        let mut pr_run_id = None;
        let result = self.run_pr_steps(bench, pr, variant, &mut pr_run_id).await;
        let wall = t0.elapsed().as_secs_f64();
        if let Some(id) = pr_run_id {
            graph::set_pr_wall_time(self.pool, id, wall).await?;
            let (status, usd, error) = match &result {
                Ok(s) => {
                    let st: String = graph::pr_status(self.pool, id).await.unwrap_or_default();
                    (if st == "admitted" { "admitted" } else { "failed" }, s.usd, None)
                }
                Err(e) => {
                    graph::set_pr_status(self.pool, id, "error", None).await?;
                    (
                        "error",
                        graph::pr_usd(self.pool, id).await.unwrap_or(0.0),
                        Some(live::clip(&format!("{e:#}"), 1000)),
                    )
                }
            };
            self.event(pr, "run_finished", serde_json::json!({ "status": status, "seconds": wall, "usd": usd, "error": error })).await;
        }
        let mut summary = result?;
        summary.wall_seconds = wall;
        Ok(summary)
    }

    async fn run_pr_steps(&self, bench: &Bench, pr: u32, variant: &Variant, id_out: &mut Option<i64>) -> Result<PrSummary> {
        let mut summary = PrSummary::default();
        let rd = self.run_dir();
        let (snap, gdir) = (rd.join("snapshot"), rd.join("graph"));

        // 1. Harness side: the snapshot.
        let full = bench.repo_cache(&self.paths.runs());
        snapshot::ensure_full_repo(bench, &full)?;
        snapshot::build(bench, &full, pr, variant, &snap)?;
        let (tag, base) = snapshot::tags_for(bench, pr, variant)?;

        // Run row and graph repo.
        if !graph::run_exists(self.pool, &self.cfg.run).await? {
            let config = serde_json::json!({ "model": self.cfg.model, "max_usd_per_call": self.cfg.max_usd_per_call, "rounds": self.cfg.rounds, "gate": "none (M2)" });
            let commit = git(&self.paths.root, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
            graph::add_run(self.pool, &self.cfg.run, &self.cfg.condition, self.cfg.repeat, commit.trim(), &config.to_string()).await?;
        }
        if !gdir.join(".git").is_dir() {
            std::fs::create_dir_all(&gdir)?;
            git(&gdir, &["init", "-q", "-b", "main"])?;
            std::fs::write(gdir.join(".gitignore"), ".lake/\n.fvs/\nlake-manifest.json\n")?;
        }
        let project = fvs_core::Project::load(&snap.join("interface"))?;
        let vis = Visible::new(&snap, &gdir)?;
        // The vocabulary before this PR: the snapshot's, or (when PRs may add
        // to it) the graph repo's own copy, started from the snapshot's.
        let grows = project.vocabulary == fvs_core::Vocabulary::Grows;
        let iface = if grows { gdir.join("interface") } else { snap.join("interface") };
        if grows && !iface.join(fvs_core::Project::FILE).is_file() {
            for f in walk(&snap.join("interface"))? {
                let rel = f.strip_prefix(&snap)?;
                vis.write(&gdir.join(rel), &std::fs::read_to_string(&f)?)?;
            }
        }
        check::write_lakefile(&gdir, self.paths, &iface, &project)?;

        // 2. Ingest.
        let ticket = parse_ticket(&vis.read_to_string(Path::new(&format!("tickets/pr{pr:02}.md")))?);
        let kind = if base.is_none() { "initial" } else { "feature" }; // replaced by the specs agent's `kind` at admission
        let pr_run_id = graph::add_pr(self.pool, &self.cfg.run, &NewPr {
            pr,
            tag: tag.clone(),
            base_tag: base.clone(),
            variant: variant.as_str().into(),
            kind: kind.into(),
            title: ticket.title.clone(),
            description: ticket.description.clone(),
        })
        .await?;
        summary.pr_run_id = pr_run_id;
        *id_out = Some(pr_run_id);
        graph::set_pr_started(self.pool, pr_run_id).await?;
        self.event(pr, "run_started", serde_json::json!({ "variant": variant.as_str(), "model": self.cfg.model })).await;
        for (id, t) in &ticket.requirements {
            graph::add_requirement(self.pool, pr_run_id, id, t).await?;
        }
        let assumptions: Vec<graph::Assumption> = serde_yaml::from_str(&vis.read_to_string(Path::new("interface/assumptions.yaml"))?)?;
        graph::seed_assumptions(self.pool, &self.cfg.run, &assumptions, pr).await?;
        let rows = graph::locked_spec_list(self.pool, &self.cfg.run).await?;
        let mut locked: Vec<check::Locked> = vec![];
        for l in &rows {
            let was_proved = graph::was_proved(self.pool, &self.cfg.run, &l.key, pr).await?;
            locked.push(check::Locked { name: l.name.clone(), pr: l.pr as u32, index: l.index as usize, level: l.level.clone(), was_proved });
        }
        let locked_docs: Vec<(String, String)> = rows.iter().map(|l| (l.name.clone(), l.doc.clone())).collect();

        // 3. Agent stages.
        let work = self.paths.work_dir(&self.cfg.eval, &self.cfg.run)?.join(format!("pr{pr:02}"));
        let ws = workspace::prepare(self.paths, &vis, &work, pr, &tag, base.as_deref(), &locked, &iface, grows)?;
        let v = format!("V{pr}");
        // The prompts say `<script> model` etc.; the allowed command is built the same way in `stage`.
        let script = self.paths.root.join("engine/bin/fvs-check").display().to_string();
        let proved_before: Vec<String> = locked.iter().filter(|l| l.was_proved).map(|l| l.name.clone()).collect();
        let c = prompts::Ctx { pr, kind, requirements: &ticket.requirements, locked: &locked_docs, check: &script, proved_before: &proved_before, project: &ws.project };
        let model = self.stage(&ws, pr_run_id, Kind::Model, Some(prompts::model(&c)), None, 0, &mut summary).await?;
        if !failures(&model.report).is_empty() {
            return self.fail(pr_run_id, &format!("model stage failed: {:?}", failures(&model.report)), summary).await;
        }
        let mut model_at = (model.session.clone(), model.next_round);

        // Gate layer 1 runs first: what the new model does to the locked specs
        // tells the drafting agent whether anything has to change.
        let mut layer1_text = None;
        if !locked.is_empty() {
            let pkg = Pkg { paths: self.paths, dir: &ws.dir, pr, locked: &ws.locked, project: &ws.project };
            let seeded = match self.cfg.seed.as_ref().and_then(|x| x.reproofs.as_ref()) {
                Some(src) => {
                    std::fs::create_dir_all(pkg.proofs_file().parent().unwrap())?;
                    std::fs::write(pkg.proofs_file(), src)?;
                    Some(self.check(&pkg, Kind::Reprove, pr_run_id, "reprove", 0, None, &mut summary).await?)
                }
                None => None,
            };
            let mut r = match seeded {
                Some(report) if failures(&report).is_empty() => {
                    summary.notes.push("reprove: the re-proofs from the correct code's run all pass on this code".into());
                    StageOut { report, session: None, next_round: 1 }
                }
                Some(_) => {
                    let p = prompts::reprove(&c) + &SEED_NOTE.replace("{k}", &format!("PR{pr:02}"));
                    self.stage(&ws, pr_run_id, Kind::Reprove, Some(p), None, 1, &mut summary).await?
                }
                None => self.stage(&ws, pr_run_id, Kind::Reprove, Some(prompts::reprove(&c)), None, 0, &mut summary).await?,
            };
            if !failures(&r.report).is_empty() {
                return self.fail(pr_run_id, &format!("re-proving stage failed: {:?}", failures(&r.report)), summary).await;
            }
            let refuted = check::refuted(&r.report);
            if !refuted.is_empty() {
                match self.recheck_model(&ws, pr_run_id, &c, &refuted, &mut model_at, &mut summary).await? {
                    Recheck::Failed(why) => return self.fail(pr_run_id, &why, summary).await,
                    Recheck::Kept => {}
                    Recheck::Changed => {
                        // No session when the seeded re-proofs passed without an agent.
                        let p = match &r.session {
                            Some(_) => prompts::reprove_model_changed(&c, &refuted),
                            None => prompts::reprove(&c) + "\n" + &prompts::reprove_model_changed(&c, &refuted),
                        };
                        r = self.stage(&ws, pr_run_id, Kind::Reprove, Some(p), r.session.clone(), r.next_round, &mut summary).await?;
                    }
                }
            }
            layer1_text = Some(layer1_summary(&r.report, &locked, &v));
            // Kept for the variants of this PR (see `Seed`).
            let f = Pkg { paths: self.paths, dir: &ws.dir, pr, locked: &locked, project: &project }.proofs_file();
            if f.is_file() {
                let d = self.run_dir().join("reproofs");
                std::fs::create_dir_all(&d)?;
                std::fs::copy(&f, d.join(format!("PR{pr:02}.lean")))?;
            }
        }

        // Gate layer 4's mutants, written before any draft exists, by an agent that sees the code and model.
        if pr > 1 {
            let m = self.stage(&ws, pr_run_id, Kind::Mutants, Some(prompts::mutants(&c)), None, 0, &mut summary).await?;
            if !failures(&m.report).is_empty() {
                let f = Pkg { paths: self.paths, dir: &ws.dir, pr, locked: &locked, project: &project }.mutants_file();
                let _ = std::fs::remove_file(f);
                summary.notes.push(format!("mutants stage failed, so this PR has no mutants: {:?}", failures(&m.report)));
            }
        }

        let mut specs = self.stage(&ws, pr_run_id, Kind::Specs, Some(prompts::specs(&c, layer1_text.as_deref())), None, 0, &mut summary).await?;
        if !blocking(&specs.report).is_empty() {
            return self.fail(pr_run_id, &format!("specs stage failed: {:?}", blocking(&specs.report)), summary).await;
        }
        let ds = parse_drafts(&specs.report)?;
        summary.drafts = ds.iter().map(|d| d.name.clone()).collect();
        let replacing: Vec<(String, String)> = ds.iter().filter_map(|d| Some((d.name.clone(), d.replaces.clone()?))).collect();
        // The locked specs were re-proved already; with no new draft there is nothing to prove.
        if !summary.drafts.is_empty() {
            let mut p = prompts::proofs(&c, &summary.drafts, &replacing);
            if let Some(src) = self.cfg.seed.as_ref().and_then(|x| x.proofs.as_ref()) {
                std::fs::write(ws.dir.join("ref/earlier-proofs.lean"), src)?;
                p.push_str("\n`ref/earlier-proofs.lean` is the proofs file from an earlier run of this PR on slightly \
different code, with its own drafts. Where your drafts match, adapt those proofs instead of starting over.\n");
            }
            let proofs = self.stage(&ws, pr_run_id, Kind::Proofs, Some(p), None, 0, &mut summary).await?;

            // A draft the proofs agent proved false. The bounded check passed on it, so
            // either the run is longer than the bounded check goes, or the model allows
            // something the code can't do. The model's author decides which, once.
            let refuted: Vec<String> = check::refuted(&proofs.report).into_iter().filter(|d| summary.drafts.contains(d)).collect();
            if !refuted.is_empty() {
                match self.recheck_model(&ws, pr_run_id, &c, &refuted, &mut model_at, &mut summary).await? {
                    Recheck::Failed(why) => return self.fail(pr_run_id, &why, summary).await,
                    Recheck::Kept => {}
                    Recheck::Changed => {
                        specs = self.stage(&ws, pr_run_id, Kind::Specs, None, specs.session.clone(), specs.next_round, &mut summary).await?;
                        if !blocking(&specs.report).is_empty() {
                            return self.fail(pr_run_id, &format!("specs stage failed after the model changed: {:?}", blocking(&specs.report)), summary).await;
                        }
                        summary.drafts = parse_drafts(&specs.report)?.iter().map(|d| d.name.clone()).collect();
                        self.stage(&ws, pr_run_id, Kind::Proofs, Some(prompts::proofs_model_changed(&c, &summary.drafts, &refuted)), proofs.session.clone(), proofs.next_round, &mut summary).await?;
                    }
                }
            }
        }
        if let Some(rewrite) = self.inject {
            rewrite(&ws.dir)?;
            // Everything after this sees the proposal as rewritten.
            let wpkg = Pkg { paths: self.paths, dir: &ws.dir, pr, locked: &locked, project: &project };
            specs.report = self.check(&wpkg, Kind::Specs, pr_run_id, "specs", specs.next_round, None, &mut summary).await?;
            summary.drafts = parse_drafts(&specs.report)?.iter().map(|d| d.name.clone()).collect();
        }
        // Gate layer 1: the files of earlier PRs are locked.
        let edited = workspace::edited_earlier(&ws.dir, &gdir, pr)?;
        let drafts = parse_drafts(&specs.report)?;
        let pr_kind = if pr == 1 { "initial".to_string() } else { specs.report.iter().find_map(|l| l.strip_prefix("info kind ")).unwrap_or("feature").to_string() };
        graph::set_pr_kind(self.pool, pr_run_id, &pr_kind).await?;

        // 4. Into the graph repo; the checks that count.
        self.event(pr, "stage_started", serde_json::json!({ "stage": "admission", "round": 0 })).await;
        workspace::collect(&ws, &vis)?;
        let pkg = Pkg { paths: self.paths, dir: &gdir, pr, locked: &locked, project: &project };
        let mut model_report = self.check(&pkg, Kind::Model, pr_run_id, "admission", 0, None, &mut summary).await?;
        if grows {
            // Only additions, checked again on the graph repo's copy.
            let (fails, added) = interface::vocab_diff(&ws.dir.join("ref"), &gdir.join("interface"), &project.namespace)?;
            model_report.extend(fails);
            if !added.is_empty() {
                let names: Vec<&str> = added.iter().map(|a| a.1.as_str()).collect();
                summary.notes.push(format!("vocabulary: this PR adds {}", names.join(", ")));
                self.event(pr, "vocabulary_added", serde_json::json!({ "events": names })).await;
            }
        }
        let reprove_report = if locked.is_empty() { vec![] } else { self.check(&pkg, Kind::Reprove, pr_run_id, "admission", 0, None, &mut summary).await? };
        let specs_report = self.check(&pkg, Kind::Specs, pr_run_id, "admission", 0, None, &mut summary).await?;
        if !failures(&model_report).is_empty() || !failures(&reprove_report).is_empty() || !blocking(&specs_report).is_empty() {
            self.gate_events(pr, None, None, &[], &gate::Later::default()).await;
            self.event(pr, "stage_finished", serde_json::json!({ "stage": "admission", "ok": false })).await;
            return self.fail(pr_run_id, "the graph repo copy fails its checks", summary).await;
        }
        let proofs_report = if pkg.proofs_file().is_file() { self.check(&pkg, Kind::Proofs, pr_run_id, "admission", 0, None, &mut summary).await? } else { vec![] };
        let names: Vec<String> = drafts.iter().map(|d| d.name.clone()).collect();
        let proved = check::proved(&proofs_report, &v, &names);
        let refuted = check::refuted(&proofs_report);

        // 5. Bounded checks and kernel-replayed counterexamples for the rest.
        let mut cex_of: std::collections::HashMap<String, String> = Default::default();
        let mut bound_of: std::collections::HashMap<String, String> = Default::default();
        let k = pkg.prk();
        for (i, d) in drafts.iter().enumerate().filter(|(_, d)| !proved.contains(&d.name)) {
            if refuted.contains(&d.name) {
                cex_of.insert(d.name.clone(), format!("kernel-checked proof Graph.Proofs.{}_{v}_false", d.name));
                continue;
            }
            let lines: Vec<&String> = specs_report.iter().filter(|l| l.contains(&format!("bounded run: {} |", d.name)) || l.contains(&format!("bounded runs: {} |", d.name))).collect();
            if let Some(bad) = lines.iter().find(|l| l.starts_with("FAIL")) {
                let confirmed = self.replay_timed(&pkg, pr_run_id, &d.name, &check::draft_spec(&k, i), bad, &mut summary).await?;
                cex_of.insert(d.name.clone(), format!("{}{}", if confirmed { "kernel-checked " } else { "NOT kernel-confirmed " }, bad));
            } else {
                bound_of.insert(d.name.clone(), lines.iter().map(|l| l.split("bounded runs: ").nth(1).unwrap_or("").to_string()).collect::<Vec<_>>().join("; "));
            }
        }
        summary.proved = proved.clone();
        summary.bounded = bound_of.keys().cloned().collect();
        summary.counterexamples = cex_of.keys().cloned().collect();

        // Gate layer 1: each locked spec on the new model.
        let reproved = check::proved(&proofs_report, &v, &locked.iter().map(|l| l.name.clone()).collect::<Vec<_>>());
        let mut reproofs = vec![];
        let mut reproof_notes: std::collections::HashMap<String, String> = Default::default();
        for l in &locked {
            let result = if reproved.contains(&l.name) {
                "proved"
            } else if refuted.contains(&l.name) {
                reproof_notes.insert(l.name.clone(), format!("kernel-checked proof Graph.Proofs.{}_{v}_false", l.name));
                "counterexample"
            } else if let Some(bad) = reprove_report.iter().find(|x| x.starts_with(&format!("info a bounded run breaks locked spec: {} |", l.name))) {
                let confirmed = self.replay_timed(&pkg, pr_run_id, &l.name, &l.term(), bad, &mut summary).await?;
                reproof_notes.insert(l.name.clone(), format!("{}{}", if confirmed { "kernel-checked " } else { "NOT kernel-confirmed " }, bad));
                if confirmed { "counterexample" } else { "bounded_ok" }
            } else {
                let b: Vec<String> = reprove_report
                    .iter()
                    .filter_map(|x| x.strip_prefix(&format!("ok locked spec holds on bounded runs: {} | ", l.name)).map(str::to_string))
                    .collect();
                reproof_notes.insert(l.name.clone(), b.join("; "));
                "bounded_ok"
            };
            reproofs.push(gate::Reproof { name: l.name.clone(), level: l.level.clone(), result: result.into(), was_proved: l.was_proved });
        }
        summary.reproved = reproofs.iter().filter(|r| r.result == "proved").map(|r| r.name.clone()).collect();
        summary.locked_broken = reproofs.iter().filter(|r| r.result == "counterexample").map(|r| r.name.clone()).collect();

        // Gate layer 2: what each spec change is.
        let strengthens = check::implications(&proofs_report, "strengthens");
        let mut changes = vec![];
        for d in &drafts {
            let requirement = d.covers.iter().find(|x| x.starts_with('R')).cloned();
            let change = match &d.replaces {
                None => "add",
                Some(o) if strengthens.iter().any(|(n, old)| n == &d.name && old == o) => "strengthen",
                Some(_) => "weaken",
            };
            changes.push(gate::Change { old: d.replaces.clone(), new: Some(d.name.clone()), change: change.into(), requirement });
        }
        let removals: Vec<RemovalInfo> = specs_report.iter().find_map(|l| l.strip_prefix("info removals ")).map(serde_json::from_str).transpose()?.unwrap_or_default();
        for r in &removals {
            changes.push(gate::Change { old: Some(r.spec.clone()), new: None, change: "remove".into(), requirement: Some(r.requirement.clone()).filter(|x| !x.is_empty()) });
        }
        let model_facts: Vec<&String> = reprove_report.iter().chain(&proofs_report).collect();
        summary.wf_proved = model_facts.iter().any(|l| l.starts_with("ok wf "));
        summary.preserves = model_facts.iter().find_map(|l| l.strip_prefix("ok preserves ")).map(|x| x.to_string());
        let decision = gate::decide(&pr_kind, &reproofs, &changes, &edited, summary.wf_proved, self.cfg.gate_layers);

        // Layers 3 to 5.
        let mut later = gate::Later::default();
        let mut aligned = Aligned::default();
        if decision.blocked.is_none() {
            aligned = self.intent(&ws, pr_run_id, &drafts, &rows, &reproofs, &specs_report, &mut summary).await?;
            later.intent = aligned.findings.clone();
        }
        later.bugs = drafts.iter().filter(|d| cex_of.get(&d.name).is_some_and(|x| x.starts_with("kernel-checked"))).map(|d| d.name.clone()).collect();
        for l in &specs_report {
            if let Some(r) = l.strip_prefix("FAIL no spec rejects mutant ") {
                let parts: Vec<&str> = r.split(" | ").collect();
                let note = parts.get(2).map(|x| x.split(" on bounded runs").next().unwrap_or(x)).unwrap_or(&"");
                later.survivors.push((parts[0].trim().to_string(), note.trim_end_matches(')').to_string()));
                later.mutants += 1;
            } else if l.starts_with("ok mutant ") && l.contains("| rejected by ") {
                later.mutants += 1;
            }
        }
        for c in changes.iter().filter(|c| c.old.is_some()) {
            let old = c.old.clone().unwrap();
            let key = rows.iter().find(|r| r.name == old).map(|r| r.key.clone()).unwrap_or_else(|| format!("Graph.Specs.{old}"));
            later.dependents.push((old, graph::dependents(self.pool, &self.cfg.run, &key).await?));
        }
        let routing = gate::route(&decision, &later, self.cfg.gate_layers);
        summary.risk = routing.layer6.verdict.clone();
        summary.intent = later.intent.clone().unwrap_or_default();
        summary.survivors = later.survivors.iter().map(|(n, note)| format!("{n}: {note}")).collect();
        if decision.blocked.is_none() {
            if let Some(why) = &routing.bug {
                summary.gate = format!("bug found at layer 4: {why}");
                self.log_later(pr_run_id, &routing).await?;
                for b in &later.bugs {
                    graph::add_finding_text(self.pool, pr_run_id, &format!("{b}: {}", cex_of.get(b).cloned().unwrap_or_default())).await?;
                }
                graph::add_gate_attempt(self.pool, pr_run_id, 1, "bug_found", Some((4, gate::LAYER_NAMES[3])), why).await?;
                graph::set_pr_state(self.pool, pr_run_id, "closed").await?;
                graph::set_pr_status(self.pool, pr_run_id, "failed", None).await?;
                self.gate_events(pr, Some(&decision), Some(&routing), &changes, &later).await;
                self.event(pr, "stage_finished", serde_json::json!({ "stage": "admission", "ok": false })).await;
                summary.notes.push(format!("gate found a bug in the code at layer 4: {why}"));
                self.discard_graph_changes()?;
                return Ok(summary);
            }
        }
        summary.gate = decision.blocked.as_ref().map(|(l, why)| format!("blocked at layer {l}: {why}")).unwrap_or_else(|| "passed".into());
        if let Some((layer, why)) = &decision.blocked {
            graph::add_gate_log(self.pool, pr_run_id, None, 1, self.cfg.gate_layers[0], &decision.layer1.verdict, &serde_json::json!({ "reason": decision.layer1.reason, "reproofs": reproofs })).await?;
            for l in locked.iter().filter(|l| summary.locked_broken.contains(&l.name)) {
                let key = rows.iter().find(|r| r.name == l.name).map(|r| r.key.clone()).unwrap_or_default();
                graph::add_finding(self.pool, &self.cfg.run, pr_run_id, &key, reproof_notes.get(&l.name).map(String::as_str).unwrap_or("")).await?;
            }
            graph::add_gate_attempt(self.pool, pr_run_id, 1, "blocked", Some((*layer, gate::LAYER_NAMES[*layer as usize - 1])), why).await?;
            graph::set_pr_state(self.pool, pr_run_id, "closed").await?;
            graph::set_pr_status(self.pool, pr_run_id, "failed", None).await?;
            self.gate_events(pr, Some(&decision), None, &changes, &later).await;
            self.event(pr, "stage_finished", serde_json::json!({ "stage": "admission", "ok": false })).await;
            summary.notes.push(format!("gate blocked the PR at layer {layer}: {why}"));
            self.discard_graph_changes()?;
            return Ok(summary);
        }

        // 6. Admit.
        self.admit(&pkg, pr_run_id, &tag, &drafts, &proved, &bound_of, &cex_of, &proofs_report, &specs_report, &model_report).await?;
        self.admit_gate(&pkg, pr_run_id, &rows, &reproofs, &reproof_notes, &changes, &decision, &routing).await?;
        self.admit_model_facts(&pkg, pr_run_id, &summary).await?;
        // Each example as data, for the export. Not a check: a failure here only loses the list.
        match examples::dump(self.paths, &gdir, pr) {
            Ok(ds) => {
                for d in &ds {
                    if let Err(e) = graph::add_example(self.pool, &self.cfg.run, pr_run_id, d).await {
                        summary.notes.push(format!("example of {} not kept: {e:#}", d.spec));
                    }
                }
            }
            Err(e) => summary.notes.push(format!("examples not kept: {e:#}")),
        }
        self.ask_sign_off(pr, pr_run_id, &ws.dir, &locked, &decision, &later, &reproof_notes, &summary).await?;
        for d in &drafts {
            let mut extra = vec![];
            if let Some(t) = aligned.translations.get(&d.name) {
                extra.push(Check { kind: "info".into(), text: format!("Back-translation (by a reader who never saw the ticket): {t}") });
            }
            for f in aligned.findings.iter().flatten().filter(|f| f.starts_with(&format!("{}:", d.name))) {
                extra.push(Check { kind: "failed".into(), text: format!("Intent check: {f}") });
            }
            if aligned.checked && !extra.iter().any(|c| c.kind == "failed") {
                extra.push(Check { kind: "ok".into(), text: fvs_store::results::INTENT_OK.into() });
            }
            graph::add_node_checks(self.pool, &self.cfg.run, &format!("Graph.Specs.{}", d.name), &extra).await?;
        }
        git(&gdir, &["add", "-A"])?;
        git(&gdir, &["-c", "user.name=fvs", "-c", "user.email=fvs@localhost", "commit", "-q", "-m", &format!("PR {pr} ({})", variant.as_str())])?;
        git(&gdir, &["tag", "-f", &format!("pr-{pr:02}")])?;
        let head = git(&gdir, &["rev-parse", "--short", "HEAD"])?;
        graph::set_pr_status(self.pool, pr_run_id, "admitted", Some(head.trim())).await?;
        self.gate_events(pr, Some(&decision), Some(&routing), &changes, &later).await;
        self.event(pr, "stage_finished", serde_json::json!({ "stage": "admission", "ok": true })).await;
        self.event(pr, "graph_changed", serde_json::json!({ "reason": "admitted" })).await;
        Ok(summary)
    }

    /// The sign-off questions about the PR as a whole: each locked spec that lost
    /// its proof, and the mutants no spec rejects (when their layer is on).
    #[allow(clippy::too_many_arguments)]
    async fn ask_sign_off(
        &self,
        pr: u32,
        pr_run_id: i64,
        ws: &Path,
        locked: &[check::Locked],
        decision: &gate::Decision,
        later: &gate::Later,
        notes: &std::collections::HashMap<String, String>,
        summary: &PrSummary,
    ) -> Result<()> {
        let said = summary.notes.iter().find_map(|n| n.strip_prefix("reprove: ")).unwrap_or("(no reply recorded)");
        let k = format!("PR{pr:02}");
        let reasons = check::left_out(&std::fs::read_to_string(ws.join(format!("Graph/Proofs/{k}.lean"))).unwrap_or_default());
        if self.cfg.gate_layers[0] {
            for name in &decision.lost_proofs {
                let from = locked.iter().find(|l| &l.name == name).map(|l| l.pr).unwrap_or(0);
                let bounds = notes.get(name).cloned().unwrap_or_default();
                let q = format!(
                    "{name} (locked, PR {from}) was proved on V{}. On V{pr} it has no proof, only small-run checks. Approve keeping it unproved?",
                    pr - 1
                );
                let why = reasons.get(name).map(String::as_str).unwrap_or("(none written)");
                let details = format!(
                    "The re-prove agent's written reason for leaving it out: {why}\n\nSmall-run checks on V{pr}: {bounds}\n\nThe re-prove agent's reply: {said}"
                );
                graph::add_gate_question(self.pool, pr_run_id, "lost_proof", name, &q, &details).await?;
            }
        }
        if self.cfg.gate_layers[3] && !later.survivors.is_empty() {
            let names: Vec<&str> = later.survivors.iter().map(|(n, _)| n.as_str()).collect();
            let q = format!(
                "{} of the {} mutants of V{pr} pass every spec, so the specs would not catch these bugs. Approve the specs as they are?",
                later.survivors.len(),
                later.mutants
            );
            let details: String = later.survivors.iter().map(|(n, note)| format!("- {n}: {note}\n")).collect();
            graph::add_gate_question(self.pool, pr_run_id, "surviving_mutants", &names.join(", "), &q, &details).await?;
        }
        Ok(())
    }

    /// One agent call with no check tool and no feedback rounds, in its own
    /// folder (gate layer 3's back-translation and checklist).
    async fn ask(&self, pr: u32, pr_run_id: i64, dir: &Path, name: &str, prompt: String, summary: &mut PrSummary) -> Result<AgentOut> {
        let log = self.run_dir().join(format!("logs/pr{pr:02}/{name}-0.jsonl"));
        let req = AgentReq {
            workspace: dir.to_path_buf(),
            prompt,
            model: self.cfg.model.clone(),
            resume: None,
            add_dirs: vec![],
            allowed_commands: vec![],
            denied_commands: vec![],
            sandbox: None,
            env: vec![],
            max_usd: self.cfg.max_usd_per_call,
            timeout: self.cfg.call_timeout,
            repeat: self.cfg.repeat,
            log_path: log.clone(),
            key_alias: self.cfg.key_alias.clone(),
        };
        self.event(pr, "stage_started", serde_json::json!({ "stage": name, "round": 0 })).await;
        let follower = if self.runner.is_cached(&req)? {
            None
        } else {
            let _ = std::fs::remove_file(&log);
            Some(live::Follower::start(self.pool.clone(), self.cfg.run.clone(), pr, name.to_string(), 0, log.clone()))
        };
        let started_at = fvs_store::iso(std::time::SystemTime::now());
        let (runner, call) = (self.runner.clone(), req.clone());
        let result = tokio::task::spawn_blocking(move || runner.run(&call)).await?;
        if let Some(f) = follower {
            f.finish().await;
        }
        let out = result?;
        self.event(pr, "agent_call_finished", serde_json::json!({
            "stage": name, "round": 0, "seconds": out.cost.wall_seconds,
            "usd": if out.cache_hit { 0.0 } else { out.cost.usd }, "cacheHit": out.cache_hit,
        })).await;
        self.log_call(pr_run_id, name, &out, &log, started_at).await?;
        summary.calls += 1;
        summary.agent_seconds += out.cost.wall_seconds;
        if !out.cache_hit {
            summary.usd += out.cost.usd;
        }
        if !out.audit.clean() {
            summary.notes.push(format!("{name}: audit {:?}", out.audit));
        }
        self.event(pr, "stage_finished", serde_json::json!({ "stage": name, "ok": out.ok })).await;
        Ok(out)
    }

    /// Gate layer 3: back-translate the new drafts without the ticket, then
    /// check the ticket's requirements against them and the locked specs.
    /// A step that doesn't finish is itself a finding.
    #[allow(clippy::too_many_arguments)]
    async fn intent(
        &self,
        ws: &workspace::Workspace,
        pr_run_id: i64,
        drafts: &[DraftInfo],
        rows: &[graph::LockedSpec],
        reproofs: &[gate::Reproof],
        specs_report: &[String],
        summary: &mut PrSummary,
    ) -> Result<Aligned> {
        let base = ws.dir.with_file_name(format!("pr{:02}-intent", ws.pr));
        let names: Vec<String> = drafts.iter().map(|d| d.name.clone()).collect();
        let mut out = Aligned::default();
        if !names.is_empty() {
            let dir = base.join("translate");
            intent::prepare_translate(&ws.dir, &dir)?;
            let res = self.ask(ws.pr, pr_run_id, &dir, "translate", prompts::translate(&names, &ws.project), summary).await;
            match res.and_then(|_| intent::read_translations(&dir)) {
                Ok(t) => out.translations = t,
                Err(e) => {
                    out.findings = Some(vec![format!("The back-translation did not finish: {e:#}")]);
                    return Ok(out);
                }
            }
        }
        let jd: Vec<intent::JudgeDraft> = drafts
            .iter()
            .map(|d| intent::JudgeDraft {
                name: &d.name,
                level: &d.level,
                covers: &d.covers,
                doc: &d.doc,
                replaces: d.replaces.as_deref(),
                back_translation: out.translations.get(&d.name).map(String::as_str).unwrap_or("(none)"),
            })
            .collect();
        let jl: Vec<intent::JudgeLocked> = rows
            .iter()
            .map(|r| intent::JudgeLocked {
                name: &r.name,
                pr: r.pr,
                level: &r.level,
                doc: &r.doc,
                on_new_model: reproofs.iter().find(|x| x.name == r.name).map(|x| x.result.as_str()).unwrap_or("not checked"),
            })
            .collect();
        let removals: serde_json::Value = specs_report.iter().find_map(|l| l.strip_prefix("info removals ")).and_then(|x| serde_json::from_str(x).ok()).unwrap_or(serde_json::json!([]));
        let dir = base.join("judge");
        intent::prepare_judge(&dir, &std::fs::read_to_string(ws.dir.join("ticket.md"))?, &jd, &jl, &removals)?;
        let res = self.ask(ws.pr, pr_run_id, &dir, "checklist", prompts::judge(ws.pr, &ws.project), summary).await;
        out.findings = Some(match res.and_then(|_| intent::read_alignment(&dir)) {
            Ok(a) => {
                out.checked = true;
                intent::findings(&a, &names)
            }
            Err(e) => vec![format!("The requirement checklist did not finish: {e:#}")],
        });
        Ok(out)
    }

    /// Specs proved false on the model (`<name>_V<k>_false` in the proofs file):
    /// the model agent gets the runs once, to say whether the model is wrong.
    async fn recheck_model(
        &self,
        ws: &workspace::Workspace,
        pr_run_id: i64,
        c: &prompts::Ctx<'_>,
        refuted: &[String],
        model_at: &mut (Option<String>, u32),
        summary: &mut PrSummary,
    ) -> Result<Recheck> {
        let wpkg = Pkg { paths: self.paths, dir: &ws.dir, pr: ws.pr, locked: &ws.locked, project: &ws.project };
        let before = std::fs::read_to_string(wpkg.model_file())?;
        let src = std::fs::read_to_string(wpkg.proofs_file())?;
        let v = wpkg.v();
        let shown: Vec<String> = refuted.iter().filter_map(|d| extract_decl(&src, &format!("theorem {d}_{v}_false"))).collect();
        self.event(ws.pr, "model_refuted", serde_json::json!({ "drafts": refuted })).await;
        let fixed = self.stage(ws, pr_run_id, Kind::Model, Some(prompts::model_refuted(c, &shown)), model_at.0.clone(), model_at.1, summary).await?;
        *model_at = (fixed.session.clone(), fixed.next_round);
        if !failures(&fixed.report).is_empty() {
            return Ok(Recheck::Failed(format!("model stage failed after a refutation: {:?}", failures(&fixed.report))));
        }
        if std::fs::read_to_string(wpkg.model_file())? == before {
            summary.notes.push(format!("the model agent kept the model, so the refutations of {refuted:?} stand"));
            Ok(Recheck::Kept)
        } else {
            summary.notes.push(format!("the model agent changed the model after {refuted:?} were proved false"));
            Ok(Recheck::Changed)
        }
    }

    /// `replay`, timed and logged.
    async fn replay_timed(&self, pkg: &Pkg<'_>, pr_run_id: i64, name: &str, term: &str, line: &str, summary: &mut PrSummary) -> Result<bool> {
        let (t0, started_at) = (std::time::Instant::now(), fvs_store::iso(std::time::SystemTime::now()));
        let confirmed = self.replay(pkg, name, term, line)?;
        let secs = t0.elapsed().as_secs_f64();
        summary.check_seconds += secs;
        graph::add_lean_call(self.pool, &self.cfg.run, pr_run_id, "admission", "replay", secs, confirmed, None, Some(&started_at)).await?;
        Ok(confirmed)
    }

    /// The gate's part of admission: each locked spec's result on the new
    /// model, the spec changes, and every layer's verdict.
    #[allow(clippy::too_many_arguments)]
    async fn admit_gate(
        &self,
        pkg: &Pkg<'_>,
        pr_run_id: i64,
        rows: &[graph::LockedSpec],
        reproofs: &[gate::Reproof],
        notes: &std::collections::HashMap<String, String>,
        changes: &[gate::Change],
        d: &gate::Decision,
        routing: &gate::Routing,
    ) -> Result<()> {
        let (run, pool) = (&self.cfg.run, self.pool);
        let model_key = format!("Graph.{}.model", pkg.v());
        let key_of = |name: &str| -> String {
            rows.iter().find(|r| r.name == name).map(|r| r.key.clone()).unwrap_or_else(|| format!("Graph.Specs.{name}"))
        };
        for r in reproofs {
            let key = key_of(&r.name);
            let note = notes.get(&r.name).cloned();
            graph::add_proof(pool, run, pr_run_id, &ProofRecord {
                spec: key.clone(),
                model: model_key.clone(),
                result: r.result.clone(),
                bound: (r.result == "bounded_ok").then(|| note.clone().filter(|b| !b.is_empty()).unwrap_or_else(|| "see checks".into())),
                trace: (r.result == "counterexample").then(|| note.clone().unwrap_or_default()),
                lean_seconds: None,
            })
            .await?;
            // A re-proof is proof history, not an edge: an edge from this PR's model
            // to an earlier spec would make the earlier node depend on a later one.
            if r.result != "counterexample" {
                graph::add_reuse(pool, run, pr_run_id, &key).await?;
            }
        }
        let on = self.cfg.gate_layers;
        graph::add_gate_log(pool, pr_run_id, None, 1, on[0], &d.layer1.verdict, &serde_json::json!({ "reason": d.layer1.reason, "reproofs": reproofs })).await?;
        for (c, verdict) in changes.iter().zip(&d.layer2) {
            let new = c.new.as_ref().map(|n| format!("Graph.Specs.{n}"));
            let old = c.old.as_ref().map(|o| key_of(o));
            let id = graph::add_spec_change(pool, run, pr_run_id, old.as_deref(), new.as_deref(), &c.change, c.old.is_some(), c.requirement.as_deref()).await?;
            graph::add_gate_log(pool, pr_run_id, Some(id), 2, on[1], &verdict.verdict, &serde_json::json!({ "reason": verdict.reason })).await?;
        }
        self.log_later(pr_run_id, routing).await?;
        let declared: Vec<&gate::Verdict> = d.layer2.iter().filter(|x| x.verdict == "flag" && x.reason.contains("sign-off")).collect();
        let reason = std::iter::once(format!("Layer 1: {}", d.layer1.reason))
            .chain(d.layer2.iter().map(|x| format!("Layer 2: {}", x.reason)))
            .chain([(3, &routing.layer3), (4, &routing.layer4), (5, &routing.layer5)].into_iter().map(|(i, x)| format!("Layer {i}: {}", x.reason)))
            .chain(std::iter::once(format!("Layer 6: {} review. {}", routing.layer6.verdict, routing.layer6.reason)))
            .collect::<Vec<_>>()
            .join(" ");
        graph::add_gate_attempt(pool, pr_run_id, 1, "passed", None, &reason).await?;
        graph::set_pr_risk(pool, pr_run_id, &routing.layer6.verdict).await?;
        let mut review = format!("{} Review level: {}.", graph::pr_review_summary(pool, pr_run_id).await?, routing.layer6.verdict);
        if !declared.is_empty() {
            review.push_str(&format!(" {} declared spec change{} need{} sign-off.", declared.len(), if declared.len() == 1 { "" } else { "s" }, if declared.len() == 1 { "s" } else { "" }));
        }
        graph::set_pr_review(pool, pr_run_id, None, &review, graph::pr_review_lines(pool, pr_run_id).await?).await?;
        Ok(())
    }

    /// Gate log rows for layers 3 to 6. Layer 6's verdict is `pass` for a light
    /// review and `flag` otherwise; the level itself is in its details.
    async fn log_later(&self, pr_run_id: i64, r: &gate::Routing) -> Result<()> {
        let on = self.cfg.gate_layers;
        for (i, x) in [(3, &r.layer3), (4, &r.layer4), (5, &r.layer5)] {
            graph::add_gate_log(self.pool, pr_run_id, None, i, on[i as usize - 1], &x.verdict, &serde_json::json!({ "reason": x.reason })).await?;
        }
        let v6 = if r.layer6.verdict == "light" { "pass" } else { "flag" };
        graph::add_gate_log(self.pool, pr_run_id, None, 6, on[5], v6, &serde_json::json!({ "risk": r.layer6.verdict, "reason": r.layer6.reason })).await?;
        Ok(())
    }

    /// The facts about the new model itself: whether every run is proved
    /// well-formed (a check on the model node), and the preservation lemma (a
    /// lemma node the two models are used to prove).
    async fn admit_model_facts(&self, pkg: &Pkg<'_>, pr_run_id: i64, summary: &PrSummary) -> Result<()> {
        let (v, k) = (pkg.v(), pkg.prk());
        let model_key = format!("Graph.{v}.model");
        let wf = if summary.wf_proved {
            Check { kind: "ok".into(), text: format!("Every run is well-formed (Graph.Proofs.wf_{v}).") }
        } else {
            Check { kind: "info".into(), text: "Well-formed on small runs only; not proved for every run.".into() }
        };
        graph::add_node_checks(self.pool, &self.cfg.run, &model_key, &[wf]).await?;
        if let Some(p) = &summary.preserves {
            let key = format!("Graph.Proofs.preserves_{v}");
            let prev = format!("Graph.V{}.model", pkg.pr - 1);
            let mut n = NewNode::new(
                &key,
                graph::Kind::Lemma,
                &format!("Fvs.Model.RefinesOn Graph.{v}.model Graph.V{}.model Graph.Proofs.{k}.oldSetting", pkg.pr - 1),
            );
            n.label = format!("{v} behaves like V{}", pkg.pr - 1);
            n.lean_name = Some(key.clone());
            n.file = Some(format!("Graph/Proofs/{k}.lean"));
            n.doc = format!("Where `oldSetting` holds, every run of {v} is a run of V{}: {p}", pkg.pr - 1);
            n.preservation = true;
            n.checks = vec![Check { kind: "ok".into(), text: "Proved; depends only on Lean's standard axioms.".into() }];
            n.status = Status::Proved;
            n.evidence = Some("proof".into());
            n.introduced_pr = Some(pkg.pr);
            n.pr_run_id = Some(pr_run_id);
            graph::add_node(self.pool, &self.cfg.run, &n).await?;
            graph::add_edge(self.pool, &self.cfg.run, &prev, &key, EdgeKind::Proves).await?;
            graph::add_edge(self.pool, &self.cfg.run, &model_key, &key, EdgeKind::Proves).await?;
        }
        Ok(())
    }

    async fn fail(&self, pr_run_id: i64, why: &str, mut summary: PrSummary) -> Result<PrSummary> {
        // Not a gate layer (M2 has none): the engine's own checks failed.
        graph::add_gate_attempt(self.pool, pr_run_id, 1, "blocked", Some((1, "engine checks")), why).await?;
        graph::set_pr_state(self.pool, pr_run_id, "closed").await?;
        graph::set_pr_status(self.pool, pr_run_id, "failed", None).await?;
        summary.notes.push(why.to_string());
        self.discard_graph_changes()?;
        Ok(summary)
    }

    /// A PR that isn't admitted leaves nothing in the graph repo, so a re-run starts from the last admitted PR.
    /// Its files stay in the workspace for inspection.
    fn discard_graph_changes(&self) -> Result<()> {
        let gdir = self.run_dir().join("graph");
        if gdir.join(".git").is_dir() {
            if git(&gdir, &["rev-parse", "-q", "--verify", "HEAD"]).is_ok() {
                git(&gdir, &["checkout", "-q", "--", "."])?;
            }
            git(&gdir, &["clean", "-fdq"])?;
        }
        Ok(())
    }

    /// Replay a bounded counterexample in the kernel (`Witness.refutes ... (by decide)`).
    fn replay(&self, pkg: &Pkg, name: &str, term: &str, line: &str) -> Result<bool> {
        let re = regex::Regex::new(r"\| (\{.*?\}) \| cex \(some (\[.*?\])\) \|").unwrap();
        let Some(c) = re.captures(line) else { return Ok(false) };
        let (v, k) = (pkg.v(), pkg.prk());
        let src = format!(
            "import Graph.Specs.{k}\nimport Graph.{v}\nset_option maxRecDepth 100000\nset_option maxHeartbeats 4000000\n\
example : ¬ Graph.{v}.model.Satisfies {spec} :=\n  Fvs.Witness.refutes _ _ ({cfg} : Graph.{v}.Config) {steps} (by decide)\n",
            spec = term,
            cfg = &c[1],
            steps = &c[2],
        );
        let (ok, text) = pkg.eval(&format!("Cex_{name}"), &src, Duration::from_secs(900))?;
        Ok(ok && !text.contains("error"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn admit(
        &self,
        pkg: &Pkg<'_>,
        pr_run_id: i64,
        tag: &str,
        drafts: &[DraftInfo],
        proved: &[String],
        bound_of: &std::collections::HashMap<String, String>,
        cex_of: &std::collections::HashMap<String, String>,
        proofs_report: &[String],
        specs_report: &[String],
        model_report: &[String],
    ) -> Result<()> {
        let (run, pool, pr) = (&self.cfg.run, self.pool, pkg.pr);
        let (v, k) = (pkg.v(), pkg.prk());
        let model_src = std::fs::read_to_string(pkg.model_file())?;
        let specs_src = std::fs::read_to_string(pkg.specs_file())?;
        let meta: MetaInfo = model_report
            .iter()
            .find_map(|l| l.strip_prefix("info modelMeta "))
            .map(serde_json::from_str)
            .transpose()?
            .context("no modelMeta in the model report")?;

        // Model and its observation function
        let model_key = format!("Graph.{v}.model");
        let mut m = NewNode::new(&model_key, graph::Kind::Model, &[extract_decl(&model_src, "structure State"), extract_decl(&model_src, "inductive Step")].into_iter().flatten().collect::<Vec<_>>().join("\n\n"));
        m.label = format!("Model v{pr}");
        m.doc = extract_doc(&model_src).unwrap_or_else(|| format!("Model of {} at {}.", meta.files.join(", "), meta.commit));
        m.status = Status::Proved;
        m.introduced_pr = Some(pr);
        m.pr_run_id = Some(pr_run_id);
        m.lean_name = Some(model_key.clone());
        m.file = Some(format!("Graph/{v}.lean"));
        m.checks = vec![Check { kind: "ok".into(), text: "type-checks".into() }];
        m.checks.extend(model_report.iter().filter(|l| l.starts_with("ok WF")).map(|l| Check { kind: "ok".into(), text: l.trim_start_matches("ok ").into() }));
        m.checks.push(Check { kind: "info".into(), text: format!("Describes {} at {}. Not proven to match the code.", meta.files.join(", "), meta.commit) });
        graph::add_node(pool, run, &m).await?;
        for f in &meta.files {
            graph::add_model_source(pool, run, &model_key, f, tag, &meta.steps.to_string()).await?;
        }
        for a in &meta.assumptions {
            // An assumption id the model names but the graph doesn't have is an error in the model's meta.
            graph::add_edge(pool, run, a, &model_key, EdgeKind::Assumes).await.with_context(|| format!("modelMeta names assumption {a}"))?;
            graph::add_reuse(pool, run, pr_run_id, a).await?;
        }
        let obs_key = format!("Graph.{v}.obs");
        let mut o = NewNode::new(&obs_key, graph::Kind::Observation, &between(&model_src, "-- @obs begin", "-- @obs end").unwrap_or_default());
        o.label = format!("Observation v{pr}");
        o.doc = format!("Which events each step of model v{pr} emits.");
        o.status = Status::Draft;
        o.introduced_pr = Some(pr);
        o.pr_run_id = Some(pr_run_id);
        o.checks = vec![Check { kind: "pending".into(), text: "Waiting for a person's audit.".into() }];
        graph::add_node(pool, run, &o).await?;
        graph::add_edge(pool, run, &model_key, &obs_key, EdgeKind::Observes).await?;

        // Specs
        let mut lines_shown = 0usize;
        for d in drafts {
            let key = format!("Graph.Specs.{}", d.name);
            let stmt = extract_decl(&specs_src, &format!("def {} ", d.name)).unwrap_or_default();
            lines_shown += stmt.lines().count();
            let mut s = NewNode::new(&key, graph::Kind::Spec, &stmt);
            s.label = d.name.clone();
            s.level = Some(d.level.clone());
            s.doc = d.doc.clone();
            s.introduced_pr = Some(pr);
            s.pr_run_id = Some(pr_run_id);
            s.lean_name = Some(key.clone());
            s.file = Some(format!("Graph/Specs/{k}.lean"));
            let examples = specs_report.iter().filter(|l| l.starts_with(&format!("ok example {} [", d.name))).count();
            s.checks = vec![Check { kind: "info".into(), text: format!("Covers {}.", d.covers.join(", ")) }];
            s.checks.push(Check { kind: "ok".into(), text: format!("{examples} examples behave as expected.") });
            let (status, result, bound) = if proved.contains(&d.name) {
                let l = proofs_report.iter().find(|l| l.contains(&format!("'Graph.Proofs.{}_{v}'", d.name))).cloned().unwrap_or_default();
                s.checks.push(Check { kind: "ok".into(), text: l.trim_start_matches("ok ").into() });
                s.evidence = Some("proof".into());
                (Status::Proved, "proved", None)
            } else if let Some(c) = cex_of.get(&d.name) {
                s.checks.push(Check { kind: "failed".into(), text: c.clone() });
                s.blocked_reason = Some("The model breaks it on a bounded run (code bug or spec too strong; decided at review).".into());
                s.evidence = Some("none".into());
                (Status::Rejected, "counterexample", None)
            } else {
                let b = bound_of.get(&d.name).cloned().unwrap_or_default();
                s.checks.push(Check { kind: "info".into(), text: format!("Bounded check only, not proved: {b}") });
                s.evidence = Some("bounded".into());
                (Status::Bounded, "bounded_ok", Some(b))
            };
            s.status = status;
            graph::add_node(pool, run, &s).await?;
            if status != Status::Rejected {
                graph::add_edge(pool, run, &model_key, &key, EdgeKind::Proves).await?;
                graph::add_edge(pool, run, &obs_key, &key, EdgeKind::Proves).await?;
            }
            graph::add_proof(pool, run, pr_run_id, &ProofRecord {
                spec: key.clone(),
                model: model_key.clone(),
                result: result.into(),
                bound: bound.filter(|b| !b.is_empty()).or_else(|| (result == "bounded_ok").then(|| "see checks".to_string())),
                trace: cex_of.get(&d.name).cloned(),
                lean_seconds: None,
            })
            .await?;
            if let Some(c) = cex_of.get(&d.name) {
                graph::add_finding(pool, run, pr_run_id, &key, c).await?;
            }
        }
        let waiting = drafts.iter().filter(|d| !cex_of.contains_key(&d.name)).count();
        graph::set_pr_review(pool, pr_run_id, None, &format!("{waiting} new specs and the observation function wait for review."), lines_shown as u32).await?;
        graph::set_pr_state(pool, pr_run_id, "merged").await?;
        Ok(())
    }
}

/// What the model says about itself: the doc comment on `def model`, or else
/// the first paragraph of the module doc that isn't a heading.
fn extract_doc(src: &str) -> Option<String> {
    let one_line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(d) = extract_decl(src, "def model ") {
        if let Some(doc) = between(&d, "/--", "-/") {
            return Some(one_line(&doc));
        }
    }
    let i = src.find("/-!")? + 3;
    let j = src[i..].find("-/")? + i;
    let para = src[i..j].split("\n\n").map(str::trim).find(|p| !p.is_empty() && !p.starts_with('#'))?;
    Some(one_line(para))
}

/// For the drafting agent: what re-proving the locked specs on the new model found.
fn layer1_summary(report: &[String], locked: &[check::Locked], v: &str) -> String {
    let proved = check::proved(report, v, &locked.iter().map(|l| l.name.clone()).collect::<Vec<_>>());
    let refuted = check::refuted(report);
    locked
        .iter()
        .map(|l| {
            let what = if proved.contains(&l.name) {
                format!("proved on {v}")
            } else if refuted.contains(&l.name) {
                format!("proved false on {v} (`Graph.Proofs.{}_{v}_false`)", l.name)
            } else if let Some(b) = report.iter().find_map(|x| x.strip_prefix(&format!("info a bounded run breaks locked spec: {} | ", l.name))) {
                format!("a bounded run of {v} breaks it: {b}")
            } else {
                format!("not proved on {v}; it holds on the bounded runs")
            };
            format!("- `{}` ({}): {what}\n", l.name, l.level)
        })
        .collect()
}

fn parse_drafts(report: &[String]) -> Result<Vec<DraftInfo>> {
    let line = report.iter().find_map(|l| l.strip_prefix("info drafts ")).context("no drafts in the specs report")?;
    Ok(serde_json::from_str(line)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tickets() {
        let t = parse_ticket(include_str!("../../../../toolq-bench/tickets/pr01.md"));
        assert_eq!(t.title, "Add a task queue for tool calls");
        assert_eq!(t.requirements.len(), 4);
        assert_eq!(t.requirements[0].0, "R1");
        assert!(t.description.starts_with("Our agent currently calls tools inline"));
    }

    #[test]
    fn model_doc_prefers_the_model() {
        let src = "/-!\n# Title\n\nOne worker and callers.\n-/\n/-- run bounds -/\nstructure Config where\n  n : Nat\n";
        assert_eq!(extract_doc(src).unwrap(), "One worker and callers.");
        let src2 = format!("{src}\n/-- The queue at PR 1. -/\ndef model : M where\n");
        assert_eq!(extract_doc(&src2).unwrap(), "The queue at PR 1.");
    }

    #[test]
    fn extracts_declarations() {
        let src = "namespace X\n\n/-- Doc of a. -/\ndef a : Nat :=\n  1\n\ndef b := 2\n";
        assert_eq!(extract_decl(src, "def a").unwrap(), "/-- Doc of a. -/\ndef a : Nat :=\n  1");
    }
}
