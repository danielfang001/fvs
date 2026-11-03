//! The check tool: what an agent runs while it works (`fvs check <kind>`),
//! and what the engine runs again on the final files.
//!
//! Every line of the report starts with `ok`, `FAIL` or `info`. A stage is
//! done when its report has no `FAIL`.

use anyhow::{bail, Context, Result};
use fvs_core::Paths;
use fvs_lean::hygiene;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const IMPORTS: &[&str] = &["Fvs", "Toolq", "Graph"];

/// Bounded checks while drafting: depth and budget (run prefixes) per config.
pub const DEPTH: u32 = 14;
pub const BUDGET: u64 = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Model,
    Specs,
    Proofs,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Model => "model",
            Kind::Specs => "specs",
            Kind::Proofs => "proofs",
        }
    }
    pub fn parse(s: &str) -> Result<Kind> {
        Ok(match s {
            "model" => Kind::Model,
            "specs" => Kind::Specs,
            "proofs" => Kind::Proofs,
            _ => bail!("check kind must be model, specs or proofs"),
        })
    }
}

/// A Lean package directory holding `Graph/` (an agent workspace or the graph repo).
pub struct Pkg<'a> {
    pub paths: &'a Paths,
    pub dir: &'a Path,
    pub pr: u32,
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
    fn module(p: &Path, dir: &Path) -> String {
        p.strip_prefix(dir).unwrap().with_extension("").to_string_lossy().replace('/', ".")
    }

    /// Run a command in the package under the memory cap.
    pub fn lean(&self, cmd: &str, timeout: Duration) -> Result<(bool, String)> {
        let out = Command::new("python3")
            .arg(self.paths.memcap())
            .args(["--gb", "4", "--timeout", &timeout.as_secs().to_string(), "--"])
            .arg(format!("cd '{}' && {cmd} 2>&1", self.dir.display()))
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        Ok((out.status.success(), text))
    }

    /// Compile one module; report its errors.
    fn build(&self, module: &str) -> Result<Vec<String>> {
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
        // `lean` runs from inside the package directory.
        self.lean(&format!("lake env lean '.fvs/{name}.lean'"), timeout)
    }
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Text checks on every Lean file under Graph/.
fn hygiene_all(dir: &Path) -> Result<Vec<String>> {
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
                for problem in hygiene::check_text(&std::fs::read_to_string(&p)?, IMPORTS) {
                    out.push(format!("FAIL {rel}: {problem}"));
                }
            }
        }
    }
    Ok(out)
}

pub fn run(pkg: &Pkg, kind: Kind) -> Result<Vec<String>> {
    let mut out = hygiene_all(pkg.dir)?;
    if !out.is_empty() {
        return Ok(out);
    }
    match kind {
        Kind::Model => check_model(pkg, &mut out)?,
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

fn check_model(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
    let f = pkg.model_file();
    if !need(&f, out) {
        return Ok(());
    }
    let text = std::fs::read_to_string(&f)?;
    if !(text.contains("-- @obs begin") && text.contains("-- @obs end")) {
        out.push("FAIL the observation function must sit between `-- @obs begin` and `-- @obs end`".into());
    }
    let mut errs = pkg.build(&Pkg::module(&f, pkg.dir))?;
    if errs.is_empty() {
        // The check below imports WF, which the model may not import itself.
        errs = pkg.build("Toolq.WF")?;
    }
    if !errs.is_empty() {
        out.extend(errs);
        return Ok(());
    }
    let v = pkg.v();
    let src = format!(
        r#"import Graph.{v}
import Toolq.WF
open Fvs Toolq
def wfSpec : Spec Event := {{ holds := fun evs _ => WF evs, dec := fun _ _ => inferInstance }}
#eval IO.println ("meta " ++ Graph.{v}.modelMeta.json)
#eval do
  for c in Graph.{v}.configs do
    let r := Graph.{v}.model.boundedWithin wfSpec c {DEPTH} {BUDGET}
    let cex := r.counterexample.map fun (l : List Graph.{v}.Step) => l.map (@reprStr Graph.{v}.Step _)
    IO.println s!"wf {{@reprStr Graph.{v}.Config _ c}} | cex {{cex}} | explored {{r.explored}} | complete {{r.complete}}"
"#
    );
    let (ok, text) = pkg.eval("CheckModel", &src, Duration::from_secs(900))?;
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
                out.push(format!("FAIL a run of the model breaks WF (the event rules in ref/Toolq/WF.lean): {line}"));
            }
        }
    }
    Ok(())
}

