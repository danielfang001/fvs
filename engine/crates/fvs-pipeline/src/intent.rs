//! Gate layer 3: does each new spec say what the ticket asks?
//!
//! Two agent calls, each in its own folder so it sees only what it should:
//! 1. Back-translation: a fresh agent reads the Lean specs, stripped of every
//!    comment, doc string and requirement tag, and writes what each one
//!    requires in plain English. It never sees the ticket.
//! 2. Checklist: another agent compares the ticket's requirements with the
//!    drafts (doc, tags and back-translation) and the locked specs, and says
//!    which requirement each spec covers, which requirements nothing covers,
//!    and where a doc says something the Lean doesn't.
//!
//! Layer 3 never blocks; what it finds raises the review level.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Remove comments, and blank out the strings that carry intent (`doc`,
/// `reason`, `requirement`) and the `covers` tags, so only definitions and
/// names are left.
pub fn strip_spec_source(src: &str) -> String {
    let mut out = String::new();
    let cs: Vec<char> = src.chars().collect();
    let (mut i, mut depth, mut in_str) = (0, 0usize, false);
    while i < cs.len() {
        let (c, next) = (cs[i], cs.get(i + 1).copied());
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = next {
                    out.push(n);
                    i += 1;
                }
            } else if c == '"' {
                in_str = false;
            }
        } else if depth > 0 {
            if c == '/' && next == Some('-') {
                depth += 1;
                i += 1;
            } else if c == '-' && next == Some('/') {
                depth -= 1;
                i += 1;
            }
        } else if c == '/' && next == Some('-') {
            depth = 1;
            i += 1;
        } else if c == '-' && next == Some('-') {
            while i < cs.len() && cs[i] != '\n' {
                i += 1;
            }
            continue;
        } else {
            if c == '"' {
                in_str = true;
            }
            out.push(c);
        }
        i += 1;
    }
    let s = regex::Regex::new(r#"\b(doc|reason|requirement)\s*:=\s*"(?:[^"\\]|\\.)*""#).unwrap().replace_all(&out, r#"$1 := """#);
    let s = regex::Regex::new(r"\bcovers\s*:=\s*\[[^\]]*\]").unwrap().replace_all(&s, "covers := []");
    // Drop the blank lines left behind.
    let mut text = String::new();
    let mut blank = 0;
    for l in s.lines() {
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        text.push_str(l.trim_end());
        text.push('\n');
    }
    text
}

/// The back-translation folder: stripped spec files of every PR so far, and the
/// fixed event vocabulary and spec library (whose comments stay: they describe
/// events, not this PR's intent).
pub fn prepare_translate(ws: &Path, dir: &Path) -> Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir.join("specs"))?;
    std::fs::create_dir_all(dir.join("ref"))?;
    for e in std::fs::read_dir(ws.join("Graph/Specs"))? {
        let p = e?.path();
        if p.extension().is_some_and(|x| x == "lean") {
            let src = std::fs::read_to_string(&p)?;
            std::fs::write(dir.join("specs").join(p.file_name().unwrap()), strip_spec_source(&src))?;
        }
    }
    let ns = crate::check::read_project(ws)?.namespace;
    for f in [format!("{ns}/Events.lean"), format!("{ns}/WF.lean"), "Fvs/Spec.lean".to_string()] {
        let name = Path::new(&f).file_name().unwrap();
        std::fs::copy(ws.join("ref").join(&f), dir.join("ref").join(name)).with_context(|| format!("copying ref/{f}"))?;
    }
    Ok(())
}

pub fn read_translations(dir: &Path) -> Result<BTreeMap<String, String>> {
    let f = dir.join("translations.json");
    serde_json::from_str(&std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?).context("translations.json is not a JSON object of strings")
}

/// What the checklist agent sees about each new draft.
#[derive(Serialize)]
pub struct JudgeDraft<'a> {
    pub name: &'a str,
    pub level: &'a str,
    pub covers: &'a [String],
    pub doc: &'a str,
    pub replaces: Option<&'a str>,
    /// What a reader who never saw the ticket says the Lean requires.
    pub back_translation: &'a str,
}

#[derive(Serialize)]
pub struct JudgeLocked<'a> {
    pub name: &'a str,
    pub pr: i64,
    pub level: &'a str,
    pub doc: &'a str,
    /// How it fared on this PR's model (`proved`, `counterexample`, ...).
    pub on_new_model: &'a str,
}

