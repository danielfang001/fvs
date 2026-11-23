//! `fvs graph`: what each declaration really uses, read from Lean.
//!
//! The nodes are the declarations written in `Graph/` and the model's steps
//! (`Graph.Model.Step.inc`). An edge `a -> b` means `a`'s statement or proof
//! uses `b`, looking through Lean's generated helpers (`inc.match_1`).
//! Nothing here comes from what an agent says it used.

use crate::lean;
use crate::repo::{walk, Repo, LEAN_LIB};
use anyhow::{bail, Result};
use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct Graph {
    /// name -> kind (promise, proof, invariant, lemma, step, model, helper)
    pub nodes: BTreeMap<String, String>,
    pub edges: Vec<(String, String)>,
}

pub fn kind(name: &str) -> &'static str {
    let p = |s: &str| name.starts_with(&format!("{LEAN_LIB}.{s}"));
    if p("Model.Step.") {
        "step"
    } else if p("Promises.") && name.ends_with(".spec") {
        "promise"
    } else if p("Proofs.") && name.ends_with(".holds") {
        "proof"
    } else if p("Inv.") && name.ends_with(".inv") {
        "invariant"
    } else if p("Inv.") {
        "lemma"
    } else if p("Model.") {
        "model"
    } else {
        "helper"
    }
}

/// Constructors of `inductive Step` in Graph/Model.lean.
fn steps(model: &str) -> Vec<String> {
    let re = Regex::new(r"^\s*\|\s*(\w+)").unwrap();
    let mut out = vec![];
    let mut inside = false;
    for l in model.lines() {
        if l.starts_with("inductive Step") {
            inside = true;
            continue;
        }
        if inside {
            if let Some(c) = re.captures(l) {
                out.push(format!("{LEAN_LIB}.Model.Step.{}", &c[1]));
            } else if !l.trim().is_empty() && !l.trim_start().starts_with("/--") && !l.trim_start().starts_with("--") && !l.starts_with("  ") {
                break;
            }
        }
    }
    out
}

pub fn graph(repo: &Repo, broken_modules: &BTreeSet<String>) -> Result<Graph> {
    let dir = repo.lean();
    let mut files = vec![];
    walk(&repo.graph(), &mut files);
    let mut modules = vec![];
    let mut names = vec![];
    for f in &files {
        let rel = f.strip_prefix(&dir)?.display().to_string();
        let m = lean::module_of(&rel);
        if broken_modules.contains(&m) {
            continue;
        }
        let src = std::fs::read_to_string(f)?;
        for (_, k, n) in lean::decls(&src) {
            if k != "example" && !n.starts_with('(') {
                names.push(n);
            }
        }
        if rel == format!("{LEAN_LIB}/Model.lean") {
            names.extend(steps(&src));
        }
        modules.push(m);
    }
    if modules.is_empty() {
        bail!("nothing built to read a graph from");
    }
    let ns = &repo.project.namespace;
    let list = names.iter().map(|n| format!("`{n}")).collect::<Vec<_>>().join(", ");
    let src = format!(
        r#"import Lean
{imports}

open Lean Elab Command in
#eval show CommandElabM Unit from do
  let env ← getEnv
  let names : Array Name := #[{list}]
  let listed : NameSet := names.foldl (fun s n => s.insert n) {{}}
  let ours (n : Name) : Bool := (`{lib}).isPrefixOf n || (`{ns}).isPrefixOf n
  for n in names do
    if env.contains n then
      IO.println s!"@@node {{n}}"
      let mut seen : NameSet := {{}}
      let mut todo : List Name := ((env.find? n).map (·.getUsedConstantsAsSet.toList)).getD []
      let mut fuel := 100000
      while fuel > 0 do
        fuel := fuel - 1
        match todo with
        | [] => fuel := 0
        | m :: rest =>
          todo := rest
          if seen.contains m || m == n then continue
          seen := seen.insert m
          if listed.contains m then
            IO.println s!"@@edge {{n}} {{m}}"
          else if ours m then
            todo := ((env.find? m).map (·.getUsedConstantsAsSet.toList)).getD [] ++ todo
"#,
        imports = modules.iter().map(|m| format!("import {m}")).collect::<Vec<_>>().join("\n"),
        lib = LEAN_LIB,
    );
    std::fs::write(dir.join("FvsGraph.lean"), src)?;
    let out = lean::elaborate(&dir, "FvsGraph.lean")?;
    let mut g = Graph { nodes: BTreeMap::new(), edges: vec![] };
    for l in out.lines() {
        if let Some(i) = l.find("@@node ") {
            let n = l[i + 7..].trim().to_string();
            g.nodes.insert(n.clone(), kind(&n).into());
        } else if let Some(i) = l.find("@@edge ") {
            let mut it = l[i + 7..].split_whitespace();
            if let (Some(a), Some(b)) = (it.next(), it.next()) {
                g.edges.push((a.into(), b.into()));
            }
        }
    }
    if g.nodes.is_empty() {
        bail!("Lean printed no graph:\n{}", out.lines().take(20).collect::<Vec<_>>().join("\n"));
    }
    Ok(g)
}

