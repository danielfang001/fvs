//! The agent's folder for one PR:
//!
//! ```text
//! ws/ticket.md        this PR's ticket
//! ws/diff.patch       changes since the previous PR's tag
//! ws/code/            the repo at this PR's tag (no git history)
//! ws/interface/       (vocabulary: grows) the vocabulary, which this PR may add to
//! ws/ref/             read-only copies to read: the Fvs library, the vocabulary,
//!                     assumptions.yaml, CONVENTIONS.md, Mailbox.lean, and
//!                     locked.json (the locked specs, for the check tool)
//! ws/Graph/           the graph's Lean files so far; the agent adds this PR's
//! ws/lakefile.lean    builds Graph/ against the library and the snapshot's
//!                     vocabulary (outside the folder, so editing ref/ changes nothing)
//! ```
//!
//! Everything the agent sees comes from the snapshot (through `Visible`), the
//! run's graph repo, and the fvs library.

use crate::check::write_lakefile;
use anyhow::{bail, Result};
use fvs_core::{Paths, Visible};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Workspace {
    pub dir: PathBuf,
    pub pr: u32,
    /// Locked specs from earlier PRs, also written to `ref/locked.json` for the check tool.
    pub locked: Vec<crate::check::Locked>,
    /// The project settings, from the snapshot's `interface/project.yaml`.
    pub project: fvs_core::Project,
    /// The PR may add to the vocabulary, in `ws/interface/`; `ref/` keeps the version before it.
    pub grows: bool,
}

fn copy_dir(src: &Path, dst: &Path, filter: &dyn Fn(&Path) -> bool) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let p = e?.path();
        let name = p.file_name().unwrap();
        if name == ".git" || name == ".lake" || name == ".fvs" {
            continue;
        }
        let to = dst.join(name);
        if p.is_dir() {
            copy_dir(&p, &to, filter)?;
        } else if filter(&p) {
            std::fs::copy(&p, &to)?;
        }
    }
    Ok(())
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let o = Command::new("git").current_dir(repo).args(args).output()?;
    if !o.status.success() {
        bail!("git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }
    Ok(String::from_utf8(o.stdout)?)
}

/// `iface` is the vocabulary as it stands before this PR. With `grows`, the
/// agent gets a writable copy in `interface/` and the package builds against
/// that copy.
#[allow(clippy::too_many_arguments)]
pub fn prepare(paths: &Paths, vis: &Visible, ws: &Path, pr: u32, tag: &str, base: Option<&str>, locked: &[crate::check::Locked], iface: &Path, grows: bool) -> Result<Workspace> {
    if ws.exists() {
        std::fs::remove_dir_all(ws)?;
    }
    std::fs::create_dir_all(ws)?;
    let repo = vis.resolve(Path::new("repo"))?;

    // Ticket, diff, code
    let ticket = vis.read_to_string(Path::new(&format!("tickets/pr{pr:02}.md")))?;
    std::fs::write(ws.join("ticket.md"), &ticket)?;
    let diff = match base {
        Some(b) => git(&repo, &["diff", b, tag])?,
        None => "This is the first PR: every file is new. See code/.\n".to_string(),
    };
    std::fs::write(ws.join("diff.patch"), diff)?;
    let code = ws.join("code");
    std::fs::create_dir_all(&code)?;
    let st = Command::new("sh")
        .arg("-c")
        .arg(format!("git -C '{}' archive {tag} | tar -x -C '{}'", repo.display(), code.display()))
        .status()?;
    if !st.success() {
        bail!("extracting the code at {tag} failed");
    }

    // Read-only references
    let refd = ws.join("ref");
    copy_dir(&paths.lean_lib().join("Fvs"), &refd.join("Fvs"), &|p| p.extension().is_some_and(|x| x == "lean"))?;
    copy_dir(iface, &refd, &|_| true)?;
    let project = fvs_core::Project::read(iface)?;
    write_conventions(paths, &refd, &project)?;
    std::fs::copy(paths.lean_lib().join("docs/Mailbox.lean"), refd.join("Mailbox.lean"))?;
    std::fs::write(refd.join("locked.json"), serde_json::to_string_pretty(locked)?)?;

    // The graph so far, and a package to build it
    copy_dir(vis.graph(), ws, &|p| p.extension().is_some_and(|x| x == "lean") && p.components().any(|c| c.as_os_str() == "Graph"))?;
    let src = if grows {
        copy_dir(iface, &ws.join("interface"), &|_| true)?;
        ws.join("interface")
    } else {
        iface.to_path_buf()
    };
    write_lakefile(ws, paths, &src, &project)?;
    Ok(Workspace { dir: ws.to_path_buf(), pr, locked: locked.to_vec(), project, grows })
}

/// `ref/CONVENTIONS.md`, with `<Ns>` replaced by the project's namespace.
pub fn write_conventions(paths: &Paths, refd: &Path, project: &fvs_core::Project) -> Result<()> {
    let text = std::fs::read_to_string(paths.lean_lib().join("docs/CONVENTIONS.md"))?;
    std::fs::write(refd.join("CONVENTIONS.md"), text.replace("<Ns>", &project.namespace))?;
    Ok(())
}

/// Copy the agent's Graph/ files into the run's graph repo (the only place
/// the engine writes Lean files it keeps).
pub fn collect(ws: &Workspace, vis: &Visible) -> Result<Vec<PathBuf>> {
    let mut written = vec![];
    let mut stack = vec![ws.dir.join("Graph")];
    if ws.grows {
        stack.push(ws.dir.join("interface"));
    }
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "lean" || x == "yaml") {
                let rel = p.strip_prefix(&ws.dir)?;
                vis.write(&vis.graph().join(rel), &std::fs::read_to_string(&p)?)?;
                written.push(rel.to_path_buf());
            }
        }
    }
    written.sort();
    Ok(written)
}

/// Files of earlier PRs (under `Graph/`) that differ between the workspace and
/// the graph repo as the last admitted PR left it. They are locked: a PR adds
/// its own files and changes nothing else.
pub fn edited_earlier(ws: &Path, graph: &Path, pr: u32) -> Result<Vec<String>> {
    let own = [format!("PR{pr:02}.lean"), format!("V{pr}.lean")];
    let mut edited = vec![];
    let mut stack = vec![ws.join("Graph")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            if !name.ends_with(".lean") || own.contains(&name) {
                continue;
            }
            let rel = p.strip_prefix(ws)?;
            let old = graph.join(rel);
            if old.is_file() && std::fs::read(&old)? != std::fs::read(&p)? {
                edited.push(rel.display().to_string());
            }
        }
    }
    edited.sort();
    Ok(edited)
}

