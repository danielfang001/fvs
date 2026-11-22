//! Hold-out enforcement. Engine code (everything except `fvs-eval`) opens
//! files only through a `Visible`, which allows the current PR's snapshot and
//! the run's own graph repo, and nothing else.
//!
//! A snapshot is made by the eval harness and marked with a `.fvs-snapshot`
//! file. `Visible::new` refuses a directory without that marker, and refuses
//! any root inside a bench (`toolq-bench/`, `benches/`), so engine code can't be pointed
//! at `ground_truth/` or `versions/` by mistake.

use anyhow::{bail, Context, Result};
use std::path::{Component, Path, PathBuf};

pub const SNAPSHOT_MARKER: &str = ".fvs-snapshot";
/// Folders that hold benches (and their answer keys).
const BENCH_DIRS: &[&str] = &["toolq-bench", "benches"];

#[derive(Clone, Debug)]
pub struct Visible {
    snapshot: PathBuf,
    graph: PathBuf,
}

impl Visible {
    pub fn new(snapshot: &Path, graph: &Path) -> Result<Visible> {
        let snapshot = normalize(snapshot)?;
        let graph = normalize(graph)?;
        if !snapshot.join(SNAPSHOT_MARKER).is_file() {
            bail!("{} is not a snapshot made by the eval harness (no {SNAPSHOT_MARKER})", snapshot.display());
        }
        for root in [&snapshot, &graph] {
            if root.components().any(|c| BENCH_DIRS.iter().any(|b| c.as_os_str() == *b)) {
                bail!("{} is inside the bench; the engine may not read it directly", root.display());
            }
        }
        Ok(Visible { snapshot, graph })
    }

    pub fn snapshot(&self) -> &Path {
        &self.snapshot
    }
    pub fn graph(&self) -> &Path {
        &self.graph
    }

    /// Resolve a path (relative paths are taken from the snapshot) and check
    /// it stays inside the snapshot or the graph, following symlinks.
    pub fn resolve(&self, p: &Path) -> Result<PathBuf> {
        let abs = if p.is_absolute() { p.to_path_buf() } else { self.snapshot.join(p) };
        let abs = normalize(&abs)?;
        if abs.starts_with(&self.snapshot) || abs.starts_with(&self.graph) {
            Ok(abs)
        } else {
            bail!("hold-out: {} is outside the snapshot and the graph", abs.display())
        }
    }

    pub fn read_to_string(&self, p: &Path) -> Result<String> {
        let abs = self.resolve(p)?;
        std::fs::read_to_string(&abs).with_context(|| format!("reading {}", abs.display()))
    }

    /// Write only into the graph repo; the snapshot is read-only.
    pub fn write(&self, p: &Path, contents: &str) -> Result<()> {
        let abs = self.resolve(p)?;
        if !abs.starts_with(&self.graph) {
            bail!("hold-out: {} is in the snapshot, which is read-only", abs.display());
        }
        if let Some(d) = abs.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&abs, contents).with_context(|| format!("writing {}", abs.display()))
    }

    pub fn read_dir(&self, p: &Path) -> Result<Vec<PathBuf>> {
        let abs = self.resolve(p)?;
        let mut out = vec![];
        for e in std::fs::read_dir(&abs)? {
            out.push(e?.path());
        }
        out.sort();
        Ok(out)
    }
}

/// Make `p` absolute and resolve `..` and symlinks. The longest existing
/// prefix is canonicalized; the rest is appended as written (so paths to
/// files not yet created still work).
pub fn normalize(p: &Path) -> Result<PathBuf> {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir()?.join(p) };
    let mut clean = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    let mut existing = clean.clone();
    let mut rest = vec![];
    while !existing.exists() {
        match existing.file_name() {
            Some(n) => rest.push(n.to_os_string()),
            None => break,
        }
        existing.pop();
    }
    let mut out = existing.canonicalize().unwrap_or(existing);
    for n in rest.into_iter().rev() {
        out.push(n);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Visible) {
        let d = tempfile::tempdir().unwrap();
        let snap = d.path().join("run/snapshot");
        let graph = d.path().join("run/graph");
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::create_dir_all(&graph).unwrap();
        std::fs::write(snap.join(SNAPSHOT_MARKER), "").unwrap();
        std::fs::write(snap.join("ticket.md"), "R1").unwrap();
        let bench = d.path().join("toolq-bench/ground_truth");
        std::fs::create_dir_all(&bench).unwrap();
        std::fs::write(bench.join("ledger.yaml"), "secret").unwrap();
        let v = Visible::new(&snap, &graph).unwrap();
        (d, v)
    }

    #[test]
    fn reads_inside_snapshot() {
        let (_d, v) = setup();
        assert_eq!(v.read_to_string(Path::new("ticket.md")).unwrap(), "R1");
    }

    #[test]
    fn refuses_ground_truth() {
        let (d, v) = setup();
        let gt = d.path().join("toolq-bench/ground_truth/ledger.yaml");
        assert!(v.read_to_string(&gt).is_err());
        assert!(v.read_to_string(Path::new("../../toolq-bench/ground_truth/ledger.yaml")).is_err());
    }

    #[test]
    fn refuses_symlink_out() {
        let (d, v) = setup();
        let link = v.snapshot().join("leak");
        std::os::unix::fs::symlink(d.path().join("toolq-bench/ground_truth"), &link).unwrap();
        assert!(v.read_to_string(&link.join("ledger.yaml")).is_err());
    }

    #[test]
    fn refuses_unmarked_or_bench_roots() {
        let (d, v) = setup();
        let plain = d.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(Visible::new(&plain, v.graph()).is_err());
        let gt = d.path().join("toolq-bench/ground_truth");
        std::fs::write(gt.join(SNAPSHOT_MARKER), "").unwrap();
        assert!(Visible::new(&gt, v.graph()).is_err());
    }

    #[test]
    fn snapshot_is_read_only() {
        let (_d, v) = setup();
        assert!(v.write(Path::new("ticket.md"), "x").is_err());
        let g = v.graph().join("Graph/Spec.lean");
        v.write(&g, "-- spec").unwrap();
        assert_eq!(v.read_to_string(&g).unwrap(), "-- spec");
    }
}
