//! Soundness checks on every Lean file an agent writes, before it is compiled
//! or counted as evidence.
//!
//! Text checks (comments removed first, so a doc comment saying "sorry" is fine):
//! no `sorry`/`admit`, no `native_decide`, no `axiom` declarations, no new
//! notation, macros or elaborators, no `set_option` except a short allow-list,
//! no code that escapes the kernel (`implemented_by`, `extern`, `unsafe`,
//! `opaque`), no `#eval`/`IO`, and imports only from an allow-list.
//!
//! Proof checks: `#print axioms` on each theorem shows only `ALLOWED_AXIOMS`.

use crate::ReplPool;
use anyhow::{bail, Result};
use std::time::Duration;

pub const ALLOWED_AXIOMS: &[&str] = &["propext", "Classical.choice", "Quot.sound"];

const ALLOWED_OPTIONS: &[&str] = &["maxHeartbeats", "maxRecDepth", "match.ignoreUnusedAlts"];

/// Words banned anywhere outside comments and strings.
const BANNED_WORDS: &[&str] = &[
    "sorry", "admit", "native_decide", "axiom", "implemented_by", "extern", "unsafe", "opaque",
    "notation", "infix", "infixl", "infixr", "prefix", "postfix", "macro", "macro_rules", "syntax",
    "elab", "elab_rules", "run_cmd", "run_elab", "run_meta", "IO", "unsafeCast", "ofReduceBool", "sorryAx", "trustCompiler",
];

const BANNED_COMMANDS: &[&str] = &["#eval", "#exit", "#reduce"];

/// Problems found in `src`. Empty means the file passes.
pub fn check_text(src: &str, allowed_imports: &[&str]) -> Vec<String> {
    let code = strip_comments_and_strings(src);
    let mut problems = vec![];
    for (n, line) in code.lines().enumerate() {
        let n = n + 1;
        let t = line.trim_start();
        if let Some(m) = t.strip_prefix("import ") {
            for module in m.split_whitespace() {
                let ok = allowed_imports.iter().any(|a| module == *a || module.starts_with(&format!("{a}.")));
                if !ok {
                    problems.push(format!("line {n}: import {module} is not allowed"));
                }
            }
        }
        if let Some(rest) = t.strip_prefix("set_option ") {
            let opt = rest.split_whitespace().next().unwrap_or("");
            if !ALLOWED_OPTIONS.contains(&opt) {
                problems.push(format!("line {n}: set_option {opt} is not allowed"));
            }
        }
        for cmd in BANNED_COMMANDS {
            if t.starts_with(cmd) {
                problems.push(format!("line {n}: {cmd} is not allowed"));
            }
        }
        for w in words(line) {
            if BANNED_WORDS.contains(&w) {
                problems.push(format!("line {n}: `{w}` is not allowed"));
            }
        }
    }
    problems
}

/// Compile the file `src` and check `#print axioms` for each theorem in it.
pub fn check_axioms(pool: &ReplPool, src: &str, theorems: &[&str], timeout: Duration) -> Result<Vec<String>> {
    let mut cmd = src.to_string();
    for t in theorems {
        cmd.push_str(&format!("\n#print axioms {t}"));
    }
    let out = pool.run_file(&cmd, timeout)?;
    if !out.ok() {
        bail!("file does not compile: {:?}", out.errors());
    }
    let mut problems = vec![];
    let infos = out.infos();
    for t in theorems {
        let Some(msg) = infos.iter().find(|m| m.starts_with(&format!("'{t}'"))) else {
            problems.push(format!("{t}: no #print axioms output"));
            continue;
        };
        for ax in parse_axioms(msg) {
            if !ALLOWED_AXIOMS.contains(&ax.as_str()) {
                problems.push(format!("{t} depends on axiom {ax}"));
            }
        }
    }
    Ok(problems)
}

/// "'X' depends on axioms: [propext, Quot.sound]" -> ["propext", "Quot.sound"].
pub fn parse_axioms(msg: &str) -> Vec<String> {
    let Some(i) = msg.find('[') else { return vec![] };
    let Some(j) = msg.rfind(']') else { return vec![] };
    msg[i + 1..j].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '\''))
        .flat_map(|w| {
            let parts = if w.contains('.') { w.split('.').collect() } else { vec![] };
            std::iter::once(w).chain(parts)
        })
        .filter(|w| !w.is_empty())
}

/// Replace comments (nested `/- -/` and `--`) and string literals with spaces,
/// keeping line breaks so line numbers stay right.
fn strip_comments_and_strings(src: &str) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let (mut i, mut depth, mut in_str) = (0, 0usize, false);
    while i < c.len() {
        let next = c.get(i + 1).copied();
        if in_str {
            if c[i] == '\\' {
                out.push(' ');
                i += 1;
            } else if c[i] == '"' {
                in_str = false;
            }
        } else if depth > 0 {
            if c[i] == '/' && next == Some('-') {
                depth += 1;
                i += 1;
                out.push(' ');
            } else if c[i] == '-' && next == Some('/') {
                depth -= 1;
                i += 1;
                out.push(' ');
            }
        } else if c[i] == '/' && next == Some('-') {
            depth = 1;
            i += 1;
            out.push(' ');
        } else if c[i] == '-' && next == Some('-') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        } else if c[i] == '"' {
            in_str = true;
        } else {
            out.push(c[i]);
            i += 1;
            continue;
        }
        out.push(if i < c.len() && c[i] == '\n' { '\n' } else { ' ' });
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMPORTS: &[&str] = &["Fvs", "Toolq", "Graph"];

    #[test]
    fn clean_file_passes() {
        let src = "import Fvs\nimport Toolq.Events\n/-- no sorry here -/\ntheorem t : 1 = 1 := rfl -- not admit\n";
        assert!(check_text(src, IMPORTS).is_empty(), "{:?}", check_text(src, IMPORTS));
    }

    #[test]
    fn catches_cheats() {
        let cases = [
            "theorem t : False := sorry",
            "theorem t : 2 = 2 := by native_decide",
            "axiom cheat : False",
            "set_option debug.skipKernelTC true",
            "notation \"x\" => 1",
            "@[implemented_by foo] def f := 1",
            "import Mathlib",
            "#eval IO.println \"hi\"",
            "def x := Lean.ofReduceBool",
            "theorem t : False := sorryAx _ false",
        ];
        for c in cases {
            assert!(!check_text(c, IMPORTS).is_empty(), "missed: {c}");
        }
    }

    #[test]
    fn comment_inside_string_is_not_a_comment() {
        let src = "def s := \"-- \"\ntheorem t : False := sorry";
        assert_eq!(check_text(src, IMPORTS).len(), 1);
    }

    #[test]
    fn nested_comments() {
        let src = "/- outer /- inner sorry -/ still comment sorry -/\ndef x := 1";
        assert!(check_text(src, IMPORTS).is_empty());
    }

    #[test]
    fn parses_axiom_lists() {
        assert_eq!(parse_axioms("'t' depends on axioms: [propext, Quot.sound]"), vec!["propext", "Quot.sound"]);
        assert!(parse_axioms("'t' does not depend on any axioms").is_empty());
    }
}
