//! Project settings: what the engine needs to know about a codebase, saved as
//! `project.yaml` in the project's interface folder, next to the event
//! vocabulary:
//!
//! ```text
//! interface/project.yaml        these settings
//! interface/<Ns>/Events.lean    `<Ns>.Ext`, `<Ns>.Impl`, `abbrev <Ns>.Event := Fvs.Ev Ext Impl`
//! interface/<Ns>/WF.lean        `<Ns>.WF : List Event → Prop`, decidable
//! interface/assumptions.yaml    modeling rules (which code is one step)
//! ```

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// Short name, like `toolq`.
    pub name: String,
    /// Lean namespace of the interface, like `Toolq`.
    pub namespace: String,
    /// Like `Python 3.12` or `Rust`.
    pub language: String,
    /// What the code is, completing "PR 3 of toolq, <about>".
    pub about: String,
    /// Paths in the repo the models cover. Empty: the whole repo.
    #[serde(default)]
    pub source: Vec<String>,
    /// The code runs threads or tasks that interleave; models then make each
    /// one part of the state, and prompts ask about interleavings.
    #[serde(default)]
    pub concurrent: bool,
    /// `grows` (the default): a PR may add events to the vocabulary when its
    /// code needs them. `fixed`: the bench supplies the vocabulary for every
    /// PR (toolq reveals it per PR with `-- @since`).
    #[serde(default)]
    pub vocabulary: Vocabulary,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vocabulary {
    #[default]
    Grows,
    Fixed,
}

impl Project {
    pub const FILE: &'static str = "project.yaml";

    /// Read `<dir>/project.yaml` and check that the interface files it names exist.
    pub fn load(dir: &Path) -> Result<Project> {
        let p = Project::read(dir)?;
        if !p.has_vocabulary(dir) {
            bail!("{} has no event vocabulary yet ({}/Events.lean and WF.lean); run `fvs init` first", dir.display(), p.namespace);
        }
        Ok(p)
    }

    /// Read `<dir>/project.yaml` only: the vocabulary may not be drafted yet.
    pub fn read(dir: &Path) -> Result<Project> {
        let f = dir.join(Self::FILE);
        let text = std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?;
        let p: Project = serde_yaml::from_str(&text).with_context(|| format!("parsing {}", f.display()))?;
        p.validate()?;
        Ok(p)
    }

    pub fn has_vocabulary(&self, dir: &Path) -> bool {
        ["Events.lean", "WF.lean"].iter().all(|f| dir.join(&self.namespace).join(f).is_file())
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        self.validate()?;
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(Self::FILE), serde_yaml::to_string(self)?)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        let ns = &self.namespace;
        let ok = ns.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && ns.chars().all(|c| c.is_ascii_alphanumeric());
        if !ok {
            bail!("namespace {ns:?} must be one capitalized Lean identifier, like `Toolq`");
        }
        if ["Fvs", "Graph", "Lean", "Std", "Init", "Mathlib"].contains(&ns.as_str()) {
            bail!("namespace {ns:?} is taken");
        }
        if self.name.trim().is_empty() || self.about.trim().is_empty() || self.language.trim().is_empty() {
            bail!("name, language and about must be set");
        }
        Ok(())
    }

    /// The modules a graph file may import.
    pub fn imports(&self) -> Vec<String> {
        vec!["Fvs".into(), self.namespace.clone(), "Graph".into()]
    }

    /// The event type every spec is over, like `Toolq.Event`.
    pub fn event(&self) -> String {
        format!("{}.Event", self.namespace)
    }

    /// The well-formedness predicate, like `Toolq.WF`.
    pub fn wf(&self) -> String {
        format!("{}.WF", self.namespace)
    }

    /// "toolq (Python 3.12), a queue that ..."
    pub fn describe(&self) -> String {
        format!("{} ({}), {}", self.name, self.language, self.about)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_validate() {
        let d = tempfile::tempdir().unwrap();
        let p = Project {
            name: "demo".into(),
            namespace: "Demo".into(),
            language: "Rust".into(),
            about: "a rate limiter".into(),
            source: vec!["src/limit.rs".into()],
            concurrent: false,
            vocabulary: Vocabulary::Grows,
        };
        p.save(d.path()).unwrap();
        assert!(Project::load(d.path()).is_err(), "interface files are missing");
        std::fs::create_dir_all(d.path().join("Demo")).unwrap();
        std::fs::write(d.path().join("Demo/Events.lean"), "").unwrap();
        std::fs::write(d.path().join("Demo/WF.lean"), "").unwrap();
        assert_eq!(Project::load(d.path()).unwrap(), p);
        assert!(Project { namespace: "demo".into(), ..p.clone() }.validate().is_err());
        assert!(Project { namespace: "Graph".into(), ..p.clone() }.validate().is_err());
        assert_eq!(p.event(), "Demo.Event");
    }

    #[test]
    fn toolq_project_loads() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../toolq-bench/interface");
        let p = Project::load(&dir).unwrap();
        assert_eq!(p.namespace, "Toolq");
        assert!(p.concurrent);
        assert_eq!(p.vocabulary, Vocabulary::Fixed);
    }
}
