//! Check results as data, read back from the check sentences the engine
//! stores on each node (`nodes.checks`). The sentences are the engine's own
//! format, so reading them back is reliable, and runs made before this
//! module existed get results without being rerun. New runs go through the
//! same code: there is one place that turns a sentence into a result.

use crate::graph::Check;
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bounded checks: every run up to `DEPTH` steps, at most `BUDGET` run
/// prefixes per config. The pipeline's bounded checks use these too.
pub const DEPTH: u32 = 14;
pub const BUDGET: u64 = 300_000;

/// The proof check's axioms when the sentence only says "Lean's standard axioms".
pub const STANDARD_AXIOMS: [&str; 3] = ["propext", "Classical.choice", "Quot.sound"];

/// The check a spec gets when gate layer 3 (back-translation and checklist)
/// ran on it and found nothing.
pub const INTENT_OK: &str = "Intent check: nothing found.";

/// A config's fields in the order the model declares them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Inputs(pub Vec<(String, Value)>);

impl Serialize for Inputs {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

/// One config of a bounded check.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Config {
    /// The config's fields, by name: `{ submits := [3], cancels := 0 }` is
    /// `{"submits": [3], "cancels": 0}`. A value that doesn't read as a
    /// number, bool or list of those stays a string.
    pub inputs: Inputs,
    /// Model steps of a run that breaks the property, or null.
    pub counterexample: Option<Vec<String>>,
    /// Run prefixes the search tried.
    pub states: u64,
    /// False when the search hit its budget before trying every run up to the depth.
    pub complete: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum CheckResult {
    Examples {
        passed: u32,
        failed: u32,
        /// Each example, when the export could read them (see `Example`).
        #[serde(skip_serializing_if = "Option::is_none")]
        examples: Option<Vec<Example>>,
    },
    Bounded {
        /// The model the search ran on (filled in by the export).
        model: Option<String>,
        depth: u32,
        limit: u64,
        configs: Vec<Config>,
    },
    Proof {
        #[serde(skip_serializing_if = "Option::is_none")]
        theorem: Option<String>,
        axioms: Vec<String>,
    },
    Covers { requirements: Vec<String>, hazards: Vec<String> },
    WellFormed {
        proved: bool,
        theorem: Option<String>,
        /// The small-run checks of well-formedness, when there are any.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        configs: Vec<Config>,
    },
    TypeChecks,
    Describes { files: Vec<String>, commit: String },
    Intent { ok: bool, reason: String },
    BackTranslation { text: String },
    /// A spec the model breaks (rejected at admission).
    Counterexample {
        #[serde(rename = "kernelChecked")]
        kernel_checked: bool,
        /// A proof of the spec's negation, when that is how it was refuted.
        theorem: Option<String>,
        configs: Vec<Config>,
    },
    Superseded { by: String },
    Other { kind: String, text: String },
}

/// The results for a node's checks, in order. Sentences that say nothing a
/// node's status or kind doesn't already say give no result. All
/// well-formedness checks of a model become one `well_formed` result.
pub fn results(checks: &[Check]) -> Vec<CheckResult> {
    let mut out: Vec<CheckResult> = vec![];
    for c in checks {
        let Some(r) = result(c) else { continue };
        if let CheckResult::WellFormed { proved, theorem, configs } = &r {
            if let Some(CheckResult::WellFormed { proved: p, theorem: t, configs: cs }) =
                out.iter_mut().find(|x| matches!(x, CheckResult::WellFormed { .. }))
            {
                *p |= *proved;
                if t.is_none() {
                    t.clone_from(theorem);
                }
                cs.extend(configs.iter().cloned());
                continue;
            }
        }
        out.push(r);
    }
    out
}

/// One check sentence as a result. `None` for the sentences that need none.
pub fn result(c: &Check) -> Option<CheckResult> {
    let t = c.text.as_str();
    let other = || CheckResult::Other { kind: c.kind.clone(), text: c.text.clone() };
    if t == "Waiting for a person's audit." || t == "Written modeling assumption. Not proven." {
        return None;
    }
    if t == "type-checks" {
        return Some(CheckResult::TypeChecks);
    }
    if let Some(n) = t.strip_suffix(" examples behave as expected.") {
        return Some(match n.parse() {
            Ok(n) if c.kind == "ok" => CheckResult::Examples { passed: n, failed: 0, examples: None },
            _ => other(),
        });
    }
    if let Some(b) = t.strip_prefix("Bounded check only") {
        return Some(CheckResult::Bounded { model: None, depth: DEPTH, limit: BUDGET, configs: configs(b) });
    }
    if t == "Proved; depends only on Lean's standard axioms." {
        return Some(CheckResult::Proof { theorem: None, axioms: STANDARD_AXIOMS.map(String::from).to_vec() });
    }
    // 'Graph.Proofs.x_V1' depends on axioms: [propext, Quot.sound]
    if let Some((thm, ax)) = t.split_once(" depends on axioms: ") {
        if let Some(ax) = ax.strip_prefix('[').and_then(|a| a.strip_suffix(']')) {
            return Some(CheckResult::Proof {
                theorem: Some(thm.trim_matches('\'').to_string()),
                axioms: split_top(ax).into_iter().map(|a| a.to_string()).collect(),
            });
        }
    }
    if let Some(list) = t.strip_prefix("Covers ").and_then(|l| l.strip_suffix('.')) {
        let (mut requirements, mut hazards) = (vec![], vec![]);
        for x in list.split(", ").map(str::trim).filter(|x| !x.is_empty()) {
            match x.strip_prefix("hazard:") {
                Some(h) => hazards.push(h.to_string()),
                None => requirements.push(x.to_string()),
            }
        }
        return Some(CheckResult::Covers { requirements, hazards });
    }
    if let Some(thm) = t.strip_prefix("Every run is well-formed (").and_then(|x| x.strip_suffix(").")) {
        return Some(CheckResult::WellFormed { proved: true, theorem: Some(thm.to_string()), configs: vec![] });
    }
    if t.starts_with("Well-formed on small runs only") {
        return Some(CheckResult::WellFormed { proved: false, theorem: None, configs: vec![] });
    }
    if let Some(b) = t.strip_prefix("WF holds on bounded runs: ") {
        return Some(CheckResult::WellFormed { proved: false, theorem: None, configs: configs(b) });
    }
    // "Describes a.py, b.py at pr01. Not proven to match the code."
    if let Some((files, commit)) = t
        .strip_prefix("Describes ")
        .and_then(|x| x.strip_suffix(". Not proven to match the code."))
        .and_then(|x| x.rsplit_once(" at "))
    {
        return Some(CheckResult::Describes { files: files.split(", ").map(String::from).collect(), commit: commit.to_string() });
    }
    if t == INTENT_OK && c.kind == "ok" {
        return Some(CheckResult::Intent { ok: true, reason: String::new() });
    }
    if let Some(r) = t.strip_prefix("Intent check: ") {
        return Some(CheckResult::Intent { ok: c.kind != "failed", reason: r.to_string() });
    }
    if let Some((_, text)) = t.strip_prefix("Back-translation").and_then(|x| x.split_once("): ").or_else(|| x.split_once(": "))) {
        return Some(CheckResult::BackTranslation { text: text.to_string() });
    }
    if let Some(by) = t.strip_prefix("Superseded by ").and_then(|x| x.strip_suffix('.')) {
        return Some(CheckResult::Superseded { by: by.to_string() });
    }
    // A rejected spec: "kernel-checked proof Graph.Proofs.x_V3_false", or
    // "kernel-checked FAIL the model breaks ...: x | { .. } | cex (some [..]) | ...",
    // or the same starting "NOT kernel-confirmed ".
    for (prefix, kernel_checked) in [("kernel-checked ", true), ("NOT kernel-confirmed ", false)] {
        if let Some(rest) = t.strip_prefix(prefix) {
            let theorem = rest.strip_prefix("proof ").map(|x| x.trim().to_string());
            return Some(CheckResult::Counterexample { kernel_checked, theorem, configs: configs(rest) });
        }
    }
    Some(other())
}

/// One example as the engine's Lean program prints it (and as the
/// `examples` table keeps it, in `trace`): Lean's `repr` of the run, not yet
/// made readable.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
pub struct ExampleDump {
    pub pr: u32,
    pub spec: String,
    pub good: bool,
    pub note: String,
    /// Whether the spec held on the run; null when the model can't take the
    /// run's steps or no draft has the example's spec name.
    pub holds: Option<bool>,
    pub run: DumpRun,
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum DumpRun {
    /// `config` is the config's `repr`, each step a step's `repr`.
    Model { config: String, steps: Vec<String> },
    /// Each event's `repr`, like `Fvs.Ev.ext (Toolq.Ext.accepted 1)`.
    Trace { events: Vec<String>, complete: bool },
}

/// One example of a spec, as served.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Example {
    /// True when the spec must hold on the run, false when it must reject it.
    pub good: bool,
    pub note: String,
    /// The spec did what `good` asks.
    pub passed: bool,
    pub run: ExampleRun,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum ExampleRun {
    Model {
        /// The model the steps run on (filled in by the export).
        model: Option<String>,
        config: Inputs,
        /// Model steps, written like a bounded config's `counterexample`.
        steps: Vec<String>,
    },
    Trace {
        /// Events as an examples file writes them: `accepted 1`, `callEnded 1 1 .ok`.
        events: Vec<String>,
        complete: bool,
    },
}

/// The `example {json}` lines of the examples program's output.
pub fn example_dumps(out: &str) -> Vec<ExampleDump> {
    out.lines().filter_map(|l| l.strip_prefix("example ")).filter_map(|j| serde_json::from_str(j).ok()).collect()
}

impl ExampleDump {
    pub fn served(&self) -> Example {
        let run = match &self.run {
            DumpRun::Model { config, steps } => {
                let inner = config.trim().strip_prefix('{').and_then(|x| x.strip_suffix('}'));
                let config = match inner {
                    Some(f) => fields(f),
                    None => Inputs(vec![("config".into(), value(config.trim()))]),
                };
                ExampleRun::Model { model: None, config, steps: steps.clone() }
            }
            DumpRun::Trace { events, complete } => ExampleRun::Trace { events: events.iter().map(|e| event_text(e)).collect(), complete: *complete },
        };
        Example { good: self.good, note: self.note.clone(), passed: self.holds == Some(self.good), run }
    }
}

/// An event's `repr` as an examples file writes it, without the `ext`/`impl`
/// wrapper and the namespaces: `Fvs.Ev.ext (Toolq.Ext.callEnded 1 1 (Toolq.Ret.ok))`
/// is `callEnded 1 1 .ok`.
pub fn event_text(repr: &str) -> String {
    let mut s = repr.trim();
    for w in ["Fvs.Ev.ext ", "Fvs.Ev.impl "] {
        if let Some(x) = s.strip_prefix(w) {
            s = x.trim();
            if s.starts_with('(') && s.ends_with(')') && split_top(&s[1..s.len() - 1]).len() == 1 {
                s = &s[1..s.len() - 1];
            }
        }
    }
    // `A.B.c` becomes `.c`.
    let mut out = String::new();
    let cs: Vec<char> = s.chars().collect();
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '\'' || c == '.';
    let mut i = 0;
    while i < cs.len() {
        let start_of_word = i == 0 || !ident(cs[i - 1]);
        if start_of_word && cs[i].is_uppercase() {
            let mut j = i;
            while j < cs.len() && ident(cs[j]) {
                j += 1;
            }
            let word: String = cs[i..j].iter().collect();
            let parts: Vec<&str> = word.split('.').collect();
            let qualified = parts.len() >= 2
                && parts[..parts.len() - 1].iter().all(|p| p.starts_with(|c: char| c.is_uppercase()))
                && parts[parts.len() - 1].starts_with(|c: char| c.is_lowercase() || c == '_');
            if qualified {
                out.push('.');
                out.push_str(parts[parts.len() - 1]);
            } else {
                out.push_str(&word);
            }
            i = j;
        } else {
            out.push(cs[i]);
            i += 1;
        }
    }
    // The event's own name has no dot, and `(.ok)` is `.ok`.
    let out = out.strip_prefix('.').unwrap_or(&out).to_string();
    let mut tidy = String::new();
    let mut rest = out.as_str();
    while let Some(i) = rest.find("(.") {
        let after = &rest[i + 1..];
        let end = after.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\'' || c == '.')).unwrap_or(after.len());
        if after[end..].starts_with(')') && end > 1 {
            tidy.push_str(&rest[..i]);
            tidy.push_str(&after[..end]);
            rest = &after[end + 1..];
        } else {
            tidy.push_str(&rest[..i + 2]);
            rest = &rest[i + 2..];
        }
    }
    tidy.push_str(rest);
    tidy
}

