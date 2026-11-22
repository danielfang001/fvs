//! Drafting a project's interface (`fvs init`) and checking it.
//!
//! An agent drafts the files; mechanical checks decide whether they are
//! trusted. No person reviews them. The agent's folder:
//!
//! ```text
//! ws/code/            the code
//! ws/ref/             the Fvs library, INTERFACE.md (the playbook), CONVENTIONS.md,
//!                     Mailbox.lean, and example/ (toolq's interface, a worked example)
//! ws/interface/       what the agent writes: project.yaml, <Ns>/Events.lean, <Ns>/WF.lean,
//!                     assumptions.yaml
//! ws/Graph/V0.lean    a model of the code, written to test the interface
//! ```

use crate::check::{self, failures, tail, Pkg, BUDGET, DEPTH};
use anyhow::{bail, Context, Result};
use fvs_core::{Cost, Paths, Project};
use fvs_lean::hygiene;
use fvs_llm::{AgentReq, Runner};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Constructor names of `inductive <ty> where` in `src`, each with whether it
/// has a doc comment (`/-- ... -/` just above it).
pub fn constructors(src: &str, ty: &str) -> Vec<(String, bool)> {
    let lines: Vec<&str> = src.lines().collect();
    let Some(start) = lines.iter().position(|l| l.trim_start().starts_with(&format!("inductive {ty} where"))) else {
        return vec![];
    };
    let mut out = vec![];
    for i in start + 1..lines.len() {
        let t = lines[i].trim_start();
        if t.starts_with("deriving") || t.starts_with("inductive ") || t.starts_with("def ") || t.starts_with("abbrev ") || t.starts_with("end ") {
            break;
        }
        let Some(rest) = t.strip_prefix("| ") else { continue };
        let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '\'').collect();
        if name.is_empty() {
            continue;
        }
        // The nearest non-blank line above, without a trailing `-- ...` comment.
        let above = (start + 1..i).rev().map(|j| lines[j]).find(|l| !l.trim().is_empty()).unwrap_or("");
        let above = above.split("  --").next().unwrap_or(above).trim_end();
        let inline = t.contains("/--");
        out.push((name, above.ends_with("-/") || inline));
    }
    out
}

/// The text of every `/-! ... -/` module doc in `src`.
fn module_docs(src: &str) -> String {
    let mut out = String::new();
    let mut rest = src;
    while let Some(i) = rest.find("/-!") {
        let after = &rest[i + 3..];
        let end = after.find("-/").unwrap_or(after.len());
        out.push_str(&after[..end]);
        out.push('\n');
        rest = &after[end..];
    }
    out
}

