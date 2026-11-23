"""Write tickets/prNN.md from the upstream PRs' own title and description.

usage: python3 make_tickets.py

The text is the PR's, verbatim. Removed only: the "Generated with Claude Code" footer,
image tags, and HTML comments left by the PR template. Nothing is added.
Needs `gh` signed in to read superdesigndev/treg.
"""
import json, re, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REPO = "superdesigndev/treg"
PRS = [1398, 1399, 1404, 1407, 1409]  # bench PRs 1 to 5


def clean(body: str) -> str:
    body = body.replace("\r\n", "\n")
    body = re.sub(r"\n*🤖 Generated with \[Claude Code\]\([^)]*\)\s*$", "\n", body)
    body = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", body)
    body = re.sub(r"<img[^>]*>", "", body)
    body = re.sub(r"<!--.*?-->", "", body, flags=re.S)
    return body.strip() + "\n"


def main():
    out = ROOT / "tickets"
    out.mkdir(exist_ok=True)
    for i, n in enumerate(PRS, 1):
        d = json.loads(subprocess.run(["gh", "pr", "view", str(n), "-R", REPO, "--json", "title,body"],
                                      check=True, capture_output=True, text=True).stdout)
        (out / f"pr{i:02d}.md").write_text(f"# {d['title']} (#{n})\n\n{clean(d['body'])}")
        print(f"pr{i:02d}.md <- #{n}")


if __name__ == "__main__":
    main()
