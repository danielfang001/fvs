//! The check tool: what an agent runs while it works (`fvs check <kind>`),
//! and what the engine runs again on the final files.
//!
//! Every line of the report starts with `ok`, `FAIL` or `info`. A stage is
//! done when its report has no `FAIL`.

use anyhow::{bail, Context, Result};
use fvs_core::{Paths, Project};
use fvs_lean::hygiene;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;


/// Bounded checks while drafting: depth and budget (run prefixes) per config.
pub const DEPTH: u32 = fvs_store::results::DEPTH;
pub const BUDGET: u64 = fvs_store::results::BUDGET;
/// Mutant runs stop at the first spec that rejects the mutant, so the budget per search is smaller.
pub const MUTANT_BUDGET: u64 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Model,
    /// Gate layer 1: re-prove every locked spec on this PR's model.
    Reprove,
    /// Gate layer 4: plausible bugs in this PR's model, which some spec must reject.
    Mutants,
    Specs,
    Proofs,
}

/// A locked spec from an earlier PR: draft number `index` of `Graph.PR<pr>.drafts`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Locked {
    pub name: String,
    pub pr: u32,
    pub index: usize,
    pub level: String,
    /// Proved on the previous admitted PR's model: the re-prove check then
    /// needs a proof on this one, or a written reason for leaving it out.
    #[serde(default)]
    pub was_proved: bool,
}

impl Locked {
    pub fn term(&self) -> String {
        draft_spec(&format!("PR{:02}", self.pr), self.index)
    }
}

/// The locked specs a workspace's check tool uses, written by the engine into
/// `ref/` (the engine's own checks use the database instead).
pub fn read_locked(ws: &Path) -> Result<Vec<Locked>> {
    let f = ws.join("ref/locked.json");
    if !f.is_file() {
        return Ok(vec![]);
    }
    Ok(serde_json::from_str(&std::fs::read_to_string(f)?)?)
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Model => "model",
            Kind::Reprove => "reprove",
            Kind::Mutants => "mutants",
            Kind::Specs => "specs",
            Kind::Proofs => "proofs",
        }
    }
    pub fn parse(s: &str) -> Result<Kind> {
        Ok(match s {
            "model" => Kind::Model,
            "reprove" => Kind::Reprove,
            "mutants" => Kind::Mutants,
            "specs" => Kind::Specs,
            "proofs" => Kind::Proofs,
            _ => bail!("check kind must be model, reprove, mutants, specs or proofs"),
        })
    }
}

/// A Lean package directory holding `Graph/` (an agent workspace or the graph repo).
pub struct Pkg<'a> {
    pub paths: &'a Paths,
    pub dir: &'a Path,
    pub pr: u32,
    /// Locked specs from earlier PRs; empty for PR 1.
    pub locked: &'a [Locked],
    pub project: &'a Project,
}

impl Pkg<'_> {
    pub fn v(&self) -> String {
        format!("V{}", self.pr)
    }
    pub fn prk(&self) -> String {
        format!("PR{:02}", self.pr)
    }
    pub fn model_file(&self) -> PathBuf {
        self.dir.join(format!("Graph/{}.lean", self.v()))
    }
    pub fn specs_file(&self) -> PathBuf {
        self.dir.join(format!("Graph/Specs/{}.lean", self.prk()))
    }
    pub fn examples_file(&self) -> PathBuf {
        self.dir.join(format!("Graph/Examples/{}.lean", self.prk()))
    }
    pub fn proofs_file(&self) -> PathBuf {
        self.dir.join(format!("Graph/Proofs/{}.lean", self.prk()))
    }
    pub fn mutants_file(&self) -> PathBuf {
        self.dir.join(format!("Graph/Mutants/{}.lean", self.prk()))
    }
    fn module(p: &Path, dir: &Path) -> String {
        p.strip_prefix(dir).unwrap().with_extension("").to_string_lossy().replace('/', ".")
    }

    /// Run a command in the package under the memory cap.
    pub fn lean(&self, cmd: &str, timeout: Duration) -> Result<(bool, String)> {
        lean_in(self.paths, self.dir, cmd, timeout)
    }

    /// Compile one module; report its errors.
    pub(crate) fn build(&self, module: &str) -> Result<Vec<String>> {
        let (ok, text) = self.lean(&format!("lake build {module}"), Duration::from_secs(900))?;
        let errs: Vec<String> = text
            .lines()
            .filter(|l| l.contains("error:") || l.contains("MEMCAP"))
            .map(|l| format!("FAIL {}", l.trim()))
            .collect();
        if !ok && errs.is_empty() {
            return Ok(vec![format!("FAIL lake build {module} failed:\n{}", tail(&text, 40))]);
        }
        Ok(errs)
    }

    /// Run a generated Lean file (engine-written, may use #eval) and return its output.
    pub fn eval(&self, name: &str, src: &str, timeout: Duration) -> Result<(bool, String)> {
        let dir = self.dir.join(".fvs");
        std::fs::create_dir_all(&dir)?;
        let f = dir.join(format!("{name}.lean"));
        std::fs::write(&f, src)?;
        // `lake env lean` doesn't build what the file imports. An agent's own
        // `lake build` usually has, but not when its answer came from the
        // cache, so build the graph modules first.
        let mods: Vec<&str> = src.lines().filter_map(|l| l.strip_prefix("import ")).map(str::trim).filter(|m| m.starts_with("Graph")).collect();
        if !mods.is_empty() {
            let (ok, text) = self.lean(&format!("lake build {}", mods.join(" ")), Duration::from_secs(900))?;
            if !ok {
                return Ok((false, text));
            }
        }
        // `lean` runs from inside the package directory.
        self.lean(&format!("lake env lean '.fvs/{name}.lean'"), timeout)
    }
}

/// The checks that search many runs. They run as compiled programs, one
/// `lean_exe` each (see `write_lakefile`): about 10 times faster than `#eval`
/// in the interpreter, and `parMap` gets real threads.
pub const NATIVE: [&str; 6] = ["CheckModel", "CheckSpecs", "CheckMutants", "CheckMutantRuns", "CheckLocked", "CheckCoverage"];

impl Pkg<'_> {
    /// Like `eval`, but compile the file into a program and run that.
    pub fn native(&self, name: &str, src: &str, timeout: Duration) -> Result<(bool, String)> {
        debug_assert!(NATIVE.contains(&name));
        let dir = self.dir.join(".fvs");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("{name}.lean")), to_main(src))?;
        let (ok, text) = self.lean(&format!("lake build fvs{name}"), timeout)?;
        if !ok {
            return Ok((false, text));
        }
        self.lean(&format!("'.lake/build/bin/fvs{name}'"), timeout)
    }
}

