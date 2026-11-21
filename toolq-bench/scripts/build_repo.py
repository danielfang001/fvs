"""Build the toolq git repository (the part the engine is allowed to see).

Creates ./repo with one commit per PR, tagged pr-01 .. pr-10. PR 4 has two
commits: its buggy first commit (tag pr-04-first-commit) and the fix (pr-04).

Usage: python scripts/build_repo.py [--out repo]
"""
import argparse
import os
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SEQUENCE = [
    ("pr01", "pr-01", "#1 Add a task queue for tool calls", "2026-01-05T10:00:00"),
    ("pr02", "pr-02", "#2 Split ToolQueue into task, buffer and queue modules", "2026-01-12T10:00:00"),
    ("pr03", "pr-03", "#3 Run tool calls on a pool of workers", "2026-01-20T10:00:00"),
    ("pr04-bug", "pr-04-first-commit", "#4 Retry failed tool calls", "2026-02-02T10:00:00"),
    ("pr04", "pr-04", "#4 Count the attempt before putting a failed task back (review fix)", "2026-02-03T10:00:00"),
    ("pr05", "pr-05", "#5 Take tasks in batches to cut lock contention", "2026-02-16T10:00:00"),
    ("pr06", "pr-06", "#6 Let urgent tool calls jump the queue", "2026-03-02T10:00:00"),
    ("pr07", "pr-07", "#7 Run several tool calls in parallel for one step", "2026-03-16T10:00:00"),
    ("pr08", "pr-08", "#8 Reject new tool calls when the queue is full", "2026-03-30T10:00:00"),
    ("pr09", "pr-09", "#9 Wake fewer workers and take locks less often", "2026-04-13T10:00:00"),
    ("pr10", "pr-10", "#10 Hand tasks to workers through a dispatcher thread", "2026-04-27T10:00:00"),
]


def git(repo, *args, env=None):
    subprocess.run(["git", *args], cwd=repo, check=True, env=env, stdout=subprocess.DEVNULL)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=str(ROOT / "repo"))
    out = Path(ap.parse_args().out)
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    git(out, "init", "-q", "-b", "main")
    for version, tag, message, date in SEQUENCE:
        for item in out.iterdir():
            if item.name != ".git":
                shutil.rmtree(item) if item.is_dir() else item.unlink()
        src = ROOT / "versions" / version
        shutil.copytree(src, out, dirs_exist_ok=True, ignore=shutil.ignore_patterns("__pycache__", ".pytest_cache"))
        git(out, "add", "-A")
        env = dict(os.environ, GIT_AUTHOR_DATE=date, GIT_COMMITTER_DATE=date,
                   GIT_AUTHOR_NAME="toolq dev", GIT_AUTHOR_EMAIL="dev@toolq.example",
                   GIT_COMMITTER_NAME="toolq dev", GIT_COMMITTER_EMAIL="dev@toolq.example")
        git(out, "commit", "-q", "-m", message, env=env)
        git(out, "tag", tag)
    print(f"built {out} with {len(SEQUENCE)} commits")


if __name__ == "__main__":
    main()