/// Every check on an init workspace. Lines start with `ok`, `FAIL` or `info`.
pub fn check(paths: &Paths, ws: &Path) -> Result<Vec<String>> {
    let mut out = vec![];
    let idir = ws.join("interface");
    let project = match Project::read(&idir) {
        Ok(p) => p,
        Err(e) => return Ok(vec![format!("FAIL interface/project.yaml: {e:#}")]),
    };
    let ns = project.namespace.clone();
    for f in ["Events.lean", "WF.lean"] {
        if !idir.join(&ns).join(f).is_file() {
            out.push(format!("FAIL missing interface/{ns}/{f}"));
        }
    }
    if !ws.join("Graph/V0.lean").is_file() {
        out.push("FAIL missing Graph/V0.lean (a model of the code in code/, following ref/CONVENTIONS.md)".into());
    }
    if !out.is_empty() {
        return Ok(out);
    }
    // assumptions.yaml: a list of entries with an id and a rule.
    match std::fs::read_to_string(idir.join("assumptions.yaml")) {
        Err(_) => out.push("FAIL missing interface/assumptions.yaml".into()),
        Ok(t) => match serde_yaml::from_str::<Vec<serde_yaml::Value>>(&t) {
            Ok(list) if !list.is_empty() && list.iter().all(|a| a["id"].as_str().is_some() && a["rule"].as_str().is_some()) => {
                out.push(format!("ok assumptions.yaml has {} entries", list.len()))
            }
            Ok(_) => out.push("FAIL assumptions.yaml must be a non-empty list of entries, each with `id` and `rule`".into()),
            Err(e) => out.push(format!("FAIL assumptions.yaml does not parse: {e}")),
        },
    }
    // Text rules: the same as for graph files; the interface may import only Fvs and itself.
    let imports = project.imports();
    let imports: Vec<&str> = imports.iter().map(String::as_str).collect();
    for f in ["Events.lean", "WF.lean"] {
        for problem in hygiene::check_text(&std::fs::read_to_string(idir.join(&ns).join(f))?, &imports[..2]) {
            out.push(format!("FAIL interface/{ns}/{f}: {problem}"));
        }
    }
    let events = std::fs::read_to_string(idir.join(&ns).join("Events.lean"))?;
    let doc = module_docs(&events);
    let mut ctors: Vec<(String, String)> = vec![]; // (repr prefix, name)
    for (ty, wrap) in [("Ext", "ext"), ("Impl", "impl")] {
        let cs = constructors(&events, ty);
        if cs.is_empty() && ty == "Ext" {
            out.push(format!("FAIL interface/{ns}/Events.lean: no `inductive Ext where` with constructors"));
        }
        for (name, has_doc) in cs {
            let named = doc.contains(&format!("`{name} ")) || doc.contains(&format!("`{name}`"));
            if !(has_doc || named) {
                out.push(format!(
                    "FAIL {ty}.{name} has no doc comment and the module doc doesn't say which code emits it (write `{name} ...` in backticks there)"
                ));
            }
            ctors.push((format!("Fvs.Ev.{wrap} {ns}.{ty}.{name}"), format!("{ty}.{name}")));
        }
    }
    if failures(&out).len() > 0 {
        return Ok(out);
    }
    check::write_lakefile(ws, paths, &idir, &project)?;
    let pkg = Pkg { paths, dir: ws, pr: 0, locked: &[], project: &project };
    for m in [format!("{ns}.Events"), format!("{ns}.WF")] {
        let errs = pkg.build(&m)?;
        if !errs.is_empty() {
            out.extend(errs);
            return Ok(out);
        }
    }
    // The shapes the engine relies on.
    let probe = format!(
        "import {ns}.WF\n\
example : {ns}.Event = Fvs.Ev {ns}.Ext {ns}.Impl := rfl\n\
example : DecidableEq {ns}.Ext := inferInstance\n\
example : DecidableEq {ns}.Impl := inferInstance\n\
example : Repr {ns}.Event := inferInstance\n\
example (evs : List {ns}.Event) : Decidable ({ns}.WF evs) := inferInstance\n"
    );
    let (ok, text) = pkg.eval("CheckInterface", &probe, Duration::from_secs(300))?;
    if !ok || text.contains("error") {
        out.push(format!(
            "FAIL the interface must define `{ns}.Ext` and `{ns}.Impl` (deriving DecidableEq, Repr), `abbrev {ns}.Event := Fvs.Ev Ext Impl`, and `{ns}.WF` with a Decidable instance:\n{}",
            tail(&text, 20)
        ));
        return Ok(out);
    }
    out.push("ok the interface has the shapes the engine needs".into());
    // The model of the current code: well-formed on bounded runs.
    let mut model = vec![];
    for problem in hygiene::check_text(&std::fs::read_to_string(ws.join("Graph/V0.lean"))?, &imports) {
        model.push(format!("FAIL Graph/V0.lean: {problem}"));
    }
    if model.is_empty() {
        check::check_model(&pkg, &mut model)?;
    }
    let model_ok = failures(&model).is_empty();
    out.extend(model);
    if !model_ok {
        return Ok(out);
    }
    // Every event is emitted by some bounded run of the model.
    let names = ctors.iter().map(|(p, _)| format!("{p:?}")).collect::<Vec<_>>().join(", ");
    let src = format!(
        r#"import Graph.V0
import {ns}.WF
open Fvs {ns}
def fvsHas (pre : String) (e : Event) : Bool :=
  let s := ((reprStr e).replace "(" "").replace ")" ""
  (s ++ " ").startsWith (pre ++ " ")
def fvsNames : List String := [{names}]
def fvsSpecs : Array (Spec Event) :=
  (fvsNames.map fun (n : String) => ({{ holds := fun evs _ => evs.any (fvsHas n) = false, dec := fun _ _ => inferInstance }} : Spec Event)).toArray
#eval do
  let res := parMap Graph.V0.configs fun (c : Graph.V0.Config) => Graph.V0.model.boundedManyWithin fvsSpecs c {DEPTH} {BUDGET}
  for (n, i) in fvsNames.zipIdx do
    let hit := res.any fun rs => (rs[i]!).counterexample.isSome
    IO.println s!"emits {{n}} {{hit}}"
"#
    );
    let (ok, text) = pkg.native("CheckCoverage", &src, Duration::from_secs(1800))?;
    if !ok {
        out.push(format!("FAIL could not run the event coverage check:\n{}", tail(&text, 30)));
        return Ok(out);
    }
    for (pre, name) in &ctors {
        match text.lines().find_map(|l| l.strip_prefix(&format!("emits {pre} "))) {
            Some("true") => out.push(format!("ok {name} is emitted by some bounded run")),
            Some(_) => out.push(format!(
                "FAIL {name} is never emitted on bounded runs of Graph/V0.lean: remove it, or fix the model so the code that emits it is modeled (add a config that reaches it)"
            )),
            None => out.push(format!("FAIL no coverage result for {name}:\n{}", tail(&text, 10))),
        }
    }
    Ok(out)
}

