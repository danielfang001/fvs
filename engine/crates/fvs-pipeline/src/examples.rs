//! Each example of a PR's specs as data: its note, whether it is good or bad,
//! its run, and whether the spec did what it should on it.
//!
//! A small Lean program evaluates `Graph.PR<k>.examples` and prints one JSON
//! line per example (`fvs_store::results::ExampleDump`). The pipeline runs it
//! at admission and keeps the lines in the `examples` table. For runs made
//! before that, `fvs export` and `fvs serve` run it on a copy of the run's
//! graph repo (`dump_copy`), so the repo itself is never written.

use anyhow::{bail, Context, Result};
use fvs_core::Paths;
use fvs_store::results::{example_dumps, ExampleDump};
use std::path::Path;
use std::time::Duration;

/// The Lean program for PR `pr`'s examples, run with `lake env lean`.
pub fn lean_src(pr: u32, ns: &str) -> String {
    r#"import Graph.Examples.PRK
open Fvs
def fvsWide {α} [Repr α] (a : α) : String := (repr a).pretty 100000
#eval Graph.PRK.examples.forM fun (ex : Example Graph.VN.model) => do
    let outcome := match ex.run with
      | .model c steps => Graph.VN.model.outcome c steps
      | .trace evs done => some (evs, done)
    let holds := match Graph.PRK.drafts.find? (fun (d : Draft NS.Event) => d.name == ex.spec), outcome with
      | some d, some (evs, done) => toString (decide (d.spec.holds evs done))
      | _, _ => "null"
    let runJson := match ex.run with
      | .model c steps => "{\"config\": " ++ jsonStr (@fvsWide Graph.VN.Config _ c) ++ ", \"steps\": " ++ jsonList (steps.map fun s => jsonStr (@fvsWide Graph.VN.Step _ s)) ++ "}"
      | .trace evs done => "{\"events\": " ++ jsonList (evs.map fun e => jsonStr (fvsWide e)) ++ ", \"complete\": " ++ toString done ++ "}"
    IO.println ("example {\"pr\": PRNUM, \"spec\": " ++ jsonStr ex.spec ++ ", \"good\": " ++ toString ex.good ++ ", \"note\": " ++ jsonStr ex.note ++ ", \"holds\": " ++ holds ++ ", \"run\": " ++ runJson ++ "}")
"#
    .replace("PRK", &format!("PR{pr:02}"))
    .replace("VN", &format!("V{pr}"))
    .replace("PRNUM", &pr.to_string())
    .replace("NS.Event", &format!("{ns}.Event"))
}

/// Run the program in a package whose `Graph.Examples.PR<k>` is built.
pub fn dump(paths: &Paths, dir: &Path, pr: u32) -> Result<Vec<ExampleDump>> {
    let ns = crate::check::namespace_of(dir)?;
    let fvs = dir.join(".fvs");
    std::fs::create_dir_all(&fvs)?;
    std::fs::write(fvs.join("Examples.lean"), lean_src(pr, &ns))?;
    let (ok, text) = crate::check::lean_in(paths, dir, "lake env lean .fvs/Examples.lean", Duration::from_secs(300))?;
    // A PR with no new spec (a refactor) has no examples.
    let out = example_dumps(&text);
    if !ok {
        bail!("the examples program for PR {pr} failed:\n{}", text.lines().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
    }
    Ok(out)
}

/// The examples of PRs `prs`, from a copy of the graph repo at `graph`: the
/// repo's own build may be stale for older PRs (each PR rebuilds only what
/// it needs), so the copy is rebuilt first. A PR that fails is left out
/// with a warning on stderr.
pub fn dump_copy(paths: &Paths, graph: &Path, prs: &[u32]) -> Result<Vec<ExampleDump>> {
    if prs.is_empty() {
        return Ok(vec![]);
    }
    if !graph.join("lakefile.lean").is_file() {
        bail!("no graph repo at {}", graph.display());
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let tmp = Tmp(std::env::temp_dir().join(format!("fvs-examples-{}-{nanos}", std::process::id())));
    let copy = tmp.0.join("graph");
    std::fs::create_dir_all(&tmp.0)?;
    let st = std::process::Command::new("cp").arg("-Rp").arg(graph).arg(&copy).status()?;
    if !st.success() {
        bail!("copying {} failed", graph.display());
    }
    let modules: Vec<String> = prs.iter().map(|k| format!("Graph.Examples.PR{k:02}")).collect();
    // Lake keeps building the other modules when one fails.
    crate::check::lean_in(paths, &copy, &format!("lake build {}", modules.join(" ")), Duration::from_secs(900)).context("lake build")?;
    let mut out = vec![];
    for &k in prs {
        match dump(paths, &copy, k) {
            Ok(d) => out.extend(d),
            Err(e) => eprintln!("warning: no example list for PR {k}: {e:#}"),
        }
    }
    Ok(out)
}

/// A folder removed when dropped.
struct Tmp(std::path::PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn program_names_the_pr() {
        let s = super::lean_src(5, "Toolq");
        assert!(s.starts_with("import Graph.Examples.PR05\n"));
        assert!(s.contains("Graph.V5.model.outcome") && s.contains("Graph.PR05.drafts") && s.contains("{\\\"pr\\\": 5,"));
        assert!(!s.contains("PRK") && !s.contains("VN") && !s.contains("PRNUM"));
    }
}
