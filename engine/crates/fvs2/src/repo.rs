//! The `.fvs` folder, laid out like `.git`:
//!
//! ```text
//! .fvs/
//!   PR                  the open PR (like MERGE_HEAD); gone when it gets a verdict
//!   last-check.json     the last `fvs check`, for `fvs status`
//!   lean/               a git repo, one commit per PR verdict, tagged pr-<n>
//!     project.yaml      project settings
//!     <Ns>/Events.lean  the event vocabulary
//!     <Ns>/WF.lean      which event lists are well-formed
//!     Graph/Model.lean  the model, edited in place
//!     Graph/Inv/*.lean       invariants, one lemma per step
//!     Graph/Promises/*.lean  one promise per file: spec, doc, a run it forbids
//!     Graph/Examples/*.lean  a run of the model each promise allows
//!     Graph/Proofs/*.lean    `holds : model.Satisfies spec`
//!     locks.json        each promise's file hash and the PR that made it
//!     records/pr-<n>.json    what each verdict was based on
//! ```

use anyhow::{bail, Context, Result};
use fvs_core::Project;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Repo {
    /// The `.fvs` folder.
    pub root: PathBuf,
    pub project: Project,
}

/// The PR being checked.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OpenPr {
    pub pr: u32,
    pub title: String,
    pub ticket: String,
    /// Tag of the last merged PR, `pr-0` at the start.
    pub base: String,
    /// Files the PR changes in the project's code, if known.
    #[serde(default)]
    pub changed: Option<Vec<String>>,
    /// Locked promises this PR changes or removes, with the ticket sentence.
    #[serde(default)]
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Change {
    pub promise: String,
    pub quote: String,
    /// The judge's answer, once asked: `yes` or `no: <why>`.
    #[serde(default)]
    pub judge: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Lock {
    pub hash: String,
    pub since: u32,
}

pub type Locks = BTreeMap<String, Lock>;

pub const LEAN_LIB: &str = "Graph";

impl Repo {
    /// Find `.fvs` in `start` or a parent folder, like git finds `.git`.
    pub fn find(start: &Path) -> Result<Repo> {
        let mut d = start.canonicalize()?;
        loop {
            let root = d.join(".fvs");
            if root.join("lean").is_dir() {
                let project = Project::read(&root.join("lean"))?;
                return Ok(Repo { root, project });
            }
            if !d.pop() {
                bail!("not in an fvs project (no .fvs folder here or above); run `fvs init`");
            }
        }
    }

    pub fn lean(&self) -> PathBuf {
        self.root.join("lean")
    }

    pub fn graph(&self) -> PathBuf {
        self.lean().join(LEAN_LIB)
    }

    pub fn git(&self, args: &[&str]) -> Result<String> {
        git(&self.lean(), args)
    }

    pub fn open_pr(&self) -> Result<Option<OpenPr>> {
        let f = self.root.join("PR");
        if !f.exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&std::fs::read_to_string(&f)?).context("reading .fvs/PR")?))
    }

    pub fn save_pr(&self, pr: &OpenPr) -> Result<()> {
        std::fs::write(self.root.join("PR"), serde_json::to_string_pretty(pr)?)?;
        Ok(())
    }

    pub fn close_pr(&self) -> Result<()> {
        let _ = std::fs::remove_file(self.root.join("PR"));
        let _ = std::fs::remove_file(self.root.join("last-check.json"));
        Ok(())
    }

    pub fn locks(&self) -> Result<Locks> {
        let f = self.lean().join("locks.json");
        if !f.exists() {
            return Ok(Locks::new());
        }
        Ok(serde_json::from_str(&std::fs::read_to_string(f)?)?)
    }

    pub fn save_locks(&self, l: &Locks) -> Result<()> {
        std::fs::write(self.lean().join("locks.json"), serde_json::to_string_pretty(l)? + "\n")?;
        Ok(())
    }

    /// Names of the files in `Graph/<dir>/`, without `.lean`, sorted.
    pub fn names(&self, dir: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.graph().join(dir))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().to_str()?.strip_suffix(".lean").map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn promise_hash(&self, name: &str) -> Option<String> {
        let b = std::fs::read(self.graph().join("Promises").join(format!("{name}.lean"))).ok()?;
        Some(hex::encode(Sha256::digest(b)))
    }

    /// The last merged PR number (0 when none).
    pub fn last_merged(&self) -> Result<u32> {
        Ok(self.tags("pr-")?.into_iter().max().unwrap_or(0))
    }

    /// PR numbers of the tags `<prefix><n>`.
    pub fn tags(&self, prefix: &str) -> Result<Vec<u32>> {
        Ok(self
            .git(&["tag", "--list", &format!("{prefix}*")])?
            .lines()
            .filter_map(|t| t.strip_prefix(prefix)?.parse().ok())
            .collect())
    }

    /// A hash of every Lean file under `Graph/` and the interface, to tell
    /// whether the last check is still current.
    pub fn tree_hash(&self) -> Result<String> {
        let mut h = Sha256::new();
        let mut files = Vec::new();
        for d in [self.graph(), self.lean().join(&self.project.namespace)] {
            walk(&d, &mut files);
        }
        files.sort();
        for f in files {
            h.update(f.to_string_lossy().as_bytes());
            h.update(std::fs::read(&f)?);
        }
        Ok(hex::encode(h.finalize()))
    }
}