/// Every bounded-check config in `s`. Each looks like
/// `{ submits := [3], cancels := 0 } | cex none | explored 110022 | complete true`,
/// with `cex (some [Graph.V1.Step.a, Graph.V1.Step.b 1])` for a counterexample.
/// Several are joined by "; ", each maybe after a spec name and " | ".
/// Text around them is ignored.
pub fn configs(s: &str) -> Vec<Config> {
    let mut out = vec![];
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        rest = &rest[i..];
        match config(rest) {
            Some((c, used)) => {
                out.push(c);
                rest = &rest[used..];
            }
            None => rest = &rest[1..],
        }
    }
    out
}

/// One config at the start of `s` (which starts with `{`), and the bytes it used.
fn config(s: &str) -> Option<(Config, usize)> {
    let close = s.find('}')?;
    let inputs = fields(&s[1..close]);
    let mut r = s[close + 1..].strip_prefix(" | cex ")?;
    let counterexample = if let Some(x) = r.strip_prefix("none") {
        r = x;
        None
    } else {
        let x = r.strip_prefix("(some [")?;
        let end = x.find("]) | explored ")?;
        r = &x[end + 2..];
        Some(split_top(&x[..end]).into_iter().map(String::from).collect())
    };
    let r2 = r.strip_prefix(" | explored ")?;
    let digits = r2.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(r2.len());
    let states = r2[..digits].parse().ok()?;
    let r3 = r2[digits..].strip_prefix(" | complete ")?;
    let (complete, r4) = if let Some(x) = r3.strip_prefix("true") {
        (true, x)
    } else {
        (false, r3.strip_prefix("false")?)
    };
    Some((Config { inputs, counterexample, states, complete }, s.len() - r4.len()))
}

