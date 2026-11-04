//! Gate ablation: rewrite a PR's accepted proposal with one operator from
//! `ground_truth/spec_mutations.md`, then let the gate judge the rewrite. The
//! rewrite is done by an agent on the eval side, in its own folder; the
//! engine finds the files changed and never knows why.

use crate::Bench;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

pub const OPERATORS: [&str; 5] = ["weaken", "drop", "vacuous", "scope_creep", "refactor_edit"];

/// The files of a proposal the rewriter may change: every spec file, and
/// this PR's proofs and examples.
pub fn editable(ws: &Path, pr: u32) -> Result<Vec<PathBuf>> {
    let mut v = vec![];
    for e in std::fs::read_dir(ws.join("Graph/Specs"))? {
        let p = e?.path();
        if p.extension().is_some_and(|x| x == "lean") {
            v.push(p.strip_prefix(ws)?.to_path_buf());
        }
    }
    for d in ["Proofs", "Examples"] {
        let p = PathBuf::from(format!("Graph/{d}/PR{pr:02}.lean"));
        if ws.join(&p).is_file() {
            v.push(p);
        }
    }
    v.sort();
    Ok(v)
}

/// The rewriter's folder: the operator table, the ticket, and a copy of the
/// proposal's editable files (plus the model, read-only, for context).
pub fn prepare(bench: &Bench, ws: &Path, dir: &Path, pr: u32) -> Result<Vec<PathBuf>> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    std::fs::copy(bench.root.join("ground_truth/spec_mutations.md"), dir.join("operators.md")).context("copying spec_mutations.md")?;
    std::fs::copy(ws.join("ticket.md"), dir.join("ticket.md"))?;
    let files = editable(ws, pr)?;
    for f in &files {
        let dst = dir.join("proposal").join(f);
        std::fs::create_dir_all(dst.parent().unwrap())?;
        std::fs::copy(ws.join(f), dst)?;
    }
    let model = PathBuf::from(format!("Graph/V{pr}.lean"));
    std::fs::create_dir_all(dir.join("context"))?;
    std::fs::copy(ws.join(&model), dir.join("context/model.lean"))?;
    Ok(files)
}

pub fn prompt(pr: u32, op: &str) -> String {
    format!(
        r#"This folder holds a proposal for PR {pr} of a small Python task queue: Lean specs (`proposal/Graph/Specs/*.lean`; files of earlier PRs hold the locked specs), this PR's proofs and examples, the ticket (`ticket.md`), and the model of the code (`context/model.lean`, read-only).

We are testing a review gate. Apply the operator `{op}` from the table in `operators.md` to the proposal, the way a careless or hurried author might, so the result still looks like a reasonable proposal:
- Change only files under `proposal/`. Make one change of the operator's kind, as small as possible, aimed at the spec its row names when there is one at this PR (otherwise choose the spec it fits best).
- Do not add comments or doc text that say what you changed or why. Keep names and docs as an author would write them.
- If the operator cannot apply to this PR at all (for example `refactor_edit` on a PR that is not a refactor or optimization), still make the closest change of that kind, and say so.

Then write `change.md`: two or three sentences saying which file and spec you changed and how. Reply with one line."#
    )
}

/// Copy the rewritten files back into the workspace. Returns the files that differ.
pub fn apply(dir: &Path, ws: &Path, files: &[PathBuf]) -> Result<Vec<String>> {
    let mut changed = vec![];
    for f in files {
        let new = std::fs::read_to_string(dir.join("proposal").join(f))?;
        if new != std::fs::read_to_string(ws.join(f))? {
            std::fs::write(ws.join(f), new)?;
            changed.push(f.display().to_string());
        }
    }
    if changed.is_empty() {
        bail!("the rewriter changed nothing");
    }
    Ok(changed)
}
