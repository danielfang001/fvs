//! `fvs check`: compile everything, then check every promise.
//!
//! 1. `lake build`. Old proofs are reused as they are: whatever still compiles
//!    on the edited model costs nothing. What fails is listed by declaration
//!    (`Graph.Inv.Count.reset`), and what didn't build because an import
//!    failed is listed as blocked.
//! 2. One generated file, `FvsCheck.lean`, checks per promise: its proof states
//!    exactly `model.Satisfies spec` and uses only the standard axioms; a
//!    bounded search over `Graph.Model.checks` finds no breaking run; and for
//!    a new promise, its forbidden run is well-formed and forbidden, and its
//!    good run is a run of the model the promise allows.
//! 3. A breaking run is re-checked by the kernel (`Witness.fails ... := by decide`)
//!    in `FvsCheck2.lean`.

use crate::lean::{self, Diag};
use crate::repo::{OpenPr, Repo, LEAN_LIB};
use anyhow::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const ALLOWED_AXIOMS: [&str; 3] = ["propext", "Classical.choice", "Quot.sound"];
const BUDGET: u32 = 500_000;
/// Small cases read from `checks`; agents write 2 or 3.
const MAX_CASES: usize = 6;
/// Time limit for the small-case search, unless FVS_SEARCH_SECONDS says otherwise.
const SEARCH_SECONDS: u64 = 300;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Broken {
    pub name: String,
    pub file: String,
    pub line: u32,
    pub msg: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Proof {
    Proved,
    Missing,
    /// The proof file has errors.
    Broken,
    /// Something it imports failed to build.
    Blocked { by: String },
    /// Compiles, but states something else or uses a bad axiom.
    Rejected { why: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Bounded {
    /// No breaking run in any small case.
    Ok { cases: Vec<String>, complete: bool },
    Counterexample { config: String, steps: String, confirmed: bool },
    NotRun { why: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PromiseResult {
    pub name: String,
    /// Not locked yet: made by this PR (or a declared change of a locked one).
    pub new: bool,
    pub since: Option<u32>,
    pub proof: Proof,
    pub bounded: Bounded,
    /// For new promises: problems with its examples. Empty means fine.
    pub examples: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub pr: u32,
    pub tree: String,
    /// Errors in the model, or "missing".
    pub model: Vec<String>,
    pub broken: Vec<Broken>,
    /// Module -> the failed module it waits on.
    pub blocked: BTreeMap<String, String>,
    pub promises: Vec<PromiseResult>,
    /// Locked promises whose file changed or vanished without `fvs change`.
    pub undeclared: Vec<String>,
    pub hygiene: Vec<String>,
    /// Build errors outside Graph/ (interface, lakefile).
    pub other: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    Merge { notes: Vec<String> },
    Stop { reasons: Vec<String> },
    /// The checks can't decide yet; these must be fixed first.
    NeedsWork { todo: Vec<String> },
}

pub fn check(repo: &Repo, pr: &OpenPr) -> Result<Report> {
    let dir = repo.lean();
    let mut r = Report { pr: pr.pr, tree: repo.tree_hash()?, ..Default::default() };
    r.hygiene = hygiene(repo, &pr.base)?;

    let b = lean::build(&dir)?;
    let mut modules = vec![];
    for sub in ["", "Inv", "Promises", "Examples", "Proofs"] {
        let mut files = vec![];
        crate::repo::walk(&repo.graph().join(sub), &mut files);
        for f in files {
            let rel = f.strip_prefix(&dir).unwrap().to_string_lossy().to_string();
            if sub.is_empty() && rel.matches('/').count() > 1 {
                continue;
            }
            modules.push(lean::module_of(&rel));
        }
    }
    modules.sort();
    modules.dedup();
    let imports = lean::imports(&dir, &modules);
    let mut failed = b.failed.clone();
    // A module with a `sorry` builds, but counts as failed.
    for d in &b.diags {
        if !d.error && d.msg.contains("declaration uses 'sorry'") {
            failed.insert(lean::module_of(&d.file));
        }
    }
    r.blocked = lean::blocked(&imports, &failed);
    for d in b.diags.iter().filter(|d| d.error || d.msg.contains("declaration uses 'sorry'")) {
        if !d.file.starts_with(&format!("{LEAN_LIB}/")) {
            r.other.push(format!("{}:{}: {}", d.file, d.line, first_line(&d.msg)));
            continue;
        }
        let src = std::fs::read_to_string(dir.join(&d.file)).unwrap_or_default();
        let ds = lean::decls(&src);
        let name = lean::owner(&ds, d.line).map(|o| o.2.clone()).unwrap_or_else(|| "(imports)".into());
        if d.file == format!("{LEAN_LIB}/Model.lean") {
            r.model.push(format!("{}: {}", name, first_line(&d.msg)));
        }
        if !r.broken.iter().any(|x| x.name == name) {
            r.broken.push(Broken { name, file: d.file.clone(), line: d.line, msg: d.msg.clone() });
        }
    }
    if !b.ok && b.diags.iter().all(|d| !d.error) && failed.is_empty() {
        r.other.push(format!("lake build failed:\n{}", b.tail));
    }
    let model_mod = format!("{LEAN_LIB}.Model");
    let ns = &repo.project.namespace;
    if !repo.project.has_vocabulary(&dir) {
        r.model.push(format!("no event vocabulary yet: write {ns}/Events.lean and {ns}/WF.lean (see `fvs2 guide`)"));
    }
    if !modules.contains(&model_mod) {
        r.model.push("missing: write Graph/Model.lean".into());
    } else if failed.contains(&model_mod) && r.model.is_empty() {
        r.model.push("does not build".into());
    }
    let model_ok = r.model.is_empty() && !r.blocked.contains_key(&model_mod);

    // Promises: locked ones and the files now present.
    let locks = repo.locks()?;
    // A change counts only if its quote is really in the ticket (the state file
    // is in the agent's folder, so it is checked again here).
    let declared: BTreeSet<&str> = pr.changes.iter().filter(|c| quote_ok(&pr.ticket, &c.quote)).map(|c| c.promise.as_str()).collect();
    let present = repo.names("Promises");
    for (name, lock) in &locks {
        let changed = repo.promise_hash(name).as_deref() != Some(lock.hash.as_str());
        if changed && !declared.contains(name.as_str()) {
            r.undeclared.push(if present.contains(name) { format!("{name} changed") } else { format!("{name} removed") });
        }
    }
    let ok_mod = |m: &str| modules.contains(&m.to_string()) && !failed.contains(m) && !r.blocked.contains_key(m);
    let mut gen = Gen::default();
    gen.line(&format!("import {}.WF", repo.project.namespace));
    if model_ok {
        gen.line(&format!("import {model_mod}"));
    }
    let mut results = vec![];
    // Promises the small-case search covers: (name, module).
    let mut searched: Vec<(String, String)> = vec![];
    for name in &present {
        let lock = locks.get(name);
        let new = lock.is_none() || declared.contains(name.as_str());
        let pm = format!("{LEAN_LIB}.Promises.{name}");
        let proof_mod = format!("{LEAN_LIB}.Proofs.{name}");
        let ex_mod = format!("{LEAN_LIB}.Examples.{name}");
        let proof = if !modules.contains(&proof_mod) {
            Proof::Missing
        } else if let Some(by) = r.blocked.get(&proof_mod) {
            Proof::Blocked { by: by.clone() }
        } else if failed.contains(&proof_mod) {
            Proof::Broken
        } else {
            Proof::Proved // confirmed below
        };
        let mut examples = vec![];
        if !ok_mod(&pm) {
            examples.push(format!("{pm} does not build"));
        } else {
            gen.import(&pm);
            if proof == Proof::Proved {
                gen.import(&proof_mod);
                gen.section(name, "proof");
                gen.line(&format!("example : {model_mod}.model.Satisfies {pm}.spec := {proof_mod}.holds"));
                gen.line(&format!("#print axioms {proof_mod}.holds"));
            }
            if model_ok {
                searched.push((name.clone(), pm.clone()));
            }
            if new {
                gen.section(name, "bad");
                let ns = &repo.project.namespace;
                gen.line(&format!("#eval IO.println s!\"@@bad {name} {{decide ({ns}.WF {pm}.bad.1)}} {{decide ({pm}.spec.holds {pm}.bad.1 {pm}.bad.2)}}\""));
                if !modules.contains(&ex_mod) {
                    examples.push(format!("no good example: write Graph/Examples/{name}.lean with `good : Config × List Step`"));
                } else if !ok_mod(&ex_mod) || !model_ok {
                    examples.push(format!("{ex_mod} does not build"));
                } else {
                    gen.import(&ex_mod);
                    gen.section(name, "good");
                    gen.line(&format!(
                        "#eval show IO Unit from do\n  let o : Option (List {ns}.Event × Bool) := Fvs.Model.outcome {model_mod}.model {ex_mod}.good.1 {ex_mod}.good.2\n  match o with\n  | some (evs, done) => IO.println s!\"@@good {name} run {{decide ({pm}.spec.holds evs done)}}\"\n  | none => IO.println \"@@good {name} norun\""
                    ));
                }
            }
        }
        results.push(PromiseResult {
            name: name.clone(),
            new,
            since: lock.map(|l| l.since),
            proof,
            bounded: Bounded::NotRun { why: if model_ok { "promise does not build".into() } else { "the model does not build".into() } },
            examples,
        });
    }

    // Run the generated checks.
    let mut out = gen.run(&dir, "FvsCheck.lean")?;

    // The small-case search: one pass over the runs checks every promise, one
    // Lean command per small case, under a time limit. A promise the search
    // didn't reach in time counts like one whose budget ran out.
    let mut search_note: Option<String> = None;
    if !searched.is_empty() {
        let ns = &repo.project.namespace;
        let mut g = Gen::default();
        g.line(&format!("import {model_mod}"));
        for (_, pm) in &searched {
            g.import(pm);
        }
        let specs = searched.iter().map(|(_, pm)| format!("{pm}.spec")).collect::<Vec<_>>().join(", ");
        let names = searched.iter().map(|(n, _)| format!("\"{n}\"")).collect::<Vec<_>>().join(", ");
        g.section("search", "setup");
        g.line(&format!("def fvsSpecs : Array (Fvs.Spec {ns}.Event) := #[{specs}]\ndef fvsNames : Array String := #[{names}]"));
        for i in 0..MAX_CASES {
            g.section("search", &format!("case {i}"));
            g.line(&format!(
                "#eval show IO Unit from do\n  match {model_mod}.checks[{i}]? with\n  | none => pure ()\n  | some (c, d) =>\n    let c : {model_mod}.Config := c\n    let rs : Array (Fvs.Model.BudgetResult {model_mod}.Step) := Fvs.Model.boundedManyWithin {model_mod}.model fvsSpecs c d {BUDGET}\n    for (n, r) in fvsNames.zip rs do\n      match r.counterexample with\n      | some st => IO.println s!\"@@bounded {{n}} cex {{(repr c).pretty 100000}} @@ {{(repr st).pretty 100000}}\"\n      | none => IO.println s!\"@@bounded {{n}} ok {{(repr c).pretty 100000}} @@ depth {{d}}, {{r.explored}} runs{{if r.complete then \"\" else \" (budget ran out)\"}}\""
            ));
        }
        let secs = std::env::var("FVS_SEARCH_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(SEARCH_SECONDS);
        let (o, timed_out) = g.run_for(&dir, "FvsCheckSearch.lean", secs)?;
        if timed_out {
            search_note = Some(format!("search ran out of time ({secs} s)"));
        }
        for (sec, e) in o.errors {
            out.errors.push((sec, e));
        }
        out.text.push('\n');
        out.text.push_str(&o.text);
    }
    let mut cexs = vec![];
    for p in results.iter_mut() {
        let n = &p.name;
        if p.proof == Proof::Proved {
            if let Some(e) = out.errors.iter().find(|(sec, _)| sec == &format!("{n} proof")) {
                p.proof = Proof::Rejected { why: format!("the proof does not state `model.Satisfies spec`: {}", first_line(&e.1)) };
            } else {
                let ax = axioms(&out.text, &format!("{LEAN_LIB}.Proofs.{n}.holds"));
                match ax {
                    None => p.proof = Proof::Rejected { why: "no axiom report".into() },
                    Some(a) => {
                        let bad: Vec<&String> = a.iter().filter(|x| !ALLOWED_AXIOMS.contains(&x.as_str())).collect();
                        if !bad.is_empty() {
                            p.proof = Proof::Rejected { why: format!("uses {}", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")) };
                        }
                    }
                }
            }
        }
        let lines: Vec<&str> = tagged(&out.text, &format!("@@bounded {n} "));
        if let Some(c) = lines.iter().find(|l| l.contains(" cex ")) {
            let rest = c.splitn(4, ' ').nth(3).unwrap_or("");
            let (config, steps) = rest.split_once(" @@ ").unwrap_or((rest, ""));
            p.bounded = Bounded::Counterexample { config: config.into(), steps: steps.into(), confirmed: false };
            cexs.push((n.clone(), config.to_string(), steps.to_string()));
        } else if let Some(e) = out.errors.iter().find(|(sec, _)| sec.starts_with("search ")).filter(|_| searched.iter().any(|s| &s.0 == n)) {
            p.bounded = Bounded::NotRun { why: first_line(&e.1) };
        } else if !lines.is_empty() || (search_note.is_some() && searched.iter().any(|s| &s.0 == n)) {
            let mut cases: Vec<String> = lines.iter().map(|l| l.splitn(4, ' ').nth(3).unwrap_or("").replace(" @@ ", ": ")).collect();
            if let Some(note) = &search_note {
                cases.push(note.clone());
            }
            let complete = search_note.is_none() && !cases.iter().any(|c| c.contains("budget ran out"));
            p.bounded = Bounded::Ok { cases, complete };
        }
        if p.new {
            match tagged(&out.text, &format!("@@bad {n} ")).first() {
                Some(l) => {
                    let f: Vec<&str> = l.split(' ').collect();
                    if f.get(2) != Some(&"true") {
                        p.examples.push("the forbidden run `bad` is not well-formed".into());
                    }
                    if f.get(3) != Some(&"false") {
                        p.examples.push("the promise allows its forbidden run `bad`: it may forbid nothing".into());
                    }
                }
                None if p.examples.is_empty() => {
                    let e = out.errors.iter().find(|(sec, _)| sec == &format!("{n} bad")).map(|e| first_line(&e.1)).unwrap_or_default();
                    p.examples.push(format!("could not check `bad`: {e}"));
                }
                None => {}
            }
            if let Some(l) = tagged(&out.text, &format!("@@good {n} ")).first() {
                if l.ends_with("norun") {
                    p.examples.push("the good example is not a run of the model (a step is not enabled)".into());
                } else if !l.ends_with("true") {
                    p.examples.push("the promise forbids its own good example".into());
                }
            } else if let Some(e) = out.errors.iter().find(|(sec, _)| sec == &format!("{n} good")) {
                p.examples.push(format!("could not check `good`: {}", first_line(&e.1)));
            }
        }
    }

    // Kernel-check each breaking run.
    if !cexs.is_empty() {
        let mut g2 = Gen::default();
        g2.line(&format!("import {model_mod}"));
        for (n, _, _) in &cexs {
            g2.import(&format!("{LEAN_LIB}.Promises.{n}"));
        }
        for (n, c, s) in &cexs {
            g2.section(n, "witness");
            g2.line(&format!(
                "example : Fvs.Witness.fails {model_mod}.model {LEAN_LIB}.Promises.{n}.spec ({c} : {model_mod}.Config) ({s} : List {model_mod}.Step) = true := by decide"
            ));
        }
        let o2 = g2.run(&dir, "FvsCheck2.lean")?;
        for p in results.iter_mut() {
            if let Bounded::Counterexample { confirmed, .. } = &mut p.bounded {
                *confirmed = !o2.errors.iter().any(|(sec, _)| sec == &format!("{} witness", p.name));
            }
        }
    }
    r.promises = results;
    Ok(r)
}

pub fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// A change's quote must be a sentence copied from the ticket.
pub fn quote_ok(ticket: &str, quote: &str) -> bool {
    quote.trim().len() >= 10 && normalize(ticket).contains(&normalize(quote))
}

/// What the checks say about the PR.
pub fn verdict(r: &Report, pr: &OpenPr) -> Verdict {
    let mut todo = vec![];
    let mut stop = vec![];
    let mut notes = vec![];
    for m in &r.model {
        todo.push(format!("model: {m}"));
    }
    for o in &r.other {
        todo.push(o.clone());
    }
    for h in &r.hygiene {
        todo.push(format!("not allowed: {h}"));
    }
    for u in &r.undeclared {
        todo.push(format!("locked promise {u}: undo it, or declare it with `fvs change {} --quote \"<ticket sentence>\"`", u.split(' ').next().unwrap_or("")));
    }
    for c in &pr.changes {
        if c.judge.as_deref().is_some_and(|j| j.starts_with("no")) {
            stop.push(format!("change to {} not supported by the ticket: {}", c.promise, c.judge.as_deref().unwrap_or("")));
        }
    }
    for p in &r.promises {
        for e in &p.examples {
            todo.push(format!("{}: {e}", p.name));
        }
        match &p.bounded {
            Bounded::Counterexample { config, steps, confirmed } => stop.push(format!(
                "{} {}: breaks on {config} with steps {steps}{}",
                if p.new { "new promise" } else { "promise" },
                p.name,
                if *confirmed { " (kernel-checked)" } else { " (found by search, not kernel-checked)" }
            )),
            Bounded::NotRun { why } if r.model.is_empty() => todo.push(format!("{}: bounded check did not run: {why}", p.name)),
            _ => {}
        }
        match &p.proof {
            Proof::Proved => {}
            Proof::Rejected { why } => todo.push(format!("{}: proof rejected: {why}", p.name)),
            // A new promise comes with its proof. Only an old proof that a PR
            // broke may fall back to the small-case check.
            _ if p.new && !matches!(p.bounded, Bounded::Counterexample { .. }) => {
                todo.push(format!("{}: a new promise needs a proof (Graph/Proofs/{}.lean, `theorem holds`)", p.name, p.name))
            }
            _ if matches!(p.bounded, Bounded::Ok { .. }) => notes.push(format!("{}: checked on small cases only, not proved", p.name)),
            _ => {}
        }
    }
    if !stop.is_empty() {
        Verdict::Stop { reasons: stop }
    } else if !todo.is_empty() {
        Verdict::NeedsWork { todo }
    } else {
        Verdict::Merge { notes }
    }
}

fn hygiene(repo: &Repo, base: &str) -> Result<Vec<String>> {
    let re = Regex::new(r"\b(sorry|admit|native_decide|implemented_by|extern|unsafe|debug\.skipKernelTC)\b|^\s*axiom\s").unwrap();
    let mut files = vec![];
    crate::repo::walk(&repo.graph(), &mut files);
    crate::repo::walk(&repo.lean().join(&repo.project.namespace), &mut files);
    let mut out = vec![];
    for f in files {
        let src = std::fs::read_to_string(&f)?;
        let rel = f.strip_prefix(repo.lean()).unwrap().display().to_string();
        let mut in_comment = 0usize;
        for (i, l) in src.lines().enumerate() {
            let code = strip_comments(l, &mut in_comment);
            if let Some(m) = re.find(&code) {
                out.push(format!("{rel}:{}: `{}`", i + 1, m.as_str().trim()));
            }
        }
    }
    // The interface may only grow: every old line stays, in order, and the
    // definition of WF stays exactly as it was.
    let ns = &repo.project.namespace;
    for f in [format!("{ns}/Events.lean"), format!("{ns}/WF.lean"), "project.yaml".to_string()] {
        let old = repo.git(&["show", &format!("{base}:{f}")]).unwrap_or_default();
        let new = std::fs::read_to_string(repo.lean().join(&f)).unwrap_or_default();
        if let Some(l) = first_missing(&old, &new) {
            out.push(format!("{f}: the interface may only grow, but this line was changed or removed: `{l}`"));
        }
        if f.ends_with("WF.lean") && !old.trim().is_empty() && wf_def(&old) != wf_def(&new) {
            out.push(format!("{f}: `def WF` must stay as it is; add cases to its helpers instead"));
        }
    }
    for f in ["lakefile.lean", "lean-toolchain"] {
        let base = repo.git(&["show", &format!("pr-0:{f}")]).unwrap_or_default();
        if std::fs::read_to_string(repo.lean().join(f)).unwrap_or_default() != base {
            out.push(format!("{f} was edited"));
        }
    }
    Ok(out)
}

fn nonblank(s: &str) -> Vec<&str> {
    s.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect()
}

/// The first line of `old` that is not kept, in order, in `new`.
fn first_missing<'a>(old: &'a str, new: &str) -> Option<&'a str> {
    let n = nonblank(new);
    let mut j = 0;
    for l in nonblank(old) {
        while j < n.len() && n[j] != l {
            j += 1;
        }
        if j == n.len() {
            return Some(l);
        }
        j += 1;
    }
    None
}

/// The text of `def WF` up to the next top-level line.
fn wf_def(src: &str) -> String {
    let mut out = vec![];
    let mut inside = false;
    for l in src.lines() {
        if l.starts_with("def WF") {
            inside = true;
        } else if inside && !l.starts_with(' ') && !l.trim().is_empty() {
            break;
        }
        if inside {
            out.push(l.trim_end());
        }
    }
    out.join("\n").trim_end().to_string()
}

/// Code of one line without `--` comments and `/- -/` blocks (tracking depth).
fn strip_comments(l: &str, depth: &mut usize) -> String {
    let mut out = String::new();
    let b: Vec<char> = l.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if *depth > 0 {
            if b[i] == '-' && b.get(i + 1) == Some(&'/') {
                *depth -= 1;
                i += 2;
            } else if b[i] == '/' && b.get(i + 1) == Some(&'-') {
                *depth += 1;
                i += 2;
            } else {
                i += 1;
            }
        } else if b[i] == '/' && b.get(i + 1) == Some(&'-') {
            *depth += 1;
            i += 2;
        } else if b[i] == '-' && b.get(i + 1) == Some(&'-') {
            break;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// Lines carrying `prefix` (Lean may put a position in front), from the prefix on.
fn tagged<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    text.lines().filter_map(|l| l.find(prefix).map(|i| l[i..].trim_end())).collect()
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").to_string()
}

/// `#print axioms` output for `name`: the axiom list, empty if none.
fn axioms(text: &str, name: &str) -> Option<Vec<String>> {
    for l in text.lines() {
        if l.contains(&format!("'{name}' does not depend on any axioms")) {
            return Some(vec![]);
        }
        if let Some(rest) = l.split_once(&format!("'{name}' depends on axioms: [")) {
            let inner = rest.1.trim_end_matches(']');
            return Some(inner.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect());
        }
    }
    None
}

/// A generated Lean file whose sections are named, so errors map back.
#[derive(Default)]
struct Gen {
    imports: Vec<String>,
    body: Vec<String>,
    /// (first line in body, section name)
    sections: Vec<(usize, String)>,
}

struct GenOut {
    text: String,
    /// (section, message) of each error.
    errors: Vec<(String, String)>,
}

impl Gen {
    fn import(&mut self, m: &str) {
        let l = format!("import {m}");
        if !self.imports.contains(&l) {
            self.imports.push(l);
        }
    }
    fn line(&mut self, l: &str) {
        if l.starts_with("import ") {
            self.import(&l[7..]);
        } else {
            self.body.extend(l.lines().map(String::from));
        }
    }
    fn section(&mut self, name: &str, kind: &str) {
        self.sections.push((self.body.len(), format!("{name} {kind}")));
    }
    fn run(&self, dir: &std::path::Path, file: &str) -> Result<GenOut> {
        let text = self.write(dir, file)?;
        let out = lean::elaborate(dir, file)?;
        Ok(self.read(&text, out))
    }
    /// `run` with a time limit; the bool says whether time ran out.
    fn run_for(&self, dir: &std::path::Path, file: &str, secs: u64) -> Result<(GenOut, bool)> {
        let text = self.write(dir, file)?;
        let (out, timed_out) = lean::elaborate_for(dir, file, secs)?;
        Ok((self.read(&text, out), timed_out))
    }
    fn write(&self, dir: &std::path::Path, file: &str) -> Result<String> {
        let text = format!("{}\n\n{}\n", self.imports.join("\n"), self.body.join("\n"));
        std::fs::write(dir.join(file), &text)?;
        Ok(text)
    }
    fn read(&self, _text: &str, out: String) -> GenOut {
        let head = self.imports.len() + 1;
        let lines: Vec<&str> = out.lines().collect();
        let errors = lean::parse_diags(&lines)
            .into_iter()
            .filter(|d: &Diag| d.error)
            .map(|d| {
                let body_line = (d.line as usize).saturating_sub(head + 1);
                let sec = self.sections.iter().filter(|s| s.0 <= body_line).last().map(|s| s.1.clone()).unwrap_or_else(|| "imports".into());
                (sec, d.msg)
            })
            .collect();
        GenOut { text: out, errors }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_axioms() {
        let t = "'Graph.Proofs.A.holds' depends on axioms: [propext, sorryAx]\n'Graph.Proofs.B.holds' does not depend on any axioms\n";
        assert_eq!(axioms(t, "Graph.Proofs.A.holds").unwrap(), vec!["propext", "sorryAx"]);
        assert_eq!(axioms(t, "Graph.Proofs.B.holds").unwrap(), Vec::<String>::new());
        assert!(axioms(t, "Graph.Proofs.C.holds").is_none());
    }

    #[test]
    fn interface_may_only_grow() {
        let old = "inductive Ext where\n  | a\n  | b\n";
        assert_eq!(first_missing(old, "inductive Ext where\n  | a\n  /-- new -/\n  | c\n  | b\n"), None);
        assert_eq!(first_missing(old, "inductive Ext where\n  | b\n"), Some("  | a"));
        let wf = "def wf : Nat := 1\n\ndef WF (e : Nat) : Prop := wf = e\n\ninstance : X := y\n";
        assert_eq!(wf_def(wf), "def WF (e : Nat) : Prop := wf = e");
        assert_ne!(wf_def(wf), wf_def(&wf.replace("wf = e", "True")));
    }

    #[test]
    fn comments_are_not_code() {
        let mut d = 0;
        assert_eq!(strip_comments("theorem x := by simp -- not sorry", &mut d).trim(), "theorem x := by simp");
        assert_eq!(strip_comments("/-- a doc that says sorry -/ def y", &mut d).trim(), "def y");
        assert_eq!(strip_comments("/- open", &mut d), "");
        assert_eq!(d, 1);
        assert_eq!(strip_comments("still sorry -/ done", &mut d).trim(), "done");
    }
}
