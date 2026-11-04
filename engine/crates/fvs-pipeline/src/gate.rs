//! Gate layers 1 and 2: the decision, from the facts the checks found. Pure,
//! so each rule can be tested without a run.
//!
//! Layer 1 (forced to change?): every locked spec is re-proved on the new
//! model. A locked spec the new model breaks must be covered by a declared
//! change; otherwise it is either a bug in the code or an undeclared change.
//! A refactor or optimization may not change any caller-visible (external)
//! locked spec.
//!
//! Layer 2 (spec diff type): each change is an add, a strengthen (Lean proved
//! new implies old on every well-formed trace), a weaken (anything else) or a
//! remove. Weaken and remove need a person's sign-off and must name the ticket
//! requirement that justifies them.

use serde::Serialize;

/// What re-proving one locked spec on the new model found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reproof {
    pub name: String,
    pub level: String,
    /// `proved`, `bounded_ok` or `counterexample`.
    pub result: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    /// The locked spec changed; `None` for an add.
    pub old: Option<String>,
    /// The new draft; `None` for a removal.
    pub new: Option<String>,
    /// `add`, `strengthen`, `weaken` or `remove`.
    pub change: String,
    pub requirement: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verdict {
    /// `pass`, `flag` or `reject`.
    pub verdict: String,
    pub reason: String,
}

fn v(verdict: &str, reason: String) -> Verdict {
    Verdict { verdict: verdict.into(), reason }
}

#[derive(Debug, PartialEq)]
pub struct Decision {
    pub layer1: Verdict,
    /// One per change, same order.
    pub layer2: Vec<Verdict>,
    /// The first enabled layer that rejects: (layer, reason).
    pub blocked: Option<(u32, String)>,
}

pub const LAYER_NAMES: [&str; 2] = ["forced to change", "spec diff type"];

