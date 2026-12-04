//! The simulated reviewer. During automated runs it stands in for a careful
//! person: it approves a statement if and only if it matches the guarantee
//! ledger. It is an agent call that sees the ledger, so it lives here, on the
//! eval side; the engine never sees its folder.

use crate::{Bench, Guarantee};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// One thing waiting for review.
#[derive(Serialize, Clone, Debug)]
pub struct Item {
    pub id: String,
    /// `spec` or `observation`.
    pub kind: String,
    pub level: Option<String>,
    pub doc: String,
    pub lean: String,
    /// A declared replacement or removal: what it replaces, and why.
    pub change: Option<Change>,
    /// What the gate's automatic checks flagged about this item, as
    /// "layer N: reason".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gate: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Change {
    /// `strengthen`, `weaken` or `remove`.
    pub kind: String,
    pub requirement: Option<String>,
    pub old_name: String,
    pub old_statement: String,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Decision {
    pub id: String,
    /// `approve` or `reject`.
    pub decision: String,
    /// The guarantee the statement serves, if any.
    #[serde(default)]
    pub guarantee: Option<String>,
    #[serde(default)]
    pub reason: String,
}

/// The ledger as the reviewer sees it at PR `pr`: what is in force, and what
/// this PR may replace.
pub fn ledger_text(ledger: &BTreeMap<String, Guarantee>, pr: u32) -> String {
    let mut s = format!("# Guarantees in force after PR {pr}\n\n");
    for (id, g) in ledger.iter().filter(|(_, g)| g.in_force(pr)) {
        s.push_str(&format!("- **{id}** ({}, since PR {}): {}\n", g.level, g.introduced, g.text.trim()));
    }
    let replaced: Vec<_> = ledger.iter().filter(|(_, g)| g.replaced_in == Some(pr)).collect();
    if !replaced.is_empty() {
        s.push_str(&format!("\n# Replaced in PR {pr} (a legitimate change the ticket asks for)\n\n"));
        for (id, g) in replaced {
            s.push_str(&format!("- **{id}** is replaced by {}. It said: {}\n", g.replaced_by.as_deref().unwrap_or("?"), g.text.trim()));
        }
    }
    s
}

pub fn prepare(bench: &Bench, dir: &Path, pr: u32, ticket: &str, items: &[Item]) -> Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    // A bench without a guarantee list: the tickets are the only statement of what the code promises.
    let ledger = if bench.root.join("ground_truth/ledger.yaml").is_file() {
        ledger_text(&bench.ledger()?, pr)
    } else {
        format!("# Guarantees in force after PR {pr}\n\nThis project has no written guarantee list. Treat every behavior the tickets ask for, in this PR and earlier ones it doesn't change, as a guarantee.\n")
    };
    std::fs::write(dir.join("ledger.md"), ledger)?;
    std::fs::write(dir.join("ticket.md"), ticket)?;
    std::fs::write(dir.join("items.json"), serde_json::to_string_pretty(items)?)?;
    Ok(())
}

pub fn prompt(pr: u32, project: &fvs_core::Project) -> String {
    let about = project.describe();
    format!(
        r#"You are reviewing PR {pr} of {about}, standing in for a careful person. In this folder:
- `ledger.md`: the guarantees the correct code makes after this PR, and any this PR legitimately replaces.
- `ticket.md`: the PR's ticket.
- `items.json`: what waits for review: Lean specs and observation functions, each with its doc, its Lean, and any declared change to a locked spec; and sign-off questions about the PR as a whole (kind `lost_proof` or `surviving_mutants`, the question in `doc`, what you need to answer it in `lean`).

Approve an item if and only if it matches the ledger:
- A spec may be more detailed than the ledger, or be an internal fact about the implementation, as long as everything it promises is true of code that keeps every guarantee in force. Reject a spec that promises something the ledger contradicts, or that only holds for buggy code.
- A declared weakening or removal drops promises. Approve it only if what it drops is not promised by any guarantee in force after this PR (for example, the ledger replaces that guarantee in this PR, or the old spec promised more than any guarantee). Reject it if it gives up something a guarantee in force still promises.
- `gate` lists what the engine's automatic checks flagged about an item. A flag is a lead, not a verdict: check it against the Lean, and reject if it is right.
- Judge the Lean, not the doc. A doc that says more than the Lean is not a reason to reject; a Lean statement that promises less than a guarantee it replaces is.
- An observation function says which events the code emits. Approve it unless its doc or Lean shows it hides behavior a guarantee is about.
- `lost_proof`: a locked spec that was proved on the previous model has only small-run checks on this one. Approve keeping it unproved only if the details give a real reason the proof could not be redone on this model. Reject it if no reason is given, or if what the agent said doesn't match (for example, it says it proved the spec but no proof is there).
- `surviving_mutants`: bugs planted in this PR's model that no spec rejects. Approve only if each one breaks no guarantee in force (it behaves like correct code, or changes only what no guarantee promises). Reject if any of them breaks a guarantee in force: the specs would let that bug through.

Write `review.json`: a JSON array with one object per item, `{{"id": ..., "decision": "approve" or "reject", "guarantee": the ledger id it serves or null, "reason": one sentence}}`. Then reply with one line saying how many you approved and rejected."#
    )
}

pub fn read(dir: &Path) -> Result<Vec<Decision>> {
    let f = dir.join("review.json");
    serde_json::from_str(&std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?).context("review.json is not a list of decisions")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_text_shows_force_and_replacements() {
        let b = Bench::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../toolq-bench"));
        let l = b.ledger().unwrap();
        let t6 = ledger_text(&l, 6);
        assert!(t6.contains("**G2'**") && t6.contains("**G2** is replaced by G2'") && !t6.contains("**G7**"), "{t6}");
        let t5 = ledger_text(&l, 5);
        assert!(t5.contains("**G2**") && !t5.contains("Replaced in"), "{t5}");
    }
}
