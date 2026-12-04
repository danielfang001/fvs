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
    "title": "fix(security): forward the MCP caller's address on every internal call; warn only for proxied requests",
    "upstream": {"buggy_pr": 961, "fix_pr": 972},
    "id": "treg-961-1",
    "desc": ("The relay passes the edge's client-address header upstream. Since this PR every in-process "
             "MCP call to treg's API carries the caller's address in `TREG_CLIENT_IP_HEADER` "
             "(`cf-connecting-ip` behind Cloudflare), and an MCP `call` reaches the provider through the "
             "relay, which drops `x-forwarded-*` but not that header. A Cloudflare-fronted provider answers "
             "any request carrying it with 403 error 1000, so every MCP call to such a provider fails "
             "(and a routed call falls through to the next, often pricier, child). Direct callers' "
             "Cloudflare headers (`cf-ray`, `true-client-ip`, `cdn-loop`) also leak upstream."),
    "tests": ["test_mcp_call_never_relays_the_edge_address_upstream",
              "test_a_direct_callers_cloudflare_headers_are_stripped"],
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


if __name__ == "__main__":
    main()
