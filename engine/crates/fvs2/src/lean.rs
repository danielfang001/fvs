//! Running Lake and reading what it says.

use anyhow::{Context, Result};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq)]
pub struct Diag {
    /// Path relative to the Lean package, like `Graph/Inv/Count.lean`.
    pub file: String,
    pub line: u32,
    pub error: bool,
    /// The message, up to a few lines.
    pub msg: String,
}

#[derive(Debug, Default)]
pub struct Build {
    /// Modules Lake reported as failed.
    pub failed: BTreeSet<String>,
    pub diags: Vec<Diag>,
    /// Last lines of output, for errors that aren't about one file.
    pub tail: String,
    pub ok: bool,
}

fn run(dir: &Path, args: &[&str]) -> Result<(bool, String)> {
    let o = Command::new("lake").args(args).current_dir(dir).output().with_context(|| format!("running lake {args:?} (is elan on PATH?)"))?;
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    Ok((o.status.success(), s))
}

pub fn build(dir: &Path) -> Result<Build> {
    let (ok, out) = run(dir, &["build"])?;
    let mut b = parse_build(&out);
    b.ok = ok;
    Ok(b)
}

/// `lake env lean <file>`: elaborate one file outside the library.
pub fn elaborate(dir: &Path, file: &str) -> Result<String> {
    Ok(run(dir, &["env", "lean", file])?.1)
}

/// Like `elaborate`, but kills Lean after `secs` seconds. Returns what Lean
/// printed so far and whether time ran out. Lean prints each command's
/// messages when that command finishes, so finished commands are kept.
pub fn elaborate_for(dir: &Path, file: &str, secs: u64) -> Result<(String, bool)> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let mut child = Command::new("lake")
        .args(["env", "lean", file])
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .context("running lake env lean (is elan on PATH?)")?;
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let t2 = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut timed_out = false;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if std::time::Instant::now() >= deadline {
            timed_out = true;
            // lake starts lean as a child: kill the whole group.
            let _ = Command::new("kill").args(["-KILL", &format!("-{}", child.id())]).status();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let mut s = String::from_utf8_lossy(&t1.join().unwrap_or_default()).into_owned();
    s.push_str(&String::from_utf8_lossy(&t2.join().unwrap_or_default()));
    Ok((s, timed_out))
}

fn diag_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^(?:(error|warning): )?([\w/.]+\.lean):(\d+):\d+: (?:(error|warning)(?:\([\w.]+\))?: )?(.*)$").unwrap())
}

pub fn parse_build(out: &str) -> Build {
    let failed_re = Regex::new(r"✖ \[\d+/\d+\] Building ([\w.]+)").unwrap();
    let mut b = Build::default();
    let lines: Vec<&str> = out.lines().collect();
    for m in failed_re.captures_iter(out) {
        b.failed.insert(m[1].to_string());
    }
    b.diags = parse_diags(&lines);
    b.tail = lines.iter().rev().take(15).rev().cloned().collect::<Vec<_>>().join("\n");
    b
}

pub fn parse_diags(lines: &[&str]) -> Vec<Diag> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some(c) = diag_re().captures(lines[i]) {
            let sev = c.get(1).or(c.get(4)).map(|m| m.as_str()).unwrap_or("info");
            let mut msg = c[5].to_string();
            let mut j = i + 1;
            while j < lines.len() && j < i + 8 && !diag_re().is_match(lines[j]) && !lines[j].starts_with('✖') && !lines[j].starts_with('✔') && !lines[j].starts_with("error: build failed") && !lines[j].starts_with("Some required") {
                msg.push('\n');
                msg.push_str(lines[j]);
                j += 1;
            }
            v.push(Diag { file: c[2].to_string(), line: c[3].parse().unwrap_or(0), error: sev == "error", msg: msg.trim_end().to_string() });
            i = j;
        } else {
            i += 1;
        }
    }
    v
}

/// `Graph/Inv/Count.lean` -> `Graph.Inv.Count`.
pub fn module_of(file: &str) -> String {
    file.trim_end_matches(".lean").replace('/', ".")
}

pub fn file_of(module: &str) -> String {
    format!("{}.lean", module.replace('.', "/"))
}