/// Turn a check script's `#eval` commands into one `main`, in order.
fn to_main(src: &str) -> String {
    let mut out = String::new();
    let mut n = 0;
    for line in src.lines() {
        match line.strip_prefix("#eval ") {
            Some(rest) => {
                out.push_str(&format!("def fvsStep{n} : IO Unit := {rest}\n"));
                n += 1;
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out.push_str("def main : IO Unit := do\n  pure ()\n");
    for i in 0..n {
        out.push_str(&format!("  fvsStep{i}\n"));
    }
    out
}

pub(crate) fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Text checks on every Lean file under Graph/.
fn hygiene_all(dir: &Path, imports: &[String]) -> Result<Vec<String>> {
    let imports: Vec<&str> = imports.iter().map(String::as_str).collect();
    let mut out = vec![];
    let mut stack = vec![dir.join("Graph")];
    while let Some(d) = stack.pop() {
        if !d.is_dir() {
            continue;
        }
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "lean") {
                let rel = p.strip_prefix(dir)?.display().to_string();
                for problem in hygiene::check_text(&std::fs::read_to_string(&p)?, &imports) {
                    out.push(format!("FAIL {rel}: {problem}"));
                }
            }
        }
    }
    Ok(out)
}

pub fn run(pkg: &Pkg, kind: Kind) -> Result<Vec<String>> {
    let mut out = hygiene_all(pkg.dir, &pkg.project.imports())?;
    if !out.is_empty() {
        return Ok(out);
    }
    match kind {
        Kind::Model => check_model(pkg, &mut out)?,
        Kind::Reprove => check_reprove(pkg, &mut out)?,
        Kind::Mutants => check_mutants(pkg, &mut out)?,
        Kind::Specs => check_specs(pkg, &mut out)?,
        Kind::Proofs => check_proofs(pkg, &mut out)?,
    }
    Ok(out)
}

fn need(p: &Path, out: &mut Vec<String>) -> bool {
    if p.is_file() {
        true
    } else {
        out.push(format!("FAIL missing file {}", p.display()));
        false
    }
}

pub(crate) fn check_model(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
    let ns = &pkg.project.namespace;
    let f = pkg.model_file();
    if !need(&f, out) {
        return Ok(());
    }
    let text = std::fs::read_to_string(&f)?;
    if !(text.contains("-- @obs begin") && text.contains("-- @obs end")) {
        out.push("FAIL the observation function must sit between `-- @obs begin` and `-- @obs end`".into());
    }
    // A PR that adds to the vocabulary (workspace `interface/` next to the
    // version before it in `ref/`): only additions, and earlier files still build.
    let added = if pkg.dir.join("interface").join(ns).is_dir() && pkg.dir.join("ref").join(ns).is_dir() {
        let (fails, added) = crate::interface::vocab_diff(&pkg.dir.join("ref"), &pkg.dir.join("interface"), ns)?;
        let imports = pkg.project.imports();
        let imports: Vec<&str> = imports.iter().map(String::as_str).collect();
        for f in ["Events.lean", "WF.lean"] {
            for problem in hygiene::check_text(&std::fs::read_to_string(pkg.dir.join("interface").join(ns).join(f))?, &imports[..2]) {
                out.push(format!("FAIL interface/{ns}/{f}: {problem}"));
            }
        }
        if !fails.is_empty() || !failures(out).is_empty() {
            out.extend(fails);
            return Ok(());
        }
        if !added.is_empty() {
            let errs = pkg.build("Graph")?;
            if !errs.is_empty() {
                out.push("FAIL with the events this PR adds, earlier graph files no longer build:".into());
                out.extend(errs);
                return Ok(());
            }
        }
        added
    } else {
        vec![]
    };
    let mut errs = pkg.build(&Pkg::module(&f, pkg.dir))?;
    if errs.is_empty() {
        // The check below imports WF, which the model may not import itself.
        errs = pkg.build(&format!("{ns}.WF"))?;
    }
    if !errs.is_empty() {
        out.extend(errs);
        return Ok(());
    }
    let v = pkg.v();
    let src = format!(
        r#"import Graph.{v}
import {ns}.WF
open Fvs {ns}
def wfSpec : Spec Event := {{ holds := fun evs _ => WF evs, dec := fun _ _ => inferInstance }}
#eval IO.println ("meta " ++ Graph.{v}.modelMeta.json)
#eval do
  for (c, r) in parMap Graph.{v}.configs (fun (c : Graph.{v}.Config) => (c, Graph.{v}.model.boundedWithin wfSpec c {DEPTH} {BUDGET})) do
    let cex := r.counterexample.map fun (l : List Graph.{v}.Step) => l.map (@reprStr Graph.{v}.Step _)
    IO.println s!"wf {{@reprStr Graph.{v}.Config _ c}} | cex {{cex}} | explored {{r.explored}} | complete {{r.complete}}"
"#
    );
    let (ok, text) = pkg.native("CheckModel", &src, Duration::from_secs(900))?;
    if !ok {
        out.push(format!("FAIL could not evaluate the model (does it define `modelMeta`, `configs`, and `Step`/`Config` deriving Repr?):\n{}", tail(&text, 30)));
        return Ok(());
    }
    if !text.lines().any(|l| l.starts_with("wf ")) {
        out.push("FAIL `configs` is empty".into());
    }
    for line in text.lines() {
        if let Some(m) = line.strip_prefix("meta ") {
            match serde_json::from_str::<serde_json::Value>(m) {
                Ok(_) => out.push(format!("info modelMeta {m}")),
                Err(e) => out.push(format!("FAIL modelMeta is not readable: {e}")),
            }
        } else if line.starts_with("wf ") {
            if line.contains("| cex none |") {
                out.push(format!("ok WF holds on bounded runs: {line}"));
            } else {
                out.push(format!("FAIL a run of the model breaks WF (the event rules in ref/{ns}/WF.lean): {line}"));
            }
        }
    }
    if !added.is_empty() && failures(out).is_empty() {
        out.extend(crate::interface::coverage(pkg, &v, &added)?);
    }
    Ok(())
}

fn check_specs(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
    let ns = &pkg.project.namespace;
    let (s, e) = (pkg.specs_file(), pkg.examples_file());
    if !(need(&pkg.model_file(), out) & need(&s, out) & need(&e, out)) {
        return Ok(());
    }
    for f in [&s, &e] {
        let errs = pkg.build(&Pkg::module(f, pkg.dir))?;
        if !errs.is_empty() {
            out.extend(errs);
            return Ok(());
        }
    }
    let (v, k) = (pkg.v(), pkg.prk());
    // From PR 2 on, the PR says what kind it is and which locked specs it removes.
    let later = if pkg.pr > 1 {
        format!("#eval IO.println (\"kind \" ++ Graph.{k}.kind.name)\n#eval IO.println (\"removals \" ++ jsonList (Graph.{k}.removals.map Removal.json))\n")
    } else {
        String::new()
    };
    let mutants = pkg.mutants_file().is_file();
    let src = format!(
        r#"import Graph.Examples.{k}
import {ns}.WF
open Fvs {ns}
#eval IO.println ("drafts " ++ jsonList (Graph.{k}.drafts.map Draft.json))
{later}#eval do
  for l in checkExamples Graph.{v}.model Graph.{k}.drafts Graph.{k}.examples do
    IO.println ("example " ++ l)
#eval Graph.{k}.drafts.forM fun (d : Draft {ns}.Event) => do
  let bad := Graph.{k}.examples.filter fun (ex : Example Graph.{v}.model) => ex.spec == d.name && !ex.good
  let wf := bad.filter fun (ex : Example Graph.{v}.model) => match ex.run with
    | .model c steps => ((Graph.{v}.model.outcome c steps).map fun (p : List {ns}.Event × Bool) => decide (WF p.1)).getD false
    | .trace evs _ => decide (WF evs)
  IO.println s!"wfbad {{d.name}} {{wf.length}} of {{bad.length}}"
#eval do
  let specs := (Graph.{k}.drafts.map fun (d : Draft {ns}.Event) => d.spec).toArray
  let res := parMap Graph.{v}.configs fun (c : Graph.{v}.Config) => (c, Graph.{v}.model.boundedManyWithin specs c {DEPTH} {BUDGET})
  for (d, i) in Graph.{k}.drafts.zipIdx do
   for (c, rs) in res do
    let r := rs[i]!
    let cex := r.counterexample.map fun (l : List Graph.{v}.Step) => l.map (@reprStr Graph.{v}.Step _)
    IO.println s!"bounded {{d.name}} | {{@reprStr Graph.{v}.Config _ c}} | cex {{cex}} | explored {{r.explored}} | complete {{r.complete}}"
"#
    );
    let (ok, text) = pkg.native("CheckSpecs", &src, Duration::from_secs(1800))?;
    if !ok {
        out.push(format!("FAIL could not evaluate drafts and examples (Graph.{k}.drafts, Graph.{k}.examples):\n{}", tail(&text, 30)));
        return Ok(());
    }
    for line in text.lines() {
        if let Some(d) = line.strip_prefix("drafts ") {
            let ds = serde_json::from_str::<Vec<serde_json::Value>>(d).unwrap_or_default();
            // PR 1 starts the graph; a later PR may need no new spec at all (a refactor).
            let range = if pkg.pr == 1 { 3..=5 } else { 0..=5 };
            if !range.contains(&ds.len()) {
                out.push(format!("FAIL write {} to 5 drafts, not {}", range.start(), ds.len()));
            }
            for r in ds.iter().filter_map(|x| x["replaces"].as_str()) {
                if !pkg.locked.iter().any(|l| l.name == r) {
                    out.push(format!("FAIL a draft replaces `{r}`, which is not a locked spec"));
                }
            }
            out.push(format!("info drafts {d}"));
        } else if let Some(x) = line.strip_prefix("kind ") {
            out.push(format!("info kind {x}"));
        } else if let Some(x) = line.strip_prefix("removals ") {
            for r in serde_json::from_str::<Vec<serde_json::Value>>(x).unwrap_or_default() {
                let name = r["spec"].as_str().unwrap_or("");
                if !pkg.locked.iter().any(|l| l.name == name) {
                    out.push(format!("FAIL a removal names `{name}`, which is not a locked spec"));
                }
            }
            out.push(format!("info removals {x}"));
        } else if let Some(r) = line.strip_prefix("wfbad ") {
            let (name, counts) = r.split_once(' ').unwrap_or((r, ""));
            if counts.starts_with("0 of") {
                out.push(format!(
                    "FAIL {name}: no bad example is a well-formed trace (ref/{ns}/WF.lean). A spec that only rejects traces no run can produce promises nothing; add a well-formed run it rejects."
                ));
            } else {
                out.push(format!("ok {name}: {counts} bad examples are well-formed"));
            }
        } else if let Some(r) = line.strip_prefix("example ") {
            out.push(if r.starts_with("ok") { format!("ok example {}", &r[3..]) } else { r.to_string() });
        } else if let Some(r) = line.strip_prefix("bounded ") {
            if r.contains("| cex none |") {
                out.push(format!("ok holds on bounded runs: {r}"));
            } else {
                out.push(format!(
                    "FAIL the model breaks this draft on a bounded run: {r}. Either the code has a bug (keep the spec, say so) or the spec is too strong."
                ));
            }
        }
    }
    if mutants {
        // A spec can only reject a mutant if it holds on the model: leave out drafts the
        // model breaks, and locked specs this PR replaces or removes.
        let mut skip: Vec<String> = out.iter().filter_map(|l| l.strip_prefix("FAIL the model breaks this draft on a bounded run: ")?.split(" |").next().map(str::to_string)).collect();
        for l in out.iter() {
            if let Some(d) = l.strip_prefix("info drafts ") {
                let ds: Vec<serde_json::Value> = serde_json::from_str(d).unwrap_or_default();
                skip.extend(ds.iter().filter_map(|x| x["replaces"].as_str().map(str::to_string)));
            } else if let Some(x) = l.strip_prefix("info removals ") {
                let rs: Vec<serde_json::Value> = serde_json::from_str(x).unwrap_or_default();
                skip.extend(rs.iter().filter_map(|r| r["spec"].as_str().map(str::to_string)));
            }
        }
        mutant_runs(pkg, &skip, out)?;
    }
    Ok(())
}

/// The mutants file builds, has 2 or 3 mutants with distinct names, and each
/// mutant still emits well-formed events (a bug in behavior, not in the event
/// bookkeeping). Which specs reject them is checked later, with the drafts.
fn check_mutants(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
    let ns = &pkg.project.namespace;
    let f = pkg.mutants_file();
    if !(need(&pkg.model_file(), out) & need(&f, out)) {
        return Ok(());
    }
    let errs = pkg.build(&Pkg::module(&f, pkg.dir))?;
    if !errs.is_empty() {
        out.extend(errs);
        return Ok(());
    }
    let (v, k) = (pkg.v(), pkg.prk());
    let src = format!(
        r#"import Graph.Mutants.{k}
import {ns}.WF
open Fvs {ns}
#eval IO.println ("mutants " ++ jsonList (Graph.{k}.mutants.map Mutant.json))
#eval do
  let pairs := Graph.{k}.mutants.flatMap fun (m : Mutant Graph.{v}.model) => Graph.{v}.configs.map fun (c : Graph.{v}.Config) => (m, c)
  let res := parMap pairs fun (p : Mutant Graph.{v}.model × Graph.{v}.Config) =>
    (p.1.name, @reprStr Graph.{v}.Config _ p.2, (p.1.model.boundedWithin (Spec.ofPred WF) p.2 {DEPTH} {MUTANT_BUDGET}).counterexample.isSome)
  for (name, c, broken) in res do
    IO.println s!"wf {{name}} | {{c}} | broken {{broken}}"
"#
    );
    let (ok, text) = pkg.native("CheckMutants", &src, Duration::from_secs(1800))?;
    if !ok {
        out.push(format!("FAIL could not evaluate Graph.{k}.mutants:\n{}", tail(&text, 30)));
        return Ok(());
    }
    for line in text.lines() {
        if let Some(j) = line.strip_prefix("mutants ") {
            let ms: Vec<serde_json::Value> = serde_json::from_str(j).unwrap_or_default();
            let mut names: Vec<&str> = ms.iter().filter_map(|m| m["name"].as_str()).collect();
            if !(2..=3).contains(&ms.len()) {
                out.push(format!("FAIL write 2 or 3 mutants, not {}", ms.len()));
            }
            names.sort();
            names.dedup();
            if names.len() != ms.len() {
                out.push("FAIL mutant names must be distinct".into());
            }
            out.push(format!("info mutants {j}"));
        } else if let Some(r) = line.strip_prefix("wf ") {
            if r.ends_with("broken true") {
                out.push(format!("FAIL a run of this mutant breaks WF; change what the code does, not the events: {r}"));
            } else {
                out.push(format!("ok mutant keeps WF on bounded runs: {r}"));
            }
        }
    }
    Ok(())
}

/// Gate layer 4: bounded-check each mutant against this PR's drafts, then the
/// locked specs, stopping at the first spec that rejects it.
fn mutant_runs(pkg: &Pkg, skip: &[String], out: &mut Vec<String>) -> Result<()> {
    let ns = &pkg.project.namespace;
    // Build it here: in the graph repo no mutants check ran first.
    let errs = pkg.build(&Pkg::module(&pkg.mutants_file(), pkg.dir))?;
    if !errs.is_empty() {
        out.extend(errs);
        return Ok(());
    }
    let (v, k) = (pkg.v(), pkg.prk());
    let mut src = format!("import Graph.Mutants.{k}\nimport Graph.Specs.{k}\n");
    for p in locked_prs(pkg.locked) {
        src.push_str(&format!("import Graph.Specs.PR{p:02}\n"));
    }
    let skipped = serde_json::to_string(skip)?.replace(',', ", ");
    let mut specs = vec![format!("(Graph.{k}.drafts.filter (fun (d : Draft {ns}.Event) => !({skipped} : List String).contains d.name)).map (fun (d : Draft {ns}.Event) => (d.name, d.spec))")];
    specs.extend(pkg.locked.iter().filter(|l| !skip.contains(&l.name)).map(|l| format!("[(({:?} : String), ({} : Spec {ns}.Event))]", l.name, l.term())));
    src.push_str(&format!(
        r#"open Fvs {ns}
def specsToTry : List (String × Spec {ns}.Event) := {list}
#eval do
  let specs := (specsToTry.map fun (p : String × Spec {ns}.Event) => p.2).toArray
  let pairs := Graph.{k}.mutants.flatMap fun (m : Mutant Graph.{v}.model) => Graph.{v}.configs.map fun (c : Graph.{v}.Config) => (m, c)
  let res := parMap pairs fun (p : Mutant Graph.{v}.model × Graph.{v}.Config) =>
    (p.1.name, @reprStr Graph.{v}.Config _ p.2, (p.1.model.boundedManyWithin specs p.2 {DEPTH} {MUTANT_BUDGET}).map fun r => r.counterexample.isSome)
  for m in Graph.{k}.mutants do
   let mine := res.filter fun (r : String × String × Array Bool) => r.1 == m.name
   let hit := specsToTry.zipIdx.findSome? fun (q : (String × Spec {ns}.Event) × Nat) =>
     mine.findSome? fun (r : String × String × Array Bool) => if r.2.2[q.2]! then some (q.1.1, r.2.1) else none
   match hit with
   | some (name, c) => IO.println s!"mutant {{m.name}} | rejected by {{name}} | {{c}}"
   | none => IO.println s!"mutant {{m.name}} | survives | {{m.note}}"
"#,
        list = specs.join(" ++ "),
    ));
    let (ok, text) = pkg.native("CheckMutantRuns", &src, Duration::from_secs(2400))?;
    if !ok {
        out.push(format!("FAIL could not run the mutants against the specs:\n{}", tail(&text, 30)));
        return Ok(());
    }
    for r in text.lines().filter_map(|l| l.strip_prefix("mutant ")) {
        if r.contains("| survives |") {
            out.push(format!(
                "FAIL no spec rejects mutant {r} on bounded runs. Add or sharpen a spec that rules this bug out, or, if the mutant behaves like the correct code, say so in your reply."
            ));
        } else {
            out.push(format!("ok mutant {r}"));
        }
    }
    Ok(())
}

fn check_proofs(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
    let f = pkg.proofs_file();
    if !need(&f, out) {
        return Ok(());
    }
    let errs = pkg.build(&Pkg::module(&f, pkg.dir))?;
    if !errs.is_empty() {
        out.extend(errs);
        return Ok(());
    }
    let names = theorem_names(&std::fs::read_to_string(&f)?);
    if names.is_empty() {
        out.push("FAIL no theorems in the proofs file".into());
        return Ok(());
    }
    let k = pkg.prk();
    let mut src = format!("import Graph.Proofs.{k}\n");
    for n in &names {
        src.push_str(&format!("#print axioms Graph.Proofs.{n}\n"));
    }
    let (ok, text) = pkg.eval("CheckProofs", &src, Duration::from_secs(600))?;
    if !ok {
        out.push(format!("FAIL could not check axioms (theorems must be in namespace Graph.Proofs):\n{}", tail(&text, 20)));
        return Ok(());
    }
    for n in &names {
        let full = format!("Graph.Proofs.{n}");
        match text.lines().find(|l| l.contains(&format!("'{full}'"))) {
            None => out.push(format!("FAIL {full}: no #print axioms output")),
            Some(l) => {
                let bad: Vec<String> = hygiene::parse_axioms(l).into_iter().filter(|a| !hygiene::ALLOWED_AXIOMS.contains(&a.as_str())).collect();
                if bad.is_empty() {
                    out.push(format!("ok {}", l.trim()));
                } else {
                    out.push(format!("FAIL {full} depends on {bad:?}"));
                }
            }
        }
    }
    check_statements(pkg, &names, true, out)
}

/// Gate layer 1: every locked spec on this PR's model. Proofs go in the same
/// file as this PR's other proofs (`Graph/Proofs/PR<k>.lean`); a spec with no
/// proof still gets a bounded check. A run that breaks a locked spec is
/// reported as `info`: it is the gate's finding, not something to fix here.
fn check_reprove(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
    let ns = &pkg.project.namespace;
    if !need(&pkg.model_file(), out) {
        return Ok(());
    }
    if pkg.locked.is_empty() {
        out.push("info no locked specs to re-prove".into());
        return Ok(());
    }
    let f = pkg.proofs_file();
    let mut names = vec![];
    if f.is_file() {
        let errs = pkg.build(&Pkg::module(&f, pkg.dir))?;
        if !errs.is_empty() {
            out.extend(errs);
            return Ok(());
        }
        names = theorem_names(&std::fs::read_to_string(&f)?);
        let k = pkg.prk();
        let mut src = format!("import Graph.Proofs.{k}\n");
        for n in &names {
            src.push_str(&format!("#print axioms Graph.Proofs.{n}\n"));
        }
        let (_, text) = pkg.eval("CheckReproofs", &src, Duration::from_secs(600))?;
        for n in &names {
            let full = format!("Graph.Proofs.{n}");
            match text.lines().find(|l| l.contains(&format!("'{full}'"))) {
                None => out.push(format!("FAIL {full}: no #print axioms output")),
                Some(l) if hygiene::parse_axioms(l).iter().all(|a| hygiene::ALLOWED_AXIOMS.contains(&a.as_str())) => out.push(format!("ok {}", l.trim())),
                Some(l) => out.push(format!("FAIL {full}: {}", l.trim())),
            }
        }
        check_statements(pkg, &names, false, out)?;
    }
    // Bounded checks of every locked spec on this model.
    let v = pkg.v();
    let mut src = format!("import Graph.{v}\n");
    for p in locked_prs(pkg.locked) {
        src.push_str(&format!("import Graph.Specs.PR{p:02}\n"));
    }
    src.push_str(&format!("open Fvs {ns}\n"));
    let list: Vec<String> = pkg.locked.iter().map(|l| format!("(({:?} : String), ({} : Spec {ns}.Event))", l.name, l.term())).collect();
    src.push_str(&format!(
        r#"def lockedSpecs : List (String × Spec {ns}.Event) := [{list}]
#eval do
  let specs := (lockedSpecs.map fun (p : String × Spec {ns}.Event) => p.2).toArray
  let res := parMap Graph.{v}.configs fun (c : Graph.{v}.Config) => (c, Graph.{v}.model.boundedManyWithin specs c {DEPTH} {BUDGET})
  for (p, i) in lockedSpecs.zipIdx do
   for (c, rs) in res do
    let r := rs[i]!
    let cex := r.counterexample.map fun (l : List Graph.{v}.Step) => l.map (@reprStr Graph.{v}.Step _)
    IO.println s!"bounded {{p.1}} | {{@reprStr Graph.{v}.Config _ c}} | cex {{cex}} | explored {{r.explored}} | complete {{r.complete}}"
"#,
        list = list.join(", "),
    ));
    let (ok, text) = pkg.native("CheckLocked", &src, Duration::from_secs(1800))?;
    if !ok {
        out.push(format!("FAIL could not run the bounded checks of the locked specs:\n{}", tail(&text, 30)));
        return Ok(());
    }
    for r in text.lines().filter_map(|l| l.strip_prefix("bounded ")) {
        if r.contains("| cex none |") {
            out.push(format!("ok locked spec holds on bounded runs: {r}"));
        } else {
            out.push(format!("info a bounded run breaks locked spec: {r}"));
        }
    }
    lost_proofs(pkg, out)
}

/// A locked spec proved on the previous model must be proved or refuted on
/// this one (or broken on a bounded run). If not, the engine tries the old
/// proof itself, with the old model's name replaced by the new one: if that
/// goes through, the proof was simply not redone (FAIL). Otherwise the
/// proofs file must say why the spec is left out, on a line
/// `-- left out: <name>: <reason>`.
fn lost_proofs(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
    let (v, k) = (pkg.v(), pkg.prk());
    let src = std::fs::read_to_string(pkg.proofs_file()).unwrap_or_default();
    let reasons = left_out(&src);
    let names: Vec<String> = pkg.locked.iter().filter(|l| l.was_proved).map(|l| l.name.clone()).collect();
    let proved = proved(out, &v, &names);
    let refuted = refuted(out);
    let missing: Vec<String> = names
        .into_iter()
        .filter(|n| {
            let broken = out.iter().any(|l| l.starts_with(&format!("info a bounded run breaks locked spec: {n} |")));
            !(proved.contains(n) || refuted.contains(n) || broken)
        })
        .collect();
    let old_ok = old_proofs_hold(pkg, &missing, out)?;
    for n in &missing {
        if let Some(q) = old_ok.get(n) {
            out.push(format!(
                "FAIL {n}: the V{q} proof `{n}_V{q}` goes through on {v} as it is (with V{q} renamed to {v}). Add it to Graph/Proofs/{k}.lean."
            ));
            continue;
        }
        match reasons.get(n) {
            Some(r) => out.push(format!("info {n} was proved on the previous model and is left out here: {r}")),
            None => out.push(format!(
                "FAIL {n} was proved on the previous model and has no proof on {v}. Adapt the earlier proof in \
Graph/Proofs/, or, if it can't be redone on this model, add a line `-- left out: {n}: <why>` to Graph/Proofs/{k}.lean."
            )),
        }
    }
    Ok(())
}

/// For each name, the latest earlier proofs file with a theorem `<name>_V<q>`.
/// Each such file is copied with `V<q>` renamed to this PR's model and run;
/// returns the names whose renamed old proof uses only the allowed axioms,
/// with the `q` it came from.
fn old_proofs_hold(pkg: &Pkg, names: &[String], out: &mut Vec<String>) -> Result<std::collections::HashMap<String, u32>> {
    let mut found = std::collections::HashMap::new();
    if names.is_empty() {
        return Ok(found);
    }
    let mut by_file: std::collections::BTreeMap<u32, Vec<String>> = Default::default();
    for n in names {
        let hit = (1..pkg.pr).rev().find(|q| {
            let f = pkg.dir.join(format!("Graph/Proofs/PR{q:02}.lean"));
            std::fs::read_to_string(f).is_ok_and(|s| theorem_names(&s).contains(&format!("{n}_V{q}")))
        });
        match hit {
            Some(q) => by_file.entry(q).or_default().push(n.clone()),
            None => out.push(format!("info {n}: no earlier proof file has `{n}_V<n>`, so the old proof was not retried")),
        }
    }
    for (q, ns) in by_file {
        let old = std::fs::read_to_string(pkg.dir.join(format!("Graph/Proofs/PR{q:02}.lean")))?;
        let mut src = rename_model(&old, q, pkg.pr);
        src.push('\n');
        for n in &ns {
            src.push_str(&format!("#print axioms Graph.Proofs.{n}_V{}\n", pkg.pr));
        }
        let (_, text) = pkg.eval(&format!("RetryOldProofs{q:02}"), &src, Duration::from_secs(900))?;
        for n in ns {
            let full = format!("'Graph.Proofs.{n}_V{}'", pkg.pr);
            let ok = text
                .lines()
                .find(|l| l.contains(&full) && l.contains("depends on axioms"))
                .is_some_and(|l| hygiene::parse_axioms(l).iter().all(|a| hygiene::ALLOWED_AXIOMS.contains(&a.as_str())))
                || text.lines().any(|l| l.contains(&full) && l.contains("does not depend on any axioms"));
            if ok {
                found.insert(n, q);
            }
        }
    }
    Ok(found)
}

/// An old proofs file with model `V<q>` renamed to `V<pr>`: `Graph.V<q>`
/// and every name ending in `_V<q>`.
pub fn rename_model(src: &str, q: u32, pr: u32) -> String {
    let re = regex::Regex::new(&format!(r"(Graph\.V|_V){q}([^0-9]|$)")).unwrap();
    src.lines()
        .map(|l| re.replace_all(l, format!("${{1}}{pr}${{2}}").as_str()).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The `-- left out: <name>: <reason>` lines of a proofs file. A reason
/// shorter than 10 characters doesn't count.
pub fn left_out(src: &str) -> std::collections::HashMap<String, String> {
    src.lines()
        .filter_map(|l| {
            let (n, r) = l.trim().strip_prefix("-- left out:")?.split_once(':')?;
            let r = r.trim();
            (r.len() >= 10).then(|| (n.trim().trim_matches('`').to_string(), r.to_string()))
        })
        .collect()
}

/// PRs that locked specs come from, each once, in order.
fn locked_prs(locked: &[Locked]) -> Vec<u32> {
    let mut ps: Vec<u32> = locked.iter().map(|l| l.pr).collect();
    ps.sort();
    ps.dedup();
    ps
}

/// The spec of the draft at `index` in `Graph.PR<k>.drafts`, as a Lean term.
/// Specs may be written over caller-visible events and lifted with `.ofExt`;
/// the draft's `spec` field is always the one the model is checked against.
pub fn draft_spec(k: &str, index: usize) -> String {
    format!("(Graph.{k}.drafts[{index}]'(by decide)).spec")
}

/// Check that each theorem named after a spec states exactly that spec (or
/// its negation): this PR's drafts (when `drafts` is set) and the locked specs.
/// For a draft that replaces a locked spec, `<new>_strengthens` must state
/// `Fvs.Implies <Ns>.WF new old` and `<new>_weakens` its negation.
/// Reports `ok statement <thm>`, `ok refuted <spec>`, `ok strengthens <new> <old>`
/// or `ok weakens <new> <old>`.
fn check_statements(pkg: &Pkg, names: &[String], drafts: bool, out: &mut Vec<String>) -> Result<()> {
    let ns = &pkg.project.namespace;
    let (v, k) = (pkg.v(), pkg.prk());
    // (spec name, Lean term, the locked spec it replaces)
    let mut targets: Vec<(String, String, Option<String>)> = vec![];
    if drafts {
        let src = format!(
            "import Graph.Specs.{k}\nopen Fvs\n#eval IO.println (\"drafts \" ++ jsonList (Graph.{k}.drafts.map fun d => jsonStr d.name))\n\
#eval IO.println (\"replaces \" ++ jsonList (Graph.{k}.drafts.map fun d => jsonStr (d.replaces.getD \"\")))\n"
        );
        let (ok, text) = pkg.eval("CheckDraftNames", &src, Duration::from_secs(600))?;
        let read = |p: &str| -> Option<Vec<String>> { text.lines().find_map(|l| l.strip_prefix(p)).and_then(|j| serde_json::from_str(j).ok()) };
        let (Some(ds), Some(rs)) = (read("drafts "), read("replaces ")) else {
            out.push(format!("FAIL could not read the draft names from Graph.{k}.drafts:\n{}", tail(&text, 20)));
            return Ok(());
        };
        if !ok {
            out.push(format!("FAIL could not read the draft names from Graph.{k}.drafts:\n{}", tail(&text, 20)));
            return Ok(());
        }
        out.push(format!("info draft names {}", serde_json::to_string(&ds)?));
        for (i, (d, r)) in ds.iter().zip(rs).enumerate() {
            targets.push((d.clone(), draft_spec(&k, i), Some(r).filter(|r| !r.is_empty())));
        }
    }
    for l in pkg.locked {
        targets.push((l.name.clone(), l.term(), None));
    }
    // One `example` per line; Lean keeps going after an error, so the error's line says which one failed.
    let mut src = format!("import Graph.Proofs.{k}\nimport {ns}.WF\n");
    if pkg.pr > 1 {
        src.push_str(&format!("import Graph.V{}\n", pkg.pr - 1));
    }
    if drafts {
        src.push_str(&format!("import Graph.Specs.{k}\n"));
    }
    for p in locked_prs(pkg.locked) {
        src.push_str(&format!("import Graph.Specs.PR{p:02}\n"));
    }
    src.push_str("open Fvs\n");
    let mut checks: Vec<(usize, String, String)> = vec![]; // (line, theorem, what it must state)
    let mut add = |src: &mut String, thm: String, want: String, ex: String| {
        checks.push((src.lines().count() + 1, thm, want));
        src.push_str(&ex);
        src.push('\n');
    };
    for (d, term, replaces) in &targets {
        for refutes in [false, true] {
            let thm = if refutes { format!("{d}_{v}_false") } else { format!("{d}_{v}") };
            if names.contains(&thm) {
                let (neg, verb) = if refutes { ("¬ ", "refuted") } else { ("", "statement") };
                add(&mut src, thm.clone(), format!("{verb}|{d}"), format!("example : {neg}Graph.{v}.model.Satisfies {term} := Graph.Proofs.{thm}"));
            }
        }
        let Some(old) = replaces else { continue };
        let Some(old_term) = pkg.locked.iter().find(|l| &l.name == old).map(Locked::term) else { continue };
        for (suffix, neg, verb) in [("strengthens", "", "strengthens"), ("weakens", "¬ ", "weakens")] {
            let thm = format!("{d}_{suffix}");
            if names.contains(&thm) {
                add(&mut src, thm.clone(), format!("{verb}|{d}|{old}"), format!("example : {neg}Fvs.Implies {ns}.WF {term} {old_term} := Graph.Proofs.{thm}"));
            }
        }
    }
    // Facts about the model itself: every run is well-formed, and it behaves like the previous model.
    let wf = format!("wf_{v}");
    if names.contains(&wf) {
        add(&mut src, wf.clone(), "wf".into(), format!("example : Graph.{v}.model.Satisfies (Fvs.Spec.ofPred {ns}.WF) := Graph.Proofs.{wf}"));
    }
    let pres = format!("preserves_{v}");
    if pkg.pr > 1 && names.contains(&pres) {
        add(
            &mut src,
            pres.clone(),
            "preserves".into(),
            format!("example : Fvs.Model.RefinesOn Graph.{v}.model Graph.V{}.model Graph.Proofs.{k}.oldSetting := Graph.Proofs.{pres}", pkg.pr - 1),
        );
    }
    if checks.is_empty() {
        return Ok(());
    }
    if names.contains(&pres) {
        src.push_str(&format!(
            "#eval IO.println s!\"oldSetting {{(Graph.{v}.configs.filter Graph.Proofs.{k}.oldSetting).length}} of {{Graph.{v}.configs.length}}\"\n"
        ));
    }
    let (ok, text) = pkg.eval("CheckStatements", &src, Duration::from_secs(600))?;
    let errors: Vec<&str> = text.lines().filter(|l| l.contains("error")).collect();
    let bad_lines: Vec<usize> = errors
        .iter()
        .filter_map(|l| l.split("CheckStatements.lean:").nth(1)?.split(':').next()?.parse().ok())
        .collect();
    // An error we can't pin on one check (an import failing, a timeout) fails them all.
    let unexplained = (!ok && errors.is_empty()) || errors.len() != bad_lines.len() || bad_lines.iter().any(|b| !checks.iter().any(|c| c.0 == *b));
    if unexplained {
        out.push(format!("FAIL could not check the theorem statements:\n{}", tail(&text, 20)));
    }
    for (line, thm, want) in checks {
        if unexplained {
            continue;
        }
        let w: Vec<&str> = want.split('|').collect();
        if bad_lines.contains(&line) {
            let must = match w[0] {
                "statement" => format!("Graph.{v}.model.Satisfies <the spec of {}>", w[1]),
                "refuted" => format!("¬ Graph.{v}.model.Satisfies <the spec of {}>", w[1]),
                "strengthens" => format!("Fvs.Implies {ns}.WF <the spec of {}> <the spec of {}>", w[1], w[2]),
                "wf" => format!("Graph.{v}.model.Satisfies (Fvs.Spec.ofPred {ns}.WF)"),
                "preserves" => format!("Fvs.Model.RefinesOn Graph.{v}.model Graph.V{}.model Graph.Proofs.{k}.oldSetting", pkg.pr - 1),
                _ => format!("¬ Fvs.Implies {ns}.WF <the spec of {}> <the spec of {}>", w[1], w[2]),
            };
            out.push(format!("FAIL Graph.Proofs.{thm} must state `{must}`, using the exact term in the draft's `spec` field"));
        } else {
            match w[0] {
                "statement" => out.push(format!("ok statement Graph.Proofs.{thm}")),
                "refuted" => out.push(format!("ok refuted {}: Graph.Proofs.{thm}", w[1])),
                "wf" => out.push(format!("ok wf every run of the model is well-formed: Graph.Proofs.{thm}")),
                "preserves" => {
                    let on = text.lines().find_map(|l| l.strip_prefix("oldSetting ")).unwrap_or("? of ?");
                    if on.starts_with("0 of") {
                        out.push(format!("FAIL Graph.Proofs.{k}.oldSetting holds on none of `Graph.{v}.configs`, so the bounded checks never test the old setting; add a config where it holds"));
                    } else {
                        out.push(format!("ok preserves the model behaves like V{} where oldSetting holds ({on} configs): Graph.Proofs.{thm}", pkg.pr - 1));
                    }
                }
                v => out.push(format!("ok {v} {} {}: Graph.Proofs.{thm}", w[1], w[2])),
            }
        }
    }
    Ok(())
}

/// Drafts the proofs report shows refuted by a checked `<name>_V<k>_false` theorem.
pub fn refuted(report: &[String]) -> Vec<String> {
    report.iter().filter_map(|l| l.strip_prefix("ok refuted ")?.split(':').next().map(str::to_string)).collect()
}

/// (new, old) pairs the proofs report shows checked: `strengthens` for
/// `Fvs.Implies WF new old`, `weakens` for its negation.
pub fn implications(report: &[String], verb: &str) -> Vec<(String, String)> {
    report
        .iter()
        .filter_map(|l| {
            let mut w = l.strip_prefix(&format!("ok {verb} "))?.split(':').next()?.split_whitespace();
            Some((w.next()?.to_string(), w.next()?.to_string()))
        })
        .collect()
}

/// Drafts the proofs report shows proved: the statement matches and the axioms are allowed.
pub fn proved(report: &[String], v: &str, drafts: &[String]) -> Vec<String> {
    drafts
        .iter()
        .filter(|d| {
            let thm = format!("Graph.Proofs.{d}_{v}");
            report.iter().any(|l| l == &format!("ok statement {thm}"))
                && report.iter().any(|l| l.starts_with("ok") && l.contains(&format!("'{thm}'")))
        })
        .cloned()
        .collect()
}

/// Names of `theorem` declarations in a file (at column 0, or after
/// `private`), relative to `Graph.Proofs`: a theorem inside `namespace
/// Graph.Proofs.PR02` comes back as `PR02.<name>`.
pub fn theorem_names(src: &str) -> Vec<String> {
    let re = regex::Regex::new(r"^(?:private\s+)?theorem\s+([A-Za-z_][A-Za-z0-9_'.]*)").unwrap();
    let mut ns: Vec<String> = vec![];
    let mut out = vec![];
    for line in src.lines() {
        if let Some(n) = line.strip_prefix("namespace ") {
            ns.push(n.trim().to_string());
        } else if line.starts_with("end ") || line.trim() == "end" {
            // `end X` closes a namespace; `end` alone closes a section, which we don't track.
            if line.trim() != "end" {
                ns.pop();
            }
        } else if let Some(c) = re.captures(line) {
            let full = ns.iter().map(String::as_str).chain(std::iter::once(&c[1])).collect::<Vec<_>>().join(".");
            if let Some(rel) = full.strip_prefix("Graph.Proofs.") {
                out.push(rel.to_string());
            }
        }
    }
    out
}

/// `FAIL` lines of a report.
pub fn failures(report: &[String]) -> Vec<&String> {
    report.iter().filter(|l| l.starts_with("FAIL")).collect()
}

/// Run a command in a Lean package directory under the memory cap.
pub fn lean_in(paths: &Paths, dir: &Path, cmd: &str, timeout: Duration) -> Result<(bool, String)> {
    let out = Command::new("python3")
        .arg(paths.memcap())
        .args(["--gb", "4", "--timeout", &timeout.as_secs().to_string(), "--"])
        .arg(format!("cd '{}' && {cmd} 2>&1", dir.display()))
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    Ok((out.status.success(), text))
}

/// The interface namespace a package builds against: the `lean_lib` in its
/// lakefile other than `Graph` (works for graph repos made before
/// `project.yaml` existed).
pub fn namespace_of(dir: &Path) -> Result<String> {
    let lake = std::fs::read_to_string(dir.join("lakefile.lean")).with_context(|| format!("no lakefile in {}", dir.display()))?;
    lake.lines()
        .filter_map(|l| l.strip_prefix("lean_lib ")?.strip_suffix(" where"))
        .find(|n| *n != "Graph")
        .map(str::to_string)
        .with_context(|| format!("{}: no interface lean_lib", dir.display()))
}

/// The project settings of an agent workspace (`ref/project.yaml`).
pub fn read_project(ws: &Path) -> Result<Project> {
    Project::load(&ws.join("ref"))
}

/// Write the package files that make a directory build against the fvs
/// library and the snapshot's vocabulary.
pub fn write_lakefile(dir: &Path, paths: &Paths, interface: &Path, project: &Project) -> Result<()> {
    std::fs::create_dir_all(dir.join("Graph"))?;
    let lake = format!(
        r#"import Lake
open Lake DSL

package «graph» where

require fvs from "{fvs}"

lean_lib {ns} where
  srcDir := "{interface}"

@[default_target]
lean_lib Graph where
  globs := #[.andSubmodules `Graph]
{exes}"#,
        fvs = paths.lean_lib().display(),
        ns = project.namespace,
        interface = interface.canonicalize().with_context(|| format!("{}", interface.display()))?.display(),
        exes = NATIVE.iter().map(|n| format!("\nlean_exe fvs{n} where\n  srcDir := \".fvs\"\n  root := `{n}\n")).collect::<String>(),
    );
    std::fs::write(dir.join("lakefile.lean"), lake)?;
    std::fs::copy(paths.lean_lib().join("lean-toolchain"), dir.join("lean-toolchain"))?;
    // `lake build Graph` needs the root module; it imports everything under Graph/.
    std::fs::write(dir.join("Graph.lean"), "")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_main_keeps_eval_order() {
        let m = to_main("import A\n#eval IO.println \"a\"\n#eval do\n  IO.println \"b\"\ndef x := 1\n");
        assert!(m.contains("def fvsStep0 : IO Unit := IO.println \"a\"\ndef fvsStep1 : IO Unit := do\n  IO.println \"b\"\ndef x := 1\n"), "{m}");
        assert!(m.ends_with("def main : IO Unit := do\n  pure ()\n  fvsStep0\n  fvsStep1\n") && !m.contains("#eval"), "{m}");
    }

    #[test]
    fn proved_needs_the_statement_and_the_axioms() {
        let r: Vec<String> = [
            "ok 'Graph.Proofs.a_V1' depends on axioms: [propext]",
            "ok statement Graph.Proofs.a_V1",
            // Right axioms, wrong statement.
            "ok 'Graph.Proofs.b_V1' does not depend on any axioms",
            "FAIL Graph.Proofs.b_V1 must state `...`",
            "ok 'Graph.Proofs.c_V1_false' depends on axioms: [propext]",
            "ok refuted c: Graph.Proofs.c_V1_false",
        ]
        .map(String::from)
        .to_vec();
        let drafts = ["a", "b", "c"].map(String::from);
        assert_eq!(proved(&r, "V1", &drafts), vec!["a"]);
        assert_eq!(refuted(&r), vec!["c"]);
        let r = vec!["ok strengthens n o: Graph.Proofs.n_strengthens".to_string()];
        assert_eq!(implications(&r, "strengthens"), vec![("n".to_string(), "o".to_string())]);
        assert!(implications(&r, "weakens").is_empty());
    }

    #[test]
    fn locked_specs_name_their_draft() {
        let l = Locked { name: "x".into(), pr: 1, index: 2, level: "external".into(), was_proved: false };
        assert_eq!(l.term(), "(Graph.PR01.drafts[2]'(by decide)).spec");
    }

    #[test]
    fn finds_theorems() {
        let src = "namespace Graph.Proofs\ntheorem a_V1 : True := trivial\n  theorem not_top : True := trivial\nprivate theorem b' : True := trivial\n\
namespace PR02\ntheorem helper : True := trivial\nend PR02\ntheorem c_V2 : True := trivial\nend Graph.Proofs\ntheorem outside : True := trivial\n";
        assert_eq!(theorem_names(src), vec!["a_V1", "b'", "PR02.helper", "c_V2"]);
    }

    #[test]
    fn left_out_lines_are_read() {
        let src = "theorem a : True := trivial\n-- left out: allResolved: the new retry loop needs a new invariant\n-- left out: x: short\n";
        let m = left_out(src);
        assert_eq!(m.get("allResolved").map(String::as_str), Some("the new retry loop needs a new invariant"));
        assert!(!m.contains_key("x"));
    }

    #[test]
    fn old_proofs_are_renamed_to_the_new_model() {
        let src = "import Graph.V4\nimport Graph.V3\ntheorem allResolved_V4 : Graph.V4.model.Satisfies x := foo_V4 bar_V41";
        assert_eq!(
            rename_model(src, 4, 5),
            "import Graph.V5\nimport Graph.V3\ntheorem allResolved_V5 : Graph.V5.model.Satisfies x := foo_V5 bar_V41"
        );
    }
}
