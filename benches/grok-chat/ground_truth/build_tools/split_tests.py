"""Split a Rust test file into top-level items: (name, text)."""
import re

def split_items(text):
    lines = text.split("\n")
    items = []  # (name or None, [lines])
    cur = []
    i = 0
    while i < len(lines):
        ln = lines[i]
        if ln.startswith("#[") or ln.startswith("///"):
            cur.append(ln); i += 1; continue
        m = re.match(r"^(?:pub )?(?:async )?fn ([A-Za-z0-9_]+)", ln) or re.match(r"^(?:struct|impl|enum) ([A-Za-z0-9_]+)", ln)
        if m:
            block = cur + [ln]; cur = []
            # one-line item
            if not ln.rstrip().endswith("}") or ln.count("{") != ln.count("}"):
                i += 1
                while i < len(lines) and lines[i] != "}":
                    block.append(lines[i]); i += 1
                block.append(lines[i] if i < len(lines) else "")
            items.append((m.group(1), block)); i += 1
            continue
        if cur:
            items.append((None, cur)); cur = []
        items.append((None, [ln])); i += 1
    return items

def join(items):
    s = "\n".join("\n".join(b) for _, b in items)
    return re.sub(r"\n{3,}", "\n\n", s)