fn check_specs(pkg: &Pkg, out: &mut Vec<String>) -> Result<()> {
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
    let src = format!(
        r#"import Graph.Examples.{k}
open Fvs Toolq
#eval IO.println ("drafts " ++ jsonList (Graph.{k}.drafts.map Draft.json))
#eval do
  for l in checkExamples Graph.{v}.model Graph.{k}.drafts Graph.{k}.examples do
    IO.println ("example " ++ l)
#eval Graph.{k}.drafts.forM fun (d : Draft Toolq.Event) =>
  Graph.{v}.configs.forM fun (c : Graph.{v}.Config) => do
    let r := Graph.{v}.model.boundedWithin d.spec c {DEPTH} {BUDGET}
    let cex := r.counterexample.map fun (l : List Graph.{v}.Step) => l.map (@reprStr Graph.{v}.Step _)
    IO.println s!"bounded {{d.name}} | {{@reprStr Graph.{v}.Config _ c}} | cex {{cex}} | explored {{r.explored}} | complete {{r.complete}}"
"#
    );
    let (ok, text) = pkg.eval("CheckSpecs", &src, Duration::from_secs(1800))?;
    if !ok {
        out.push(format!("FAIL could not evaluate drafts and examples (Graph.{k}.drafts, Graph.{k}.examples):\n{}", tail(&text, 30)));
        return Ok(());
    }
    for line in text.lines() {
        if let Some(d) = line.strip_prefix("drafts ") {
            let n = serde_json::from_str::<Vec<serde_json::Value>>(d).map(|v| v.len()).unwrap_or(0);
            if !(3..=5).contains(&n) {
                out.push(format!("FAIL write 3 to 5 drafts, not {n}"));
            }
            out.push(format!("info drafts {d}"));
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
    check_statements(pkg, &names, out)
}

/// The spec of the draft at `index` in `Graph.PR<k>.drafts`, as a Lean term.
/// Specs may be written over caller-visible events and lifted with `.ofExt`;
/// the draft's `spec` field is always the one the model is checked against.
pub fn draft_spec(k: &str, index: usize) -> String {
    format!("(Graph.{k}.drafts[{index}]'(by decide)).spec")
}

/// What a theorem named after a draft must state, given the draft's index in
/// `Graph.PR<k>.drafts`: `<name>_V<k>` proves the draft's spec on the model,
/// `<name>_V<k>_false` refutes it. Without this, a theorem with the right name
/// and any statement (even `True`) would count.
pub fn statement(v: &str, k: &str, index: usize, name: &str, refutes: bool) -> String {
    let spec = draft_spec(k, index);
    if refutes {
        format!("example : ¬ Graph.{v}.model.Satisfies {spec} := Graph.Proofs.{name}_{v}_false")
    } else {
        format!("example : Graph.{v}.model.Satisfies {spec} := Graph.Proofs.{name}_{v}")
    }
}

/// Check that each theorem named after a draft states exactly that draft's
/// spec (or its negation). Reports `ok statement <thm>` or `ok refuted <draft>`.
fn check_statements(pkg: &Pkg, names: &[String], out: &mut Vec<String>) -> Result<()> {
    let (v, k) = (pkg.v(), pkg.prk());
    let src = format!("import Graph.Specs.{k}\nopen Fvs\n#eval IO.println (\"drafts \" ++ jsonList (Graph.{k}.drafts.map fun d => jsonStr d.name))\n");
    let (ok, text) = pkg.eval("CheckDraftNames", &src, Duration::from_secs(600))?;
    let drafts: Option<Vec<String>> = text.lines().find_map(|l| l.strip_prefix("drafts ")).and_then(|j| serde_json::from_str(j).ok());
    let Some(drafts) = drafts.filter(|_| ok) else {
        out.push(format!("FAIL could not read the draft names from Graph.{k}.drafts:\n{}", tail(&text, 20)));
        return Ok(());
    };
    out.push(format!("info draft names {}", serde_json::to_string(&drafts)?));
    // One `example` per line; Lean keeps going after an error, so the error's line says which one failed.
    let mut src = format!("import Graph.Proofs.{k}\nimport Graph.Specs.{k}\nopen Fvs\n");
    let mut checks: Vec<(usize, String, String)> = vec![]; // (line, theorem, draft)
    for (i, d) in drafts.iter().enumerate() {
        for refutes in [false, true] {
            let thm = if refutes { format!("{d}_{v}_false") } else { format!("{d}_{v}") };
            if names.contains(&thm) {
                checks.push((src.lines().count() + 1, thm, d.clone()));
                src.push_str(&statement(&v, &k, i, d, refutes));
                src.push('\n');
            }
        }
    }
    if checks.is_empty() {
        return Ok(());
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
    for (line, thm, d) in checks {
        let refutes = thm.ends_with("_false");
        if unexplained {
            continue;
        }
        if bad_lines.contains(&line) {
            let want = if refutes { format!("¬ Graph.{v}.model.Satisfies <the spec of draft {d}>") } else { format!("Graph.{v}.model.Satisfies <the spec of draft {d}>") };
            out.push(format!("FAIL Graph.Proofs.{thm} must state `{want}`, exactly as the draft's `spec` field"));
        } else if refutes {
            out.push(format!("ok refuted {d}: Graph.Proofs.{thm}"));
        } else {
            out.push(format!("ok statement Graph.Proofs.{thm}"));
        }
    }
    Ok(())
}

/// Drafts the proofs report shows refuted by a checked `<name>_V<k>_false` theorem.
pub fn refuted(report: &[String]) -> Vec<String> {
    report.iter().filter_map(|l| l.strip_prefix("ok refuted ")?.split(':').next().map(str::to_string)).collect()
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

/// Names of `theorem` declarations in a file (column 0, or after `private`).
pub fn theorem_names(src: &str) -> Vec<String> {
    let re = regex::Regex::new(r"(?m)^(?:private\s+)?theorem\s+([A-Za-z_][A-Za-z0-9_'.]*)").unwrap();
    re.captures_iter(src).map(|c| c[1].to_string()).collect()
}

/// `FAIL` lines of a report.
pub fn failures(report: &[String]) -> Vec<&String> {
    report.iter().filter(|l| l.starts_with("FAIL")).collect()
}

/// Write the package files that make a directory build against the fvs
/// library and the snapshot's vocabulary.
pub fn write_lakefile(dir: &Path, paths: &Paths, interface: &Path) -> Result<()> {
    std::fs::create_dir_all(dir.join("Graph"))?;
    let lake = format!(
        r#"import Lake
open Lake DSL

package «graph» where

require fvs from "{fvs}"

lean_lib Toolq where
  srcDir := "{interface}"

@[default_target]
lean_lib Graph where
  globs := #[.andSubmodules `Graph]
"#,
        fvs = paths.lean_lib().display(),
        interface = interface.canonicalize().with_context(|| format!("{}", interface.display()))?.display(),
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
    }

    #[test]
    fn statements_use_the_draft_spec() {
        assert_eq!(
            statement("V1", "PR01", 2, "x", false),
            "example : Graph.V1.model.Satisfies (Graph.PR01.drafts[2]'(by decide)).spec := Graph.Proofs.x_V1"
        );
        assert!(statement("V1", "PR01", 0, "x", true).starts_with("example : ¬ Graph.V1.model.Satisfies"));
    }

    #[test]
    fn finds_theorems() {
        let src = "namespace Graph.Proofs\ntheorem a_V1 : True := trivial\n  theorem not_top : True := trivial\nprivate theorem b' : True := trivial\n";
        assert_eq!(theorem_names(src), vec!["a_V1", "b'"]);
    }
}
