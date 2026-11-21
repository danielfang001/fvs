//! Build what the engine may see for one PR run:
//!
//! ```text
//! <out>/.fvs-snapshot      marker (PR number and tag only, never the variant)
//! <out>/repo/              git history up to the PR's tag, nothing later
//! <out>/tickets/prNN.md    tickets up to this PR
//! <out>/interface/         event vocabulary with later constructors removed
//! ```
//!
//! The repo is made by fetching only the tags up to the target into a new
//! repository, so later commits are not even in the object store. For a
//! mutant, the edits are amended into the PR's last commit (same message,
//! author and dates), and the reflog is expired so the correct version can't
//! be recovered from it.

use crate::{apply_edits, strip::{strip_since, strip_since_yaml}, Bench, Variant};
use anyhow::{bail, Context, Result};
use fvs_core::visible::SNAPSHOT_MARKER;
use std::path::Path;
use std::process::Command;

/// Tags in history order, from `scripts/build_repo.py`.
pub const TAGS: &[&str] = &[
    "pr-01", "pr-02", "pr-03", "pr-04-first-commit", "pr-04", "pr-05", "pr-06", "pr-07", "pr-08", "pr-09", "pr-10",
];

pub fn pr_tag(pr: u32) -> String {
    format!("pr-{pr:02}")
}

/// The tag a PR run checks out, and the tag of the PR before it.
pub fn tags_for(pr: u32, variant: &Variant) -> Result<(String, Option<String>)> {
    if pr == 0 || pr > crate::LAST_PR {
        bail!("toolq has PRs 1 to {}", crate::LAST_PR);
    }
    let target = match variant {
        Variant::BugFirstCommit if pr == 4 => "pr-04-first-commit".to_string(),
        Variant::BugFirstCommit => bail!("only PR 4 has a buggy first commit"),
        _ => pr_tag(pr),
    };
    let base = (pr > 1).then(|| pr_tag(pr - 1));
    Ok((target, base))
}

/// Build the full toolq repo once (from `versions/`) and reuse it. A cache
/// built before the last PR was added lacks its tag, so it is rebuilt
/// (build_repo.py is deterministic: earlier commits keep their hashes).
pub fn ensure_full_repo(bench: &Bench, cache: &Path) -> Result<()> {
    let last = TAGS[TAGS.len() - 1];
    if cache.join(".git").is_dir() && git_out(cache, &["rev-parse", "-q", "--verify", &format!("refs/tags/{last}")]).is_ok() {
        return Ok(());
    }
    let status = Command::new("python3")
        .arg(bench.root.join("scripts/build_repo.py"))
        .arg("--out")
        .arg(cache)
        .status()?;
    if !status.success() {
        bail!("build_repo.py failed");
    }
    Ok(())
}

pub fn build(bench: &Bench, full_repo: &Path, pr: u32, variant: &Variant, out: &Path) -> Result<()> {
    let (target, _) = tags_for(pr, variant)?;
    if out.exists() {
        std::fs::remove_dir_all(out)?;
    }
    let repo = out.join("repo");
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    let upto = TAGS.iter().position(|t| *t == target).unwrap();
    let src = full_repo.canonicalize()?.display().to_string();
    for t in &TAGS[..=upto] {
        git(&repo, &["fetch", "-q", "--no-tags", &src, &format!("refs/tags/{t}:refs/tags/{t}")])?;
    }
    git(&repo, &["checkout", "-q", "-B", "main", &target])?;
    if let Variant::Mutant(id) = variant {
        let m = bench.mutant(pr, id)?;
        apply_edits(&repo, &m.edits)?;
        let date = git_out(&repo, &["log", "-1", "--format=%cI"])?;
        let st = Command::new("git")
            .current_dir(&repo)
            .args(["-c", "user.name=toolq dev", "-c", "user.email=dev@toolq.example"])
            .args(["commit", "-q", "-a", "--amend", "--no-edit"])
            .env("GIT_COMMITTER_DATE", date.trim())
            .status()?;
        if !st.success() {
            bail!("amending mutant {id} failed");
        }
        git_out(&repo, &["tag", "-f", &target])?;
    }
    git(&repo, &["reflog", "expire", "--expire=now", "--all"])?;
    git(&repo, &["gc", "-q", "--prune=now"])?;
    let _ = std::fs::remove_file(repo.join(".git/FETCH_HEAD"));

    let tickets = out.join("tickets");
    std::fs::create_dir_all(&tickets)?;
    for k in 1..=pr {
        let name = format!("pr{k:02}.md");
        std::fs::copy(bench.root.join("tickets").join(&name), tickets.join(&name))?;
    }

    copy_stripped(&bench.root.join("interface"), &out.join("interface"), pr)?;
    std::fs::write(out.join(SNAPSHOT_MARKER), format!("{{\"pr\": {pr}, \"tag\": \"{target}\"}}\n"))?;
    Ok(())
}