impl Graph {
    pub fn uses(&self, n: &str) -> Vec<&str> {
        self.edges.iter().filter(|e| e.0 == n).map(|e| e.1.as_str()).collect()
    }
    pub fn used_by(&self, n: &str) -> Vec<&str> {
        self.edges.iter().filter(|e| e.1 == n).map(|e| e.0.as_str()).collect()
    }
    /// Everything that depends on `n`, directly or not.
    pub fn dependents(&self, n: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut todo = vec![n.to_string()];
        while let Some(x) = todo.pop() {
            for d in self.used_by(&x) {
                if out.insert(d.to_string()) {
                    todo.push(d.to_string());
                }
            }
        }
        out
    }
    /// Text: per promise, its proof, invariants, lemmas and the steps they cover.
    pub fn render(&self) -> String {
        let mut s = String::new();
        let short = |n: &str| n.strip_prefix(&format!("{LEAN_LIB}.")).unwrap_or(n).to_string();
        for (p, _) in self.nodes.iter().filter(|(_, k)| *k == "promise") {
            s.push_str(&format!("{}\n", short(p)));
            for proof in self.used_by(p).into_iter().filter(|n| kind(n) == "proof") {
                s.push_str(&format!("  proved by {}\n", short(proof)));
                for inv in self.uses(proof).into_iter().filter(|n| kind(n) == "invariant") {
                    s.push_str(&format!("    from invariant {}\n", short(inv)));
                    for l in self.uses(inv).into_iter().filter(|n| kind(n) == "lemma") {
                        let st: Vec<String> = self.uses(l).into_iter().filter(|n| kind(n) == "step").map(|n| n.rsplit('.').next().unwrap().to_string()).collect();
                        let about = if st.is_empty() { String::new() } else { format!("  (step {})", st.join(", ")) };
                        s.push_str(&format!("      {}{about}\n", short(l)));
                    }
                }
            }
        }
        for (st, _) in self.nodes.iter().filter(|(_, k)| *k == "step") {
            let lemmas: Vec<String> = self.used_by(st).into_iter().filter(|n| kind(n) == "lemma").map(short).collect();
            // A promise rests on a step through its proof.
            let promises: Vec<String> = self
                .dependents(st)
                .into_iter()
                .filter(|n| kind(n) == "proof")
                .map(|n| n.trim_start_matches(&format!("{LEAN_LIB}.Proofs.")).trim_end_matches(".holds").to_string())
                .collect();
            s.push_str(&format!(
                "step {}: lemmas {}; promises resting on it {}\n",
                st.rsplit('.').next().unwrap(),
                if lemmas.is_empty() { "none".into() } else { lemmas.join(", ") },
                if promises.is_empty() { "none".into() } else { promises.join(", ") }
            ));
        }
        s
    }
}