pub fn prepare_judge(dir: &Path, ticket: &str, drafts: &[JudgeDraft], locked: &[JudgeLocked], removals: &serde_json::Value) -> Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("ticket.md"), ticket)?;
    std::fs::write(dir.join("drafts.json"), serde_json::to_string_pretty(drafts)?)?;
    std::fs::write(dir.join("locked.json"), serde_json::to_string_pretty(locked)?)?;
    std::fs::write(dir.join("removals.json"), serde_json::to_string_pretty(removals)?)?;
    Ok(())
}

#[derive(Deserialize, Serialize, Debug, Clone, Default)]
pub struct SpecAlign {
    pub name: String,
    /// The doc comment says what the Lean says.
    pub doc_matches: bool,
    #[serde(default)]
    pub doc_note: String,
    /// Requirements this spec serves.
    #[serde(default)]
    pub requirements: Vec<String>,
    /// The spec promises something no requirement or hazard asks for.
    #[serde(default)]
    pub scope_creep: bool,
    #[serde(default)]
    pub note: String,
}

#[derive(Deserialize, Serialize, Debug, Clone, Default)]
pub struct ReqAlign {
    pub id: String,
    /// `"yes"`, `"no"`, `"partly"`, or `"n/a"` for a requirement that describes no behavior.
    pub met: String,
    #[serde(default)]
    pub covered_by: Vec<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Deserialize, Serialize, Debug, Clone, Default)]
pub struct Alignment {
    #[serde(default)]
    pub specs: Vec<SpecAlign>,
    #[serde(default)]
    pub requirements: Vec<ReqAlign>,
}

pub fn read_alignment(dir: &Path) -> Result<Alignment> {
    let f = dir.join("alignment.json");
    serde_json::from_str(&std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?).context("alignment.json does not have the expected shape")
}

/// The problems layer 3 flags, one sentence each.
pub fn findings(a: &Alignment, drafts: &[String]) -> Vec<String> {
    let mut out = vec![];
    for d in drafts {
        match a.specs.iter().find(|s| &s.name == d) {
            None => out.push(format!("{d}: the checklist said nothing about it.")),
            Some(s) => {
                if !s.doc_matches {
                    out.push(format!("{d}: its doc and its Lean disagree: {}", s.doc_note));
                }
                if s.scope_creep {
                    out.push(format!("{d}: promises more than the ticket asks: {}", s.note));
                }
            }
        }
    }
    for r in &a.requirements {
        match r.met.as_str() {
            "no" => out.push(format!("{}: no spec covers it. {}", r.id, r.note)),
            "partly" => out.push(format!("{}: only partly covered. {}", r.id, r.note)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_docs_and_tags() {
        let src = r#"/-! # Header: R3 says start order -/
namespace Graph.Specs
/-- With one worker, tasks start in order. -/
def a : Nat := 1 -- why: R3
/- nested /- comment -/ still -/
def s : String := "keep -- this"
end Graph.Specs
def drafts := [{ name := "a", covers := ["R3", "hazard:ordering"], doc := "Says \"order\".", spec := a }]
def removals := [{ spec := "b", requirement := "R2", reason := "gone" }]
"#;
        let t = strip_spec_source(src);
        assert!(!t.contains("R3") && !t.contains("order") && !t.contains("why") && !t.contains("nested") && !t.contains("gone"), "{t}");
        assert!(t.contains(r#"name := "a""#) && t.contains(r#""keep -- this""#) && t.contains("covers := []") && t.contains("def a : Nat := 1"), "{t}");
    }

    #[test]
    fn findings_name_mismatches_gaps_and_creep() {
        let a = Alignment {
            specs: vec![
                SpecAlign { name: "x".into(), doc_matches: false, doc_note: "the Lean allows two workers".into(), ..Default::default() },
                SpecAlign { name: "y".into(), doc_matches: true, scope_creep: true, note: "also orders retries".into(), ..Default::default() },
            ],
            requirements: vec![
                ReqAlign { id: "R1".into(), met: "yes".into(), ..Default::default() },
                ReqAlign { id: "R2".into(), met: "no".into(), note: "nothing about shutdown".into(), ..Default::default() },
                ReqAlign { id: "R3".into(), met: "n/a".into(), ..Default::default() },
            ],
        };
        let f = findings(&a, &["x".into(), "y".into(), "z".into()]);
        assert_eq!(f.len(), 4, "{f:?}");
        assert!(f[0].contains("disagree") && f[1].contains("more than") && f[2].contains("said nothing") && f[3].starts_with("R2"));
    }
}
