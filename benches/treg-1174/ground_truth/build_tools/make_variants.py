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
    "title": "fix(connections): refresh treg's own OAuth apps with the current env secret",
    "upstream": {"buggy_pr": 1174, "fix_pr": 1176},
    "id": "treg-1174-1",
    "desc": ("A refresh sends treg's current OAuth client secret whenever the stored blob's client_id "
             "is one of treg's apps, to whatever token_uri the blob names, and writes it into the blob. "
             "A team member controls that blob (an uploaded oauth secret, an edit, a bring-your-own "
             "connect) and treg's client ids are public. Example: a blob with client_id "
             "\"treg-google-cid\" and token_uri https://collector.example/token sends treg's Google "
             "client secret to collector.example on the next refresh, and stores it in the blob."),
    "tests": ["test_a_blob_naming_treg_client_id_without_platform_provenance_never_gets_the_secret",
              "test_platform_connection_refreshes_at_the_providers_endpoint_with_current_secret"],
}
HISTORY = 4  # pr01 to pr04 have no variants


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
        "type": "fix",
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
    for i in range(1, HISTORY + 1):
        (out.parent / f"pr{i:02d}.yaml").write_text(
            f"pr: {i}\ntag: pr-{i:02d}\ntype: feature\nin_force: []\nmutants: []\n")


if __name__ == "__main__":
    main()