/// Set up an init workspace from the code at `code`. `settings`, if given,
/// is written as `interface/project.yaml` for the agent to keep.
pub fn prepare(paths: &Paths, code: &Path, ws: &Path, settings: Option<&Project>) -> Result<()> {
    if ws.exists() {
        std::fs::remove_dir_all(ws)?;
    }
    std::fs::create_dir_all(ws.join("Graph"))?;
    let st = std::process::Command::new("rsync")
        .args(["-a", "--exclude", ".git", "--exclude", "target", "--exclude", "__pycache__"])
        .arg(format!("{}/", code.display()))
        .arg(ws.join("code"))
        .status()?;
    if !st.success() {
        bail!("copying {} failed", code.display());
    }
    let refd = ws.join("ref");
    let st = std::process::Command::new("rsync")
        .args(["-a", "--include", "*/", "--include", "*.lean", "--exclude", "*"])
        .arg(format!("{}/", paths.lean_lib().join("Fvs").display()))
        .arg(refd.join("Fvs"))
        .status()?;
    if !st.success() {
        bail!("copying the Fvs library failed");
    }
    let docs = paths.lean_lib().join("docs");
    std::fs::copy(docs.join("INTERFACE.md"), refd.join("INTERFACE.md"))?;
    std::fs::copy(docs.join("CONVENTIONS.md"), refd.join("CONVENTIONS.md"))?;
    std::fs::copy(docs.join("Mailbox.lean"), refd.join("Mailbox.lean"))?;
    // toolq's interface as the worked example (no answer key: it is the
    // engine-visible interface, the same every toolq run sees).
    let ex = paths.root.join("toolq-bench/interface");
    let st = std::process::Command::new("rsync").args(["-a"]).arg(format!("{}/", ex.display())).arg(refd.join("example")).status()?;
    if !st.success() {
        bail!("copying the example interface failed");
    }
    std::fs::create_dir_all(ws.join("interface"))?;
    if let Some(p) = settings {
        p.save(&ws.join("interface"))?;
    }
    Ok(())
}