/// `submits := [3], shutdowns := [true], cancels := 0` as name to value.
fn fields(s: &str) -> Inputs {
    Inputs(split_top(s).into_iter().filter_map(|f| f.split_once(":=")).map(|(k, v)| (k.trim().to_string(), value(v.trim()))).collect())
}

/// A Lean `repr` of a Nat, Bool, list or option of those, as JSON (`none`
/// is null, `some 2` is 2). Anything else stays a string.
fn value(s: &str) -> Value {
    if let Ok(n) = s.parse::<u64>() {
        return Value::from(n);
    }
    match s {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        "none" => return Value::Null,
        _ => {}
    }
    if let Some(x) = s.strip_prefix("some ") {
        let x = x.trim();
        let x = x.strip_prefix('(').and_then(|y| y.strip_suffix(')')).unwrap_or(x);
        return match value(x) {
            Value::String(_) => Value::String(s.to_string()),
            v => v,
        };
    }
    if let Some(inner) = s.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        return Value::Array(split_top(inner).into_iter().map(value).collect());
    }
    Value::String(s.to_string())
}

/// Split on ", " outside brackets and parentheses; trims each part and drops empty ones.
fn split_top(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (vec![], 0i32, 0);
    for (i, ch) in s.char_indices() {
        match ch {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out.retain(|x| !x.is_empty());
    out
}

/// `lean` without one leading `/-- ... -/` doc comment and the whitespace after it.
pub fn strip_doc_comment(lean: &str) -> &str {
    let s = lean.trim_start();
    if !s.starts_with("/--") {
        return lean;
    }
    // Lean block comments nest.
    let (b, mut depth, mut i) = (s.as_bytes(), 0i32, 0);
    while i + 1 < b.len() {
        if b[i] == b'/' && b[i + 1] == b'-' {
            depth += 1;
            i += 2;
        } else if b[i] == b'-' && b[i + 1] == b'/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return s[i..].trim_start();
            }
        } else {
            i += 1;
        }
    }
    lean
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(kind: &str, text: &str) -> Check {
        Check { kind: kind.into(), text: text.into() }
    }

    fn one(kind: &str, text: &str) -> Value {
        serde_json::to_value(result(&check(kind, text)).unwrap()).unwrap()
    }

    #[test]
    fn bounded_without_cex() {
        let b = "Bounded check only, not proved: s | { submits := [3], shutdowns := [true], cancels := 0 } | cex none | explored 110022 | complete true; s | { submits := [1, 1], shutdowns := [false, true], cancels := 1 } | cex none | explored 300000 | complete false";
        assert_eq!(
            one("info", b),
            json!({"check": "bounded", "model": null, "depth": 14, "limit": 300000, "configs": [
                {"inputs": {"submits": [3], "shutdowns": [true], "cancels": 0}, "counterexample": null, "states": 110022, "complete": true},
                {"inputs": {"submits": [1, 1], "shutdowns": [false, true], "cancels": 1}, "counterexample": null, "states": 300000, "complete": false},
            ]})
        );
    }

    #[test]
    fn bounded_with_cex() {
        // A re-prove line from a real run (shortened), and a proof-history
        // bound without the spec name.
        let line = "NOT kernel-confirmed info a bounded run breaks locked spec: startsInOrder | { tasks := 2, shutdowns := 1, shutdownWait := true, workers := 2 } | cex (some [Graph.V3.Step.create, Graph.V3.Step.take 1, Graph.V3.Step.put 2]) | explored 4021 | complete false";
        let c = configs(line);
        assert_eq!(c.len(), 1);
        assert_eq!(serde_json::to_value(&c[0].inputs).unwrap(), json!({"tasks": 2, "shutdowns": 1, "shutdownWait": true, "workers": 2}));
        assert_eq!(c[0].counterexample.as_deref().unwrap(), ["Graph.V3.Step.create", "Graph.V3.Step.take 1", "Graph.V3.Step.put 2"]);
        assert_eq!((c[0].states, c[0].complete), (4021, false));
        let two = configs("{ tasks := 1 } | cex none | explored 5 | complete true; { tasks := 2 } | cex (some [Graph.V5.Step.take [1, 2]]) | explored 9 | complete true");
        assert_eq!(two.len(), 2);
        assert_eq!(two[1].counterexample.as_deref().unwrap(), ["Graph.V5.Step.take [1, 2]"]);
        assert_eq!(
            one("failed", line),
            json!({"check": "counterexample", "kernelChecked": false, "theorem": null, "configs": [serde_json::to_value(&c[0]).unwrap()]})
        );
    }

    #[test]
    fn config_values() {
        let m = fields("tasks := 3, xs := [true, false], ys := [[1, 2], []], name := \"a\", w := some 2, u := none, z := some (x 1)");
        let names: Vec<&str> = m.0.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["tasks", "xs", "ys", "name", "w", "u", "z"]);
        assert_eq!(serde_json::to_value(m).unwrap(), json!({"tasks": 3, "xs": [true, false], "ys": [[1, 2], []], "name": "\"a\"", "w": 2, "u": null, "z": "some (x 1)"}));
        // Not a config: nothing comes out.
        assert!(configs("see checks").is_empty());
        assert!(configs("{ tasks := 1 } | cex none | explored x").is_empty());
    }

    #[test]
    fn sentences() {
        assert_eq!(one("ok", "10 examples behave as expected."), json!({"check": "examples", "passed": 10, "failed": 0}));
        assert_eq!(one("ok", INTENT_OK), json!({"check": "intent", "ok": true, "reason": ""}));
        assert_eq!(
            one("ok", "Proved; depends only on Lean's standard axioms."),
            json!({"check": "proof", "axioms": ["propext", "Classical.choice", "Quot.sound"]})
        );
        assert_eq!(
            one("ok", "'Graph.Proofs.runsOnce_V1' depends on axioms: [propext, Quot.sound]"),
            json!({"check": "proof", "theorem": "Graph.Proofs.runsOnce_V1", "axioms": ["propext", "Quot.sound"]})
        );
        assert_eq!(
            one("info", "Covers R2, R4, hazard:loss, hazard:deadlock."),
            json!({"check": "covers", "requirements": ["R2", "R4"], "hazards": ["loss", "deadlock"]})
        );
        assert_eq!(
            one("ok", "Every run is well-formed (Graph.Proofs.wf_V1)."),
            json!({"check": "well_formed", "proved": true, "theorem": "Graph.Proofs.wf_V1"})
        );
        assert_eq!(
            one("info", "Well-formed on small runs only; not proved for every run."),
            json!({"check": "well_formed", "proved": false, "theorem": null})
        );
        assert_eq!(one("ok", "type-checks"), json!({"check": "type_checks"}));
        assert_eq!(
            one("info", "Describes toolq/queue.py, toolq/worker.py at pr01. Not proven to match the code."),
            json!({"check": "describes", "files": ["toolq/queue.py", "toolq/worker.py"], "commit": "pr01"})
        );
        assert_eq!(
            one("failed", "Intent check: x: its doc and its Lean disagree: a, b."),
            json!({"check": "intent", "ok": false, "reason": "x: its doc and its Lean disagree: a, b."})
        );
        assert_eq!(
            one("info", "Back-translation (by a reader who never saw the ticket): A call: runs once."),
            json!({"check": "back_translation", "text": "A call: runs once."})
        );
        assert_eq!(one("info", "Superseded by Graph.Specs.x."), json!({"check": "superseded", "by": "Graph.Specs.x"}));
        assert_eq!(
            one("failed", "kernel-checked proof Graph.Proofs.x_V3_false"),
            json!({"check": "counterexample", "kernelChecked": true, "theorem": "Graph.Proofs.x_V3_false", "configs": []})
        );
        assert_eq!(one("info", "Something new."), json!({"check": "other", "kind": "info", "text": "Something new."}));
        assert!(result(&check("pending", "Waiting for a person's audit.")).is_none());
        assert!(result(&check("info", "Written modeling assumption. Not proven.")).is_none());
    }

    #[test]
    fn events() {
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.created [])"), "created []");
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.submitCalled 1 [])"), "submitCalled 1 []");
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.accepted 1)"), "accepted 1");
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.callEnded 1 1 (Toolq.Ret.ok))"), "callEnded 1 1 .ok");
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.resolved 2 (Toolq.Outcome.value 1))"), "resolved 2 (.value 1)");
        assert_eq!(
            event_text("Fvs.Ev.ext (Toolq.Ext.created [Toolq.Setting.workers 2, Toolq.Setting.batchSize 2])"),
            "created [.workers 2, .batchSize 2]"
        );
        assert_eq!(event_text("Fvs.Ev.impl (Toolq.Impl.taken 3 1)"), "taken 3 1");
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.shutdownCalled 1 false)"), "shutdownCalled 1 false");
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.groupResolved 1 [(1, 1), (2, 1)])"), "groupResolved 1 [(1, 1), (2, 1)]");
        assert_eq!(event_text("Fvs.Ev.ext (Toolq.Ext.submitCalled 1 [Toolq.Opt.priority (-1)])"), "submitCalled 1 [.priority (-1)]");
    }

    #[test]
    fn example_lines() {
        let out = r#"some Lean noise
example {"pr": 1, "spec": "s", "good": true, "note": "in order", "holds": true, "run": {"config": "{ tasks := 2, shutdowns := [true], cancel := false }", "steps": ["Graph.V1.Step.submit", "Graph.V1.Step.enqueue 1"]}}
example {"pr": 1, "spec": "s", "good": false, "note": "out of order", "holds": true, "run": {"events": ["Fvs.Ev.ext (Toolq.Ext.created [])", "Fvs.Ev.ext (Toolq.Ext.started 2)"], "complete": false}}
example {"pr": 1, "spec": "s", "good": true, "note": "stuck", "holds": null, "run": {"config": "{ tasks := 1 }", "steps": []}}
example not json
"#;
        let d = example_dumps(out);
        assert_eq!(d.len(), 3);
        assert_eq!(
            serde_json::to_value(d[0].served()).unwrap(),
            json!({"good": true, "note": "in order", "passed": true, "run": {"model": null, "config": {"tasks": 2, "shutdowns": [true], "cancel": false}, "steps": ["Graph.V1.Step.submit", "Graph.V1.Step.enqueue 1"]}})
        );
        // A bad example the spec accepts did not pass.
        assert_eq!(
            serde_json::to_value(d[1].served()).unwrap(),
            json!({"good": false, "note": "out of order", "passed": false, "run": {"events": ["created []", "started 2"], "complete": false}})
        );
        assert!(!d[2].served().passed);
        // The dump survives a round trip through the `examples` table.
        let back: ExampleDump = serde_json::from_str(&serde_json::to_string(&d[1]).unwrap()).unwrap();
        assert_eq!(back, d[1]);
    }

    #[test]
    fn well_formed_merges() {
        let r = results(&[
            check("ok", "type-checks"),
            check("ok", "WF holds on bounded runs: wf { submits := [3] } | cex none | explored 7 | complete true"),
            check("ok", "WF holds on bounded runs: wf { submits := [1] } | cex none | explored 300000 | complete false"),
            check("info", "Describes a.py at pr01. Not proven to match the code."),
            check("ok", "Every run is well-formed (Graph.Proofs.wf_V1)."),
        ]);
        assert_eq!(r.len(), 3);
        let CheckResult::WellFormed { proved, theorem, configs } = &r[1] else { panic!() };
        assert!(*proved);
        assert_eq!(theorem.as_deref(), Some("Graph.Proofs.wf_V1"));
        assert_eq!(configs.len(), 2);
    }

    #[test]
    fn doc_comment() {
        assert_eq!(strip_doc_comment("/-- Doc /- nested -/ end. -/\ndef x : Nat := 1"), "def x : Nat := 1");
        assert_eq!(strip_doc_comment("def x : Nat := 1"), "def x : Nat := 1");
        assert_eq!(strip_doc_comment("/-- never closed"), "/-- never closed");
        assert_eq!(strip_doc_comment("/- plain comment -/ def x"), "/- plain comment -/ def x");
    }
}