pub fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(d) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "lean") {
                out.push(p);
            }
        }
    }
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let o = Command::new("git")
        .args(["-c", "user.name=fvs", "-c", "user.email=fvs@localhost", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .with_context(|| format!("running git {args:?}"))?;
    if !o.status.success() {
        bail!("git {:?} failed: {}", args, String::from_utf8_lossy(&o.stderr));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Path of the shared Lean library (`lean/` in this repo), or `$FVS_LEAN`.
pub fn fvs_lean() -> PathBuf {
    if let Ok(p) = std::env::var("FVS_LEAN") {
        return PathBuf::from(p);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lean").canonicalize().unwrap_or_else(|_| PathBuf::from("lean"))
}

/// `fvs init`: make `.fvs/lean` from an interface folder (project.yaml, and
/// `<Ns>/Events.lean`, `<Ns>/WF.lean` if the project has them yet; otherwise
/// the first PR writes them), as a git repo tagged `pr-0`.
pub fn init(dir: &Path, interface: &Path) -> Result<Repo> {
    let root = dir.join(".fvs");
    if root.exists() {
        bail!("{} already exists", root.display());
    }
    let project = Project::read(interface)?;
    let lean = root.join("lean");
    std::fs::create_dir_all(lean.join(LEAN_LIB))?;
    std::fs::write(lean.join(LEAN_LIB).join(".keep"), "")?;
    std::fs::copy(interface.join(Project::FILE), lean.join(Project::FILE))?;
    let src = interface.join(&project.namespace);
    let dst = lean.join(&project.namespace);
    std::fs::create_dir_all(&dst)?;
    std::fs::write(dst.join(".keep"), "")?;
    for e in std::fs::read_dir(&src).into_iter().flatten().flatten() {
        if e.path().extension().is_some_and(|x| x == "lean") {
            std::fs::copy(e.path(), dst.join(e.file_name()))?;
        }
    }
    let fl = fvs_lean();
    std::fs::copy(fl.join("lean-toolchain"), lean.join("lean-toolchain"))?;
    std::fs::write(lean.join("lakefile.lean"), lakefile(&fl, &project.namespace))?;
    std::fs::write(lean.join(".gitignore"), ".lake/\nFvsCheck*.lean\nFvsGraph.lean\n")?;
    let repo = Repo { root, project };
    repo.save_locks(&Locks::new())?;
    std::fs::create_dir_all(lean.join("records"))?;
    std::fs::write(lean.join("records/.keep"), "")?;
    git(&lean, &["init", "-q", "-b", "main"])?;
    git(&lean, &["add", "-A"])?;
    git(&lean, &["commit", "-q", "-m", "init"])?;
    git(&lean, &["tag", "pr-0"])?;
    Ok(repo)
}

fn lakefile(fvs: &Path, ns: &str) -> String {
    format!(
        r#"import Lake
open Lake DSL

package «fvs-graph» where

require fvs from "{fvs}"

lean_lib {ns} where
  roots := #[]
  globs := #[.submodules `{ns}]

@[default_target]
lean_lib {lib} where
  roots := #[]
  globs := #[.submodules `{lib}]
"#,
        fvs = fvs.display(),
        lib = LEAN_LIB
    )
}