/// Modules each module imports, for the given modules.
pub fn imports(dir: &Path, modules: &[String]) -> BTreeMap<String, Vec<String>> {
    modules
        .iter()
        .map(|m| {
            let src = std::fs::read_to_string(dir.join(file_of(m))).unwrap_or_default();
            let im = src.lines().filter_map(|l| l.strip_prefix("import ")).map(|s| s.trim().to_string()).collect();
            (m.clone(), im)
        })
        .collect()
}

/// Modules that did not build because something they import failed.
pub fn blocked(imports: &BTreeMap<String, Vec<String>>, failed: &BTreeSet<String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    fn root_cause(m: &str, imports: &BTreeMap<String, Vec<String>>, failed: &BTreeSet<String>, seen: &mut BTreeSet<String>) -> Option<String> {
        if !seen.insert(m.to_string()) {
            return None;
        }
        for i in imports.get(m).into_iter().flatten() {
            if failed.contains(i) {
                return Some(i.clone());
            }
            if let Some(r) = root_cause(i, imports, failed, seen) {
                return Some(r);
            }
        }
        None
    }
    for m in imports.keys() {
        if failed.contains(m) {
            continue;
        }
        if let Some(r) = root_cause(m, imports, failed, &mut BTreeSet::new()) {
            out.insert(m.clone(), r);
        }
    }
    out
}

/// Declarations of a Lean file: (line, kind, full name).
pub fn decls(src: &str) -> Vec<(u32, String, String)> {
    let re = Regex::new(r"^(?:@\[[^\]]*\]\s*)?(?:private\s+|protected\s+|noncomputable\s+|partial\s+)*(theorem|lemma|def|abbrev|instance|structure|inductive|example)\s*([^\s:(\[{]*)").unwrap();
    let mut ns: Vec<String> = Vec::new();
    let mut v = Vec::new();
    for (i, l) in src.lines().enumerate() {
        if let Some(n) = l.strip_prefix("namespace ") {
            ns.push(n.trim().to_string());
        } else if l.starts_with("end ") && !ns.is_empty() && l[4..].trim() == ns.last().unwrap() {
            ns.pop();
        } else if let Some(c) = re.captures(l) {
            let short = c[2].to_string();
            let full = if short.is_empty() { format!("({})", &c[1]) } else if ns.is_empty() { short } else { format!("{}.{}", ns.join("."), short) };
            v.push((i as u32 + 1, c[1].to_string(), full));
        }
    }
    v
}

/// The declaration that contains `line`.
pub fn owner(decls: &[(u32, String, String)], line: u32) -> Option<&(u32, String, String)> {
    decls.iter().filter(|d| d.0 <= line).last()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lake_failures() {
        let out = "✖ [18/21] Building Graph.Inv.Count (2.8s)\nerror: Graph/Inv/Count.lean:64:23: omega could not prove the goal:\na possible counterexample\nerror: Graph/Inv/Count.lean:65:2: No goals to be solved\nerror: build failed\n";
        let b = parse_build(out);
        assert!(b.failed.contains("Graph.Inv.Count"));
        assert_eq!(b.diags.len(), 2);
        assert_eq!(b.diags[0].line, 64);
        assert!(b.diags[0].msg.contains("counterexample"));
        let d = parse_diags(&["Graph/Try/T6.lean:7590:4: error: Function expected at"]);
        assert_eq!(d[0].line, 7590);
        assert!(d[0].error);
    }

    #[test]
    fn finds_blocked_modules() {
        let mut im = BTreeMap::new();
        im.insert("Graph.Model".to_string(), vec![]);
        im.insert("Graph.Inv.Count".to_string(), vec!["Graph.Model".to_string()]);
        im.insert("Graph.Proofs.A".to_string(), vec!["Graph.Inv.Count".to_string()]);
        let failed: BTreeSet<String> = ["Graph.Model".to_string()].into();
        let b = blocked(&im, &failed);
        assert_eq!(b.get("Graph.Proofs.A").unwrap(), "Graph.Model");
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn names_declarations() {
        let src = "namespace Graph.Inv.Count\ntheorem inc : True := by\n  trivial\ndef inv : Nat := 1\nend Graph.Inv.Count\n";
        let d = decls(src);
        assert_eq!(owner(&d, 3).unwrap().2, "Graph.Inv.Count.inc");
        assert_eq!(owner(&d, 4).unwrap().2, "Graph.Inv.Count.inv");
    }
}