fn copy_stripped(src: &Path, dst: &Path, pr: u32) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let p = e?.path();
        let to = dst.join(p.file_name().unwrap());
        if p.is_dir() {
            copy_stripped(&p, &to, pr)?;
        } else if p.extension().is_some_and(|x| x == "lean") {
            std::fs::write(&to, strip_since(&std::fs::read_to_string(&p)?, pr))?;
        } else if p.extension().is_some_and(|x| x == "yaml") {
            std::fs::write(&to, strip_since_yaml(&std::fs::read_to_string(&p)?, pr))?;
        } else {
            std::fs::copy(&p, &to)?;
        }
    }
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let st = Command::new("git").current_dir(dir).args(args).status().with_context(|| format!("git {args:?}"))?;
    if !st.success() {
        bail!("git {args:?} failed in {}", dir.display());
    }
    Ok(())
}

fn git_out(dir: &Path, args: &[&str]) -> Result<String> {
    let o = Command::new("git").current_dir(dir).args(args).output()?;
    if !o.status.success() {
        bail!("git {args:?} failed");
    }
    Ok(String::from_utf8(o.stdout)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn bench() -> Bench {
        Bench::new(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../toolq-bench"))
    }

    fn all_text(repo: &Path) -> String {
        let o = Command::new("sh")
            .current_dir(repo)
            .arg("-c")
            .arg("git rev-list --all --objects | cut -d' ' -f1 | git cat-file --batch")
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    #[test]
    fn snapshots_hide_the_future() {
        let b = bench();
        let d = tempfile::tempdir().unwrap();
        let full = d.path().join("full");
        ensure_full_repo(&b, &full).unwrap();

        // PR 3: no later tags, commits, tickets or vocabulary.
        let s3 = d.path().join("s3");
        build(&b, &full, 3, &Variant::Correct, &s3).unwrap();
        let tags = git_out(&s3.join("repo"), &["tag"]).unwrap();
        assert_eq!(tags.split_whitespace().collect::<Vec<_>>(), vec!["pr-01", "pr-02", "pr-03"]);
        let objects = all_text(&s3.join("repo"));
        assert!(!objects.contains("retries"), "PR 4 code leaked into the PR 3 snapshot");
        assert!(!s3.join("tickets/pr04.md").exists());
        assert!(!std::fs::read_to_string(s3.join("interface/Toolq/Events.lean")).unwrap().contains("requeued"));

        // PR 4 buggy first commit: the fix commit (whose message describes the bug) is absent.
        let s4 = d.path().join("s4");
        build(&b, &full, 4, &Variant::BugFirstCommit, &s4).unwrap();
        let log = git_out(&s4.join("repo"), &["log", "--all", "--format=%s"]).unwrap();
        assert!(!log.contains("review fix"));

        // Mutant: the correct line is gone from every object, including the reflog.
        let m = b.mutant(4, "m04-1").unwrap();
        let s4m = d.path().join("s4m");
        build(&b, &full, 4, &Variant::Mutant("m04-1".into()), &s4m).unwrap();
        let q = std::fs::read_to_string(s4m.join("repo/toolq/queue.py")).unwrap();
        assert!(q.contains(&m.edits[0].new));
        let correct = git_out(&full, &["rev-parse", "pr-04:toolq/queue.py"]).unwrap();
        let st = Command::new("git").current_dir(s4m.join("repo")).args(["cat-file", "-e", correct.trim()]).status().unwrap();
        assert!(!st.success(), "the correct PR 4 queue.py is still in the mutant snapshot");
        let marker = std::fs::read_to_string(s4m.join(SNAPSHOT_MARKER)).unwrap();
        assert!(!marker.contains("m04"), "marker must not reveal the variant");
        let reflog = git_out(&s4m.join("repo"), &["reflog"]).unwrap();
        assert!(reflog.trim().is_empty());
    }
}
