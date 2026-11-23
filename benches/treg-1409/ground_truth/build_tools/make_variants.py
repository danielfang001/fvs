"""Write the real-bug variant of the last PR into ground_truth/prs/<last>.yaml.

usage: python3 make_variants.py

The variant is the fix patch (ground_truth/fix.patch, the fix PR's code changes) undone, as
exact text edits on the last version: for each hunk, `old` is the hunk's fixed text and `new` its
original text, context lines included so each `old` occurs once. Applying them gives back the
buggy PR's merged code exactly; run.py checks that each `old` occurs once.
The rest of the yaml (pr, tag, title, desc, tests) comes from CASE below.
"""
import re
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
CASE = {
    "version": "pr05",
    "pr": 5,
    "title": "feat(routing): a quoted_absent transform, so a page that ignores the quoted phrase is not a hit",
    "upstream": {"buggy_pr": 1409, "fix_pr": 1412},
    "id": "treg-1409-1",
    "desc": ("quoted_absent counts a phrase the search excludes (`-\"careers\"`, `-intitle:\"jobs\"`) as one "
             "the rows must mention. Example: `Acme pricing -\"careers\"` with the row \"Acme pricing plans\" "
             "is judged a miss, so the route moves on (each attempt billed) and can end with no answer."),
    "tests": ["test_an_excluded_quoted_phrase_is_not_asked_for"],
}


def hunks(patch: str):
    file = None
    cur = None
    for line in patch.splitlines(keepends=True):
        if line.startswith("+++ b/"):
            file = line[6:].strip()
        elif line.startswith("@@"):
            if cur:
                yield cur
            cur = {"file": file, "old": "", "new": ""}
        elif cur is not None and line[:1] in " +-" and not line.startswith(("+++", "---")):
            body = line[1:]
            if line[0] in " +":
                cur["old"] += body  # the fixed text
            if line[0] in " -":
                cur["new"] += body  # the buggy text
        elif line.startswith("diff "):
            if cur:
                yield cur
            cur = None
    if cur:
        yield cur


class Literal(str):
    pass


yaml.add_representer(Literal, lambda d, s: d.represent_scalar("tag:yaml.org,2002:str", s, style="|"))


def main():
    patch = (ROOT / "ground_truth" / "fix.patch").read_text()
    edits = [{"file": h["file"], "old": Literal(h["old"]), "new": Literal(h["new"])} for h in hunks(patch)]
    doc = {
        "pr": CASE["pr"],
        "tag": f"pr-{CASE['pr']:02d}",
        "title": CASE["title"],
        "type": "feature",
        "upstream": CASE["upstream"],
        "in_force": [],
        "mutants": [{
            "id": CASE["id"],
            "guarantee": "real-bug",
            "desc": CASE["desc"],
            "edits": edits,
            "tests": CASE["tests"],
        }],
    }
    out = ROOT / "ground_truth" / "prs" / f"{CASE['version']}.yaml"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(yaml.dump(doc, sort_keys=False, allow_unicode=True, width=1000))
    print(out, len(edits), "edits")


if __name__ == "__main__":
    main()
