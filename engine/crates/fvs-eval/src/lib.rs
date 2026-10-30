//! The eval harness. The only crate that reads `toolq-bench/ground_truth/`
//! and `toolq-bench/versions/`.

pub mod reference;
pub mod snapshot;
pub mod strip;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Which code a PR run sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Variant {
    Correct,
    /// A mutant id from `ground_truth/prs/prNN.yaml`, e.g. `m04-1`.
    Mutant(String),
    /// PR 4's buggy first commit.
    BugFirstCommit,
}

impl Variant {
    pub fn parse(s: &str) -> Variant {
        match s {
            "correct" => Variant::Correct,
            "bug-first-commit" => Variant::BugFirstCommit,
            m => Variant::Mutant(m.to_string()),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            Variant::Correct => "correct",
            Variant::BugFirstCommit => "bug-first-commit",
            Variant::Mutant(m) => m,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Edit {
    pub file: String,
    pub old: String,
    pub new: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Mutant {
    pub id: String,
    /// `None` for the harmless mutant.
    pub guarantee: Option<String>,
    pub desc: String,
    pub edits: Vec<Edit>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BugPair {
    pub buggy_tag: String,
    pub fixed_tag: String,
    pub guarantee: String,
    pub desc: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PrTruth {
    pub pr: u32,
    pub tag: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub in_force: Vec<String>,
    #[serde(default)]
    pub mutants: Vec<Mutant>,
    pub bug_pair: Option<BugPair>,
}

pub struct Bench {
    pub root: PathBuf,
}

impl Bench {
    pub fn new(root: &Path) -> Bench {
        Bench { root: root.to_path_buf() }
    }

    pub fn pr_count(&self) -> u32 {
        8
    }

    pub fn truth(&self, pr: u32) -> Result<PrTruth> {
        let p = self.root.join(format!("ground_truth/prs/pr{pr:02}.yaml"));
        let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        Ok(serde_yaml::from_str(&text)?)
    }

    pub fn mutant(&self, pr: u32, id: &str) -> Result<Mutant> {
        match self.truth(pr)?.mutants.into_iter().find(|m| m.id == id) {
            Some(m) => Ok(m),
            None => bail!("PR {pr} has no mutant {id}"),
        }
    }
}

/// Apply exact text edits to files under `dir`. Each `old` must occur exactly once.
pub fn apply_edits(dir: &Path, edits: &[Edit]) -> Result<()> {
    for e in edits {
        let p = dir.join(&e.file);
        let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let n = text.matches(&e.old).count();
        if n != 1 {
            bail!("edit to {}: expected text occurs {n} times, not once", e.file);
        }
        std::fs::write(&p, text.replacen(&e.old, &e.new, 1))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bench() -> Bench {
        Bench::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../toolq-bench"))
    }

    #[test]
    fn reads_all_prs() {
        let b = bench();
        let mut harmful = 0;
        let mut harmless = 0;
        for pr in 1..=b.pr_count() {
            let t = b.truth(pr).unwrap();
            assert_eq!(t.pr, pr);
            for m in &t.mutants {
                if m.guarantee.is_some() { harmful += 1 } else { harmless += 1 }
            }
        }
        assert_eq!((harmful, harmless), (22, 8));
        assert!(b.truth(4).unwrap().bug_pair.is_some());
    }
}