pub fn prompt(check_cmd: &str, settings: Option<&Project>) -> String {
    let settings = match settings {
        Some(p) => format!(
            "`interface/project.yaml` is already written ({}; namespace `{}`); keep it, and change `concurrent` only if the code shows it is wrong.",
            p.describe(),
            p.namespace
        ),
        None => "Write `interface/project.yaml` first.".to_string(),
    };
    format!(
        "`code/` is a codebase. An engine will write Lean models of it and specs about it, one pull request at a \
time; your job is the vocabulary they share. Read `ref/INTERFACE.md` first: it says what to write and why. \
`ref/CONVENTIONS.md` says how models are written (`<Ns>` there is the namespace you choose), `ref/Mailbox.lean` \
is a worked model, and `ref/example/` is a complete interface for another codebase.\n\n\
{settings} Then write `interface/<Ns>/Events.lean`, `interface/<Ns>/WF.lean`, `interface/assumptions.yaml`, \
and `Graph/V0.lean` (namespace `Graph.V0`): a model of the code as it is now, emitting your events.\n\n\
Run `{check_cmd}` and fix everything it reports as FAIL. When it reports no FAIL, reply with each event on one \
line (what code emits it), each WF clause on one line, and anything in the code you could not express.\n"
    )
}

pub struct InitCfg {
    pub model: String,
    pub max_usd: f64,
    pub rounds: u32,
    pub timeout: Duration,
}

pub struct InitOut {
    pub report: Vec<String>,
    pub cost: Cost,
    pub calls: u32,
}

/// Run the agent, then the check; send failures back until it passes or
/// `rounds` feedback rounds are used up.
pub fn run(paths: &Paths, runner: &Runner, ws: &Path, settings: Option<&Project>, cfg: &InitCfg, logs: &Path) -> Result<InitOut> {
    let check_cmd = format!("{} interface", paths.root.join("engine/bin/fvs-check").display());
    let mut prompt = prompt(&check_cmd, settings);
    let mut session: Option<String> = None;
    let mut cost = Cost::default();
    let mut calls = 0;
    for round in 0..=cfg.rounds {
        let req = AgentReq {
            workspace: ws.to_path_buf(),
            prompt: prompt.clone(),
            model: cfg.model.clone(),
            resume: session.clone(),
            add_dirs: vec![],
            allowed_commands: vec![check_cmd.clone()],
            denied_commands: vec![],
            sandbox: None,
            env: vec![
                ("FVS_ROOT".into(), paths.root.display().to_string()),
                ("FVS_WS".into(), ws.display().to_string()),
                ("FVS_PR".into(), "0".into()),
            ],
            max_usd: cfg.max_usd,
            timeout: cfg.timeout,
            repeat: 0,
            log_path: logs.join(format!("init-{round}.jsonl")),
            key_alias: None,
        };
        let out = runner.run(&req).context("the init agent failed")?;
        cost += out.cost.clone();
        calls += 1;
        session = Some(out.session_id.clone());
        let report = check(paths, ws)?;
        if failures(&report).is_empty() {
            return Ok(InitOut { report, cost, calls });
        }
        if round == cfg.rounds {
            return Ok(InitOut { report, cost, calls });
        }
        prompt = crate::prompts::feedback(&report);
    }
    unreachable!()
}

/// Copy the drafted interface to `out` (replacing what is there).
pub fn install(ws: &Path, out: &Path) -> Result<PathBuf> {
    let from = ws.join("interface");
    std::fs::create_dir_all(out)?;
    let st = std::process::Command::new("rsync").args(["-a"]).arg(format!("{}/", from.display())).arg(out).status()?;
    if !st.success() {
        bail!("copying the interface to {} failed", out.display());
    }
    Ok(out.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_constructors_and_docs() {
        let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../toolq-bench/interface/Toolq/Events.lean")).unwrap();
        let ext = constructors(&src, "Ext");
        let names: Vec<&str> = ext.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"created") && names.contains(&"groupFailed") && names.len() == 16, "{names:?}");
        assert!(ext.iter().find(|(n, _)| n == "cancelCalled").unwrap().1, "cancelCalled has a doc comment");
        assert!(!ext.iter().find(|(n, _)| n == "accepted").unwrap().1);
        // ... but the module doc names it.
        assert!(module_docs(&src).contains("`accepted t`"));
        assert_eq!(constructors(&src, "Impl").len(), 3);
    }
}
