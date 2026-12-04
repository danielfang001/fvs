"""Write the real-bug variant of the last PR into ground_truth/prs/<last>.yaml.

usage: python3 make_variants.py

The variant is the fix as it lands on the slice (ground_truth/fix_slice.patch, written by
make_versions.py: the fix PR's code change and its two test edits) undone, as
exact text edits on the last version: for each hunk, `old` is the hunk's fixed text and `new` its
original text, context lines included so each `old` occurs once. Applying them gives back the
buggy PR's merged code and tests exactly; run.py checks that each `old` occurs once.
The rest of the yaml (pr, tag, title, desc, tests) comes from CASE below.
"""
import re
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
CASE = {
    "version": "pr05",
    "pr": 5,
    "title": "feat(billing): allow SSO promo codes for approved teams",
    "upstream": {"buggy_pr": 1615, "fix_pr": 1616},
    "id": "treg-1615-1",
    "desc": ("The SSO promotion-code field is offered by team slug, and a team can rename its slug. "
             "Example: the approved team (id 1) is listed as `test-team`; after it renames itself to "
             "`test-team-2` its checkout no longer offers the promo field, and a new team (id 2) that takes "
             "the slug `test-team` gets it."),
    "tests": ["test_promo_codes_follow_the_approved_team_not_its_slug"],
}

def hunks(patch: str):
    file = None
    cur = None
    for line in patch.splitlines(keepends=True):
        if line.startswith("+++ "):
            # `diff -ru versions/pr05_buggy versions/pr05`: "+++ versions/pr05/<path>\t<date>"
            file = line[4:].split("\t")[0].strip().split("/", 2)[2]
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
    patch = (ROOT / "ground_truth" / "fix_slice.patch").read_text()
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
