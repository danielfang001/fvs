//! The eval harness. The only crate that reads a bench's `ground_truth/`
//! and `versions/`.
//!
//! A bench is a folder (`toolq-bench/`, `benches/<name>/`):
//!
//! ```text
//! bench.yaml                  name, git author, the PR sequence
//! interface/project.yaml      project settings (+ the event vocabulary, once drafted)
//! versions/<version>/         the code at each commit of the sequence
//! tickets/prNN.md             one ticket per PR
//! ground_truth/prs/prNN.yaml  each PR's variants (`mutants`), harmful or not
//! ground_truth/ledger.yaml    optional (toolq): guarantees by id, for labels
//! ```

pub mod ablation;
pub mod answer_key;
pub mod reference;
pub mod reviewer;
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

/// One entry of `ground_truth/ledger.yaml`.
#[derive(Clone, Debug, Deserialize)]
pub struct Guarantee {
    pub level: String,
    pub introduced: u32,
    pub text: String,
    pub replaced_by: Option<String>,
    pub replaced_in: Option<u32>,
}

impl Guarantee {
    /// In force after PR `pr`.
    pub fn in_force(&self, pr: u32) -> bool {
        self.introduced <= pr && self.replaced_in.map_or(true, |r| pr < r)
    }
}

/// One commit of a bench's history.
#[derive(Clone, Debug, Deserialize)]
pub struct Commit {
    /// Folder under `versions/`.
    pub version: String,
    /// `pr-NN` for a PR; other tags (like `pr-04-first-commit`) are earlier commits of a PR.
    pub tag: String,
    pub message: String,
    pub date: String,
}

/// `bench.yaml`.
#[derive(Clone, Debug, Deserialize)]
pub struct BenchCfg {
    pub name: String,
    pub author: String,
    pub sequence: Vec<Commit>,
}

pub struct Bench {
    pub root: PathBuf,
    pub cfg: BenchCfg,
}

impl Bench {
    /// Panics if `bench.yaml` is missing or unreadable; use `open` to get the error.
    pub fn new(root: &Path) -> Bench {
        Bench::open(root).unwrap_or_else(|e| panic!("{e:#}"))
    }

    pub fn open(root: &Path) -> Result<Bench> {
        let f = root.join("bench.yaml");
        let text = std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?;
        let cfg: BenchCfg = serde_yaml::from_str(&text).with_context(|| format!("parsing {}", f.display()))?;
        let b = Bench { root: root.to_path_buf(), cfg };
        for k in 1..=b.pr_count() {
            if !b.tags().contains(&pr_tag(k).as_str()) {
                bail!("{}: PR tags must run pr-01 to pr-{:02} with none missing; pr-{k:02} is", f.display(), b.pr_count());
            }
        }
        Ok(b)
    }

    /// Tags in history order.
    pub fn tags(&self) -> Vec<&str> {
        self.cfg.sequence.iter().map(|c| c.tag.as_str()).collect()
    }

    pub fn pr_count(&self) -> u32 {
        self.tags().iter().filter_map(|t| t.strip_prefix("pr-")?.parse::<u32>().ok()).max().unwrap_or(0)
    }

    /// The full repo, built once per bench under `runs/` (toolq's keeps its old name).
    pub fn repo_cache(&self, runs: &Path) -> PathBuf {
        if self.cfg.name == "toolq" { runs.join("bench-repo") } else { runs.join(format!("bench-repo-{}", self.cfg.name)) }
    }

    /// The guarantee a variant's label names at PR `pr`: resolved through the
    /// ledger when the bench has one, otherwise the label itself.
    pub fn guarantee(&self, label: &str, pr: u32) -> Result<String> {
        if self.root.join("ground_truth/ledger.yaml").is_file() {
            Bench::resolve_label(&self.ledger()?, label, pr)
        } else {
            Ok(label.to_string())
        }
    }

    pub fn truth(&self, pr: u32) -> Result<PrTruth> {
        let p = self.root.join(format!("ground_truth/prs/pr{pr:02}.yaml"));
        let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        Ok(serde_yaml::from_str(&text)?)
    }

