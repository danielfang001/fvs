//! Shared types: project paths, the `Visible` file access type, and costs.

pub mod project;
pub mod visible;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use project::{Project, Vocabulary};
pub use visible::Visible;

/// Fixed locations inside the fvs checkout.
#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    /// `FVS_ROOT` if set, otherwise the first parent of the current directory
    /// that holds `tools/memcap.py`.
    pub fn discover() -> Result<Paths> {
        if let Ok(r) = std::env::var("FVS_ROOT") {
            return Ok(Paths { root: PathBuf::from(r) });
        }
        let mut dir = std::env::current_dir()?;
        loop {
            if dir.join("tools/memcap.py").is_file() {
                return Ok(Paths { root: dir });
            }
            if !dir.pop() {
                bail!("not inside the fvs checkout (no tools/memcap.py above the current directory); set FVS_ROOT");
            }
        }
    }

    pub fn memcap(&self) -> PathBuf {
        self.root.join("tools/memcap.py")
    }
    pub fn lean_lib(&self) -> PathBuf {
        self.root.join("lean")
    }
    pub fn repl_bin(&self) -> PathBuf {
        self.root.join(".toolchain/repl/.lake/build/bin/repl")
    }
    /// The bench to evaluate on: `FVS_BENCH` (a path, or a name under
    /// `benches/`; the CLI's `--bench` sets it), or `toolq-bench`.
    pub fn bench(&self) -> PathBuf {
        match std::env::var("FVS_BENCH") {
            Ok(b) if b.contains('/') => PathBuf::from(b),
            Ok(b) if !b.is_empty() && b != "toolq" => self.root.join("benches").join(b),
            _ => self.root.join("toolq-bench"),
        }
    }
    pub fn runs(&self) -> PathBuf {
        self.root.join("runs")
    }
    pub fn eval_dir(&self, eval_id: &str) -> PathBuf {
        self.runs().join(eval_id)
    }
    pub fn db(&self, eval_id: &str) -> PathBuf {
        self.eval_dir(eval_id).join("fvs.db")
    }
    pub fn run_dir(&self, eval_id: &str, run_id: &str) -> PathBuf {
        self.eval_dir(eval_id).join(run_id)
    }
    /// Where agent work folders go: `FVS_WORK`, or `~/.fvs-work`. Never inside the
    /// fvs checkout: from a folder inside it, `git log` and `git show` reach the
    /// checkout's history, which holds the answer key (found 2026-11-02).
    pub fn work_root(&self) -> Result<PathBuf> {
        let root = match std::env::var_os("FVS_WORK") {
            Some(d) => PathBuf::from(d),
            None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".fvs-work"),
        };
        if is_within(&root, &self.root) {
            bail!("the work root {} is inside the fvs checkout; set FVS_WORK to a folder outside it", root.display());
        }
        Ok(root)
    }
    pub fn work_dir(&self, eval_id: &str, run_id: &str) -> Result<PathBuf> {
        Ok(self.work_root()?.join(eval_id).join(run_id))
    }
    /// Shared across eval runs, so a rerun reuses earlier model calls.
    pub fn llm_cache(&self) -> PathBuf {
        self.runs().join("llm-cache")
    }
}

/// Model and Lean spending for one call or summed over many.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Cost {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub usd: f64,
    pub wall_seconds: f64,
    pub lean_cpu_seconds: f64,
}

impl std::ops::AddAssign for Cost {
    fn add_assign(&mut self, o: Cost) {
        self.input_tokens += o.input_tokens;
        self.output_tokens += o.output_tokens;
        self.cache_read_tokens += o.cache_read_tokens;
        self.cache_write_tokens += o.cache_write_tokens;
        self.usd += o.usd;
        self.wall_seconds += o.wall_seconds;
        self.lean_cpu_seconds += o.lean_cpu_seconds;
    }
}

/// True if `p` is inside `dir` (both made absolute; `p` need not exist).
pub fn is_within(p: &Path, dir: &Path) -> bool {
    match (visible::normalize(p), visible::normalize(dir)) {
        (Ok(p), Ok(d)) => p.starts_with(d),
        _ => false,
    }
}
