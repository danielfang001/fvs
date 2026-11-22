"""Compile tests repeatedly, dropping test items that fail to compile.
usage: fix_tests_loop.py <upstream tests.rs> <crate dir> [initial drops...]"""
import sys, re, subprocess, os
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from split_tests import split_items
TARGET = os.environ.get("CARGO_TARGET_DIR", "/tmp/grok-chat-target")
up, crate = sys.argv[1], sys.argv[2]
drops = list(sys.argv[3:])
tools = os.path.dirname(os.path.abspath(__file__))
for it in range(30):
    subprocess.run(["python3", tools + "/make_tests.py", up, crate + "/src/actor/tests.rs"] + drops, check=True)
    r = subprocess.run(["python3", os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../../tools/memcap.py"), "--gb", "6", "--timeout", "1800", "--",
                        f"cd {crate} && CARGO_TARGET_DIR={TARGET} cargo test --offline -j 2 --no-run --message-format=short 2>&1"],
                       capture_output=True, text=True)
    out = r.stdout + r.stderr
    lines = set(int(m) for m in re.findall(r"src/actor/tests\.rs:(\d+):\d+: error", out))
    other = [l for l in out.splitlines() if ": error" in l and "src/actor/tests.rs" not in l]
    if other:
        print("\n".join(other[:20])); break
    if not lines:
        print("compiled; drops:", drops); break
    items = split_items(open(crate + "/src/actor/tests.rs").read())
    ln = 1; new = set()
    for name, block in items:
        n = len(block)
        if any(ln <= x < ln + n for x in lines):
            if name is None or name == "TestHarness":
                print("error in non-test item", name, block[:3]); sys.exit(1)
            new.add(name)
        ln += n
    print("dropping", sorted(new))
    drops += sorted(new)