    /// The ledger, by guarantee id (`G1`, `G2'-int`, ...).
    pub fn ledger(&self) -> Result<std::collections::BTreeMap<String, Guarantee>> {
        let p = self.root.join("ground_truth/ledger.yaml");
        Ok(serde_yaml::from_str(&std::fs::read_to_string(&p)?)?)
    }

    /// The ledger entry a mutant label means at PR `pr`. Labels name the
    /// guarantee family the oracle tests use (`G2` also covers G2'), so
    /// follow `replaced_by` until reaching the version in force.
    pub fn resolve_label(ledger: &std::collections::BTreeMap<String, Guarantee>, label: &str, pr: u32) -> Result<String> {
        let mut id = label.to_string();
        for _ in 0..ledger.len() {
            let Some(g) = ledger.get(&id) else { bail!("guarantee {id} is not in the ledger") };
            if g.in_force(pr) {
                return Ok(id);
            }
            match &g.replaced_by {
                Some(next) if g.replaced_in.is_some_and(|r| r <= pr) => id = next.clone(),
                _ => bail!("{label} is not in force at PR {pr}"),
            }
        }
        bail!("replaced_by loop at {label}")
    }

    pub fn mutant(&self, pr: u32, id: &str) -> Result<Mutant> {
        match self.truth(pr)?.mutants.into_iter().find(|m| m.id == id) {
            Some(m) => Ok(m),
            None => bail!("PR {pr} has no mutant {id}"),
        }
    }
}

pub fn pr_tag(pr: u32) -> String {
    format!("pr-{pr:02}")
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
        assert_eq!((harmful, harmless), (34, 11));
        assert!(b.truth(4).unwrap().bug_pair.is_some());
    }

    /// The reference specs, ledger and vocabulary are frozen (see `ground_truth/reference/FROZEN`).
    #[test]
    fn frozen_files_unchanged() {
        let b = bench();
        let manifest = std::fs::read_to_string(b.root.join("ground_truth/reference/FROZEN")).unwrap();
        let mut n = 0;
        for line in manifest.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let (hash, path) = line.split_once("  ").unwrap();
            let bytes = std::fs::read(b.root.join(path)).unwrap_or_else(|_| panic!("frozen file {path} is missing"));
            let got = sha256_hex(&bytes);
            assert_eq!(got, hash, "frozen file {path} changed");
            n += 1;
        }
        assert!(n >= 17, "manifest lists only {n} files");
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let out = std::process::Command::new("shasum").args(["-a", "256"]).stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped()).spawn().and_then(|mut c| {
                use std::io::Write;
                c.stdin.take().unwrap().write_all(bytes)?;
                c.wait_with_output()
            }).unwrap();
        String::from_utf8(out.stdout).unwrap().split_whitespace().next().unwrap().to_string()
    }

    #[test]
    fn ledger_matches_the_prs() {
        let b = bench();
        let l = b.ledger().unwrap();
        assert_eq!(l.len(), 12);
        assert_eq!(l["G2'-int"].level, "internal");
        // Every mutant label resolves to a guarantee in force at its PR.
        for pr in 1..=b.pr_count() {
            for m in b.truth(pr).unwrap().mutants {
                if let Some(g) = m.guarantee {
                    Bench::resolve_label(&l, &g, pr).unwrap();
                }
            }
        }
        assert_eq!(Bench::resolve_label(&l, "G2", 6).unwrap(), "G2'");
        assert_eq!(Bench::resolve_label(&l, "G1", 8).unwrap(), "G1'");
        assert_eq!(Bench::resolve_label(&l, "G7", 8).unwrap(), "G7");
        assert!(Bench::resolve_label(&l, "G4", 3).is_err());
        // Replacements happen where the ledger says.
        assert!(l["G2"].in_force(5) && !l["G2"].in_force(6) && l["G2'"].in_force(6));
        assert!(l["G2-int"].in_force(5) && !l["G2-int"].in_force(6) && l["G2'-int"].in_force(6));
    }
}