pub fn decide(kind: &str, reproofs: &[Reproof], changes: &[Change], enabled: [bool; 2]) -> Decision {
    let touched = |name: &str| changes.iter().any(|c| c.old.as_deref() == Some(name));
    let broken: Vec<&str> = reproofs.iter().filter(|r| r.result == "counterexample" && !touched(&r.name)).map(|r| r.name.as_str()).collect();
    let keeps_promises = kind == "refactor" || kind == "optimization";
    let external_changed: Vec<&str> = changes
        .iter()
        .filter_map(|c| c.old.as_deref())
        .filter(|o| reproofs.iter().any(|r| r.name == *o && r.level == "external"))
        .collect();
    let bounded: Vec<&str> = reproofs.iter().filter(|r| r.result == "bounded_ok").map(|r| r.name.as_str()).collect();
    let proved = reproofs.iter().filter(|r| r.result == "proved").count();
    let declared: Vec<&str> = reproofs.iter().filter(|r| r.result == "counterexample" && touched(&r.name)).map(|r| r.name.as_str()).collect();
    let mut tally = format!("{proved} of {} locked specs re-proved on the new model.", reproofs.len());
    if !bounded.is_empty() {
        tally.push_str(&format!(" Only checked on small runs: {}.", bounded.join(", ")));
    }
    if !declared.is_empty() {
        tally.push_str(&format!(" False on the new model, and this PR declares a change to it: {}.", declared.join(", ")));
    }
    let layer1 = if !broken.is_empty() {
        v("reject", format!(
            "The new model breaks locked spec{} {} and the PR declares no change to {}: either the code has a bug, or the ticket changes a promise and the PR must say so.",
            if broken.len() == 1 { "" } else { "s" },
            broken.join(", "),
            if broken.len() == 1 { "it" } else { "them" },
        ))
    } else if keeps_promises && !external_changed.is_empty() {
        v("reject", format!("A {kind} must keep every caller-visible promise, but the PR changes {}.", external_changed.join(", ")))
    } else if reproofs.is_empty() {
        v("pass", "No locked specs yet.".into())
    } else if !bounded.is_empty() {
        v("flag", tally)
    } else {
        v("pass", tally)
    };
    let layer2: Vec<Verdict> = changes
        .iter()
        .map(|c| {
            let what = match (&c.old, &c.new) {
                (Some(o), Some(n)) => format!("{n} replaces {o}"),
                (Some(o), None) => format!("removes {o}"),
                (None, Some(n)) => format!("adds {n}"),
                (None, None) => "changes nothing".into(),
            };
            match c.change.as_str() {
                "add" => v("pass", format!("{what}: a new spec.")),
                "strengthen" => v("pass", format!("{what}: Lean proved the new spec implies the old one on every well-formed trace.")),
                weak => match &c.requirement {
                    Some(r) => v("flag", format!("{what}: a {weak}, justified by {r}. Needs a person's sign-off.")),
                    None => v("reject", format!("{what}: a {weak} must name the ticket requirement that justifies it.")),
                },
            }
        })
        .collect();
    let blocked = if enabled[0] && layer1.verdict == "reject" {
        Some((1, layer1.reason.clone()))
    } else if enabled[1] {
        layer2.iter().find(|x| x.verdict == "reject").map(|x| (2, x.reason.clone()))
    } else {
        None
    };
    Decision { layer1, layer2, blocked }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(name: &str, level: &str, result: &str) -> Reproof {
        Reproof { name: name.into(), level: level.into(), result: result.into() }
    }
    fn c(old: Option<&str>, new: Option<&str>, change: &str, req: Option<&str>) -> Change {
        Change { old: old.map(Into::into), new: new.map(Into::into), change: change.into(), requirement: req.map(Into::into) }
    }
    const ON: [bool; 2] = [true, true];

    #[test]
    fn a_refactor_that_keeps_everything_passes() {
        let d = decide("refactor", &[r("a", "external", "proved"), r("b", "external", "proved")], &[], ON);
        assert_eq!(d.layer1.verdict, "pass");
        assert!(d.blocked.is_none());
    }

    #[test]
    fn a_broken_locked_spec_without_a_declared_change_is_rejected() {
        let d = decide("feature", &[r("order", "external", "counterexample")], &[], ON);
        assert_eq!(d.blocked.unwrap().0, 1);
    }

    #[test]
    fn a_declared_weakening_with_a_requirement_is_flagged_not_rejected() {
        let d = decide(
            "feature",
            &[r("order", "external", "counterexample")],
            &[c(Some("order"), Some("order2"), "weaken", Some("R1"))],
            ON,
        );
        assert_eq!(d.layer1.verdict, "pass");
        assert_eq!(d.layer2[0].verdict, "flag");
        assert!(d.blocked.is_none());
    }

    #[test]
    fn a_weakening_without_a_requirement_is_rejected_by_layer_2() {
        let d = decide("feature", &[r("order", "external", "counterexample")], &[c(Some("order"), Some("o2"), "weaken", None)], ON);
        assert_eq!(d.blocked.unwrap().0, 2);
    }

    #[test]
    fn a_refactor_may_not_change_an_external_spec_that_still_holds() {
        let d = decide("refactor", &[r("a", "external", "proved")], &[c(Some("a"), Some("a2"), "strengthen", None)], ON);
        assert_eq!(d.blocked.unwrap().0, 1);
        // An internal one it may.
        let d = decide("refactor", &[r("a", "internal", "proved")], &[c(Some("a"), Some("a2"), "strengthen", None)], ON);
        assert!(d.blocked.is_none());
    }

    #[test]
    fn a_layer_that_is_off_records_but_does_not_block() {
        let d = decide("feature", &[r("order", "external", "counterexample")], &[], [false, true]);
        assert_eq!(d.layer1.verdict, "reject");
        assert!(d.blocked.is_none());
    }

    #[test]
    fn bounded_only_reproofs_are_flagged() {
        let d = decide("feature", &[r("a", "external", "bounded_ok")], &[c(None, Some("n"), "add", Some("R1"))], ON);
        assert_eq!(d.layer1.verdict, "flag");
        assert_eq!(d.layer2[0].verdict, "pass");
    }

    #[test]
    fn a_declared_break_is_counted_not_called_reproved() {
        let rs = [r("a", "external", "proved"), r("order", "external", "counterexample")];
        let d = decide("feature", &rs, &[c(Some("order"), Some("order1"), "weaken", Some("R3"))], ON);
        assert_eq!(d.layer1.verdict, "pass");
        assert!(d.layer1.reason.starts_with("1 of 2 locked specs re-proved"), "{}", d.layer1.reason);
        assert!(d.layer1.reason.contains("order"));
    }

    #[test]
    fn a_refactor_cannot_declare_away_a_broken_external_spec() {
        let d = decide("refactor", &[r("order", "external", "counterexample")], &[c(Some("order"), Some("o2"), "weaken", Some("R1"))], ON);
        assert_eq!(d.layer1.verdict, "reject");
        assert!(d.blocked.is_some());
    }
}
