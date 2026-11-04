//! The gate's decision, from the facts the checks found. Pure, so each rule
//! can be tested without a run.
//!
//! Layer 1 (forced to change?): every locked spec is re-proved on the new
//! model. A locked spec the new model breaks must be covered by a declared
//! change; otherwise it is either a bug in the code or an undeclared change.
//! A refactor or optimization may not change any caller-visible (external)
//! locked spec. The files of earlier PRs may not change at all. A locked spec
//! proved on the previous model but only checked on small runs on this one
//! has lost its proof, which needs sign-off.
//!
//! Layer 2 (spec diff type): each change is an add, a strengthen (Lean proved
//! new implies old on every well-formed trace), a weaken (anything else) or a
//! remove. Weaken and remove need a person's sign-off and must name the ticket
//! requirement that justifies them. A strengthening only counts on this model
//! if every run of it is proved well-formed.
//!
//! Layer 3 (intent alignment): what the requirement checklist found. Flags only.
//!
//! Layer 4 (behavior): a draft the model breaks is a bug in the code, and stops
//! the PR. A mutant no spec rejects needs sign-off: the specs miss that bug. (Good and bad examples, and a
//! well-formed bad example per draft, are enforced by the specs check.)
//!
//! Layer 5 (blast radius): what depends on a changed locked spec.
//!
//! Layer 6 (route): one review level from all of the above: `light` (add-only,
//! nothing flagged), `standard` (something flagged), or `sign-off` (a declared
//! weakening or removal, a change many facts depend on, a lost proof, or a
//! surviving mutant).

use serde::Serialize;

/// What re-proving one locked spec on the new model found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reproof {
    pub name: String,
    pub level: String,
    /// `proved`, `bounded_ok` or `counterexample`.
    pub result: String,
    /// Proved on the model of the last admitted PR.
    pub was_proved: bool,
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
    /// Locked specs proved on the previous model, only checked on small runs on this one.
    pub lost_proofs: Vec<String>,
}

pub const LAYER_NAMES: [&str; 6] = ["forced to change", "spec diff type", "intent alignment", "behavior on examples", "blast radius", "route"];

/// A blast radius this big needs sign-off even for a strengthening.
pub const SIGN_OFF_RADIUS: usize = 3;

/// `edited`: files of earlier PRs that this PR changes.
pub fn decide(kind: &str, reproofs: &[Reproof], changes: &[Change], edited: &[String], wf_proved: bool, enabled: [bool; 6]) -> Decision {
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
    let lost_proofs: Vec<String> = reproofs.iter().filter(|r| r.result == "bounded_ok" && r.was_proved).map(|r| r.name.clone()).collect();
    let declared: Vec<&str> = reproofs.iter().filter(|r| r.result == "counterexample" && touched(&r.name)).map(|r| r.name.as_str()).collect();
    let mut tally = format!("{proved} of {} locked specs re-proved on the new model.", reproofs.len());
    if !bounded.is_empty() {
        tally.push_str(&format!(" Only checked on small runs: {}.", bounded.join(", ")));
    }
    if !lost_proofs.is_empty() {
        tally.push_str(&format!(" Proved on the previous model, but not on this one (needs sign-off): {}.", lost_proofs.join(", ")));
    }
    if !declared.is_empty() {
        tally.push_str(&format!(" False on the new model, and this PR declares a change to it: {}.", declared.join(", ")));
    }
    let layer1 = if !edited.is_empty() {
        v("reject", format!("The PR changes files of earlier PRs, which are locked: {}.", edited.join(", ")))
    } else if !broken.is_empty() {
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
                "strengthen" if wf_proved => v("pass", format!("{what}: Lean proved the new spec implies the old one on every well-formed trace.")),
                "strengthen" => v("flag", format!(
                    "{what}: Lean proved the new spec implies the old one on every well-formed trace, but this model's runs are only checked to be well-formed on small runs."
                )),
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
    Decision { layer1, layer2, blocked, lost_proofs }
}

/// What layers 3 to 5 look at, beyond layers 1 and 2.
#[derive(Clone, Debug, Default)]
pub struct Later {
    /// Layer 3 findings, one sentence each; `None` if the checklist didn't run.
    pub intent: Option<Vec<String>>,
    /// Drafts the model breaks (kernel-checked): bugs in the code.
    pub bugs: Vec<String>,
    /// Mutants no spec rejected: (name, what the bug is).
    pub survivors: Vec<(String, String)>,
    pub mutants: usize,
    /// For each changed locked spec, the facts that depend on it.
    pub dependents: Vec<(String, Vec<String>)>,
}

#[derive(Debug, PartialEq)]
pub struct Routing {
    pub layer3: Verdict,
    pub layer4: Verdict,
    pub layer5: Verdict,
    /// Its verdict is the review level: `light`, `standard` or `sign-off`.
    pub layer6: Verdict,
    /// Layer 4 found a bug in the code: the PR is not admitted.
    pub bug: Option<String>,
}

pub fn route(d: &Decision, later: &Later, enabled: [bool; 6]) -> Routing {
    let layer3 = match &later.intent {
        None => v("pass", "No new specs to check against the ticket.".into()),
        Some(f) if f.is_empty() => v("pass", "Every requirement is covered, and every new spec says what its doc says.".into()),
        Some(f) => v("flag", f.join(" ")),
    };
    let layer4 = if !later.bugs.is_empty() {
        v("reject", format!(
            "The model breaks {} on a kernel-checked run: a bug in the code, reported on the PR with the run.",
            later.bugs.join(", ")
        ))
    } else if !later.survivors.is_empty() {
        let list: Vec<String> = later.survivors.iter().map(|(n, note)| format!("{n} ({note})")).collect();
        v("flag", format!("{} of {} mutants pass every spec: {}.", later.survivors.len(), later.mutants, list.join("; ")))
    } else if later.mutants > 0 {
        v("pass", format!("Every spec has a well-formed bad example, and some spec rejects each of the {} mutants.", later.mutants))
    } else {
        v("pass", "Every spec has a well-formed bad example. No mutants for this PR.".into())
    };
    let widest = later.dependents.iter().map(|(_, ds)| ds.len()).max().unwrap_or(0);
    let layer5 = if later.dependents.is_empty() {
        v("pass", "No locked spec changes.".into())
    } else {
        let list: Vec<String> = later.dependents.iter().map(|(n, ds)| {
            if ds.is_empty() { format!("nothing depends on {n}") } else { format!("{} depend{} on {n} ({})", ds.len(), if ds.len() == 1 { "s" } else { "" }, ds.join(", ")) }
        }).collect();
        v(if widest > 0 { "flag" } else { "pass" }, format!("{}.", list.join("; ")))
    };
    let on = |i: usize| enabled[i];
    let flagged = |x: &Verdict, i: usize| on(i) && x.verdict == "flag";
    let sign_off = (on(1) && d.layer2.iter().any(|x| x.verdict == "flag" && !x.reason.contains("only checked to be well-formed")))
        || (on(4) && widest >= SIGN_OFF_RADIUS)
        || (on(0) && !d.lost_proofs.is_empty())
        || (on(3) && !later.survivors.is_empty());
    let standard = flagged(&d.layer1, 0)
        || d.layer2.iter().any(|x| flagged(x, 1))
        || flagged(&layer3, 2)
        || flagged(&layer4, 3)
        || flagged(&layer5, 4);
    let layer6 = if !on(5) {
        v("standard", "Routing is off: every PR gets the standard review.".into())
    } else if sign_off {
        v("sign-off", "A declared weakening or removal, a change many facts depend on, a locked spec that lost its proof, or a mutant no spec rejects: a person signs off on each.".into())
    } else if standard {
        let why: Vec<&str> = [(&d.layer1, 0, "layer 1"), (&layer3, 2, "layer 3"), (&layer4, 3, "layer 4"), (&layer5, 4, "layer 5")]
            .iter()
            .filter(|(x, i, _)| flagged(x, *i))
            .map(|(_, _, n)| *n)
            .chain(d.layer2.iter().any(|x| flagged(x, 1)).then_some("layer 2"))
            .collect();
        v("standard", format!("Flagged by {}: review each new spec with its examples, back-translation and flags.", why.join(", ")))
    } else {
        v("light", "Add-only, aligned with the ticket, every mutant rejected: a quick read of each new statement.".into())
    };
    let bug = (on(3) && layer4.verdict == "reject").then(|| layer4.reason.clone());
    Routing { layer3, layer4, layer5, layer6, bug }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(name: &str, level: &str, result: &str) -> Reproof {
        Reproof { name: name.into(), level: level.into(), result: result.into(), was_proved: false }
    }
    fn c(old: Option<&str>, new: Option<&str>, change: &str, req: Option<&str>) -> Change {
        Change { old: old.map(Into::into), new: new.map(Into::into), change: change.into(), requirement: req.map(Into::into) }
    }
    const ON: [bool; 6] = [true; 6];

    #[test]
    fn a_refactor_that_keeps_everything_passes() {
        let d = decide("refactor", &[r("a", "external", "proved"), r("b", "external", "proved")], &[], &[], true, ON);
        assert_eq!(d.layer1.verdict, "pass");
        assert!(d.blocked.is_none());
    }

    #[test]
    fn a_broken_locked_spec_without_a_declared_change_is_rejected() {
        let d = decide("feature", &[r("order", "external", "counterexample")], &[], &[], true, ON);
        assert_eq!(d.blocked.unwrap().0, 1);
    }

    #[test]
    fn a_declared_weakening_with_a_requirement_is_flagged_not_rejected() {
        let d = decide(
            "feature",
            &[r("order", "external", "counterexample")],
            &[c(Some("order"), Some("order2"), "weaken", Some("R1"))],
            &[],
            true,
            ON,
        );
        assert_eq!(d.layer1.verdict, "pass");
        assert_eq!(d.layer2[0].verdict, "flag");
        assert!(d.blocked.is_none());
    }

    #[test]
    fn a_weakening_without_a_requirement_is_rejected_by_layer_2() {
        let d = decide("feature", &[r("order", "external", "counterexample")], &[c(Some("order"), Some("o2"), "weaken", None)], &[], true, ON);
        assert_eq!(d.blocked.unwrap().0, 2);
    }

    #[test]
    fn a_refactor_may_not_change_an_external_spec_that_still_holds() {
        let d = decide("refactor", &[r("a", "external", "proved")], &[c(Some("a"), Some("a2"), "strengthen", None)], &[], true, ON);
        assert_eq!(d.blocked.unwrap().0, 1);
        // An internal one it may.
        let d = decide("refactor", &[r("a", "internal", "proved")], &[c(Some("a"), Some("a2"), "strengthen", None)], &[], true, ON);
        assert!(d.blocked.is_none());
    }

    #[test]
    fn a_layer_that_is_off_records_but_does_not_block() {
        let d = decide("feature", &[r("order", "external", "counterexample")], &[], &[], true, [false, true, true, true, true, true]);
        assert_eq!(d.layer1.verdict, "reject");
        assert!(d.blocked.is_none());
    }

    #[test]
    fn bounded_only_reproofs_are_flagged() {
        let d = decide("feature", &[r("a", "external", "bounded_ok")], &[c(None, Some("n"), "add", Some("R1"))], &[], true, ON);
        assert_eq!(d.layer1.verdict, "flag");
        assert_eq!(d.layer2[0].verdict, "pass");
    }

    #[test]
    fn a_declared_break_is_counted_not_called_reproved() {
        let rs = [r("a", "external", "proved"), r("order", "external", "counterexample")];
        let d = decide("feature", &rs, &[c(Some("order"), Some("order1"), "weaken", Some("R3"))], &[], true, ON);
        assert_eq!(d.layer1.verdict, "pass");
        assert!(d.layer1.reason.starts_with("1 of 2 locked specs re-proved"), "{}", d.layer1.reason);
        assert!(d.layer1.reason.contains("order"));
    }

    #[test]
    fn a_refactor_cannot_declare_away_a_broken_external_spec() {
        let d = decide("refactor", &[r("order", "external", "counterexample")], &[c(Some("order"), Some("o2"), "weaken", Some("R1"))], &[], true, ON);
        assert_eq!(d.layer1.verdict, "reject");
        assert!(d.blocked.is_some());
    }

    fn add_only() -> Decision {
        decide("feature", &[r("a", "external", "proved")], &[c(None, Some("n"), "add", Some("R1"))], &[], true, ON)
    }

    #[test]
    fn add_only_and_aligned_routes_to_a_light_review() {
        let r = route(&add_only(), &Later { intent: Some(vec![]), mutants: 2, ..Default::default() }, ON);
        assert_eq!(r.layer6.verdict, "light");
        assert!(r.bug.is_none());
    }

    #[test]
    fn a_misaligned_spec_routes_to_standard_and_a_surviving_mutant_to_sign_off() {
        let r = route(&add_only(), &Later { intent: Some(vec!["R2: no spec covers it.".into()]), mutants: 2, ..Default::default() }, ON);
        assert_eq!((r.layer3.verdict.as_str(), r.layer6.verdict.as_str()), ("flag", "standard"));
        let r = route(&add_only(), &Later { intent: Some(vec![]), mutants: 2, survivors: vec![("m".into(), "skips notify".into())], ..Default::default() }, ON);
        assert_eq!((r.layer4.verdict.as_str(), r.layer6.verdict.as_str()), ("flag", "sign-off"));
        // With layer 4 off, the same survivor is logged but doesn't raise the level.
        let mut off = ON;
        off[3] = false;
        assert_eq!(route(&add_only(), &Later { intent: Some(vec![]), mutants: 2, survivors: vec![("m".into(), "x".into())], ..Default::default() }, off).layer6.verdict, "light");
    }

    #[test]
    fn a_bug_in_the_code_stops_the_pr() {
        let r = route(&add_only(), &Later { bugs: vec!["n".into()], ..Default::default() }, ON);
        assert_eq!(r.layer4.verdict, "reject");
        assert!(r.bug.is_some());
    }

    #[test]
    fn a_declared_weakening_or_a_wide_change_needs_sign_off() {
        let d = decide("feature", &[r("order", "external", "counterexample")], &[c(Some("order"), Some("o1"), "weaken", Some("R3"))], &[], true, ON);
        assert_eq!(route(&d, &Later::default(), ON).layer6.verdict, "sign-off");
        let d = decide("feature", &[r("a", "external", "proved")], &[c(Some("a"), Some("a2"), "strengthen", None)], &[], true, ON);
        let wide = Later { dependents: vec![("a".into(), vec!["x".into(), "y".into(), "z".into()])], ..Default::default() };
        assert_eq!(route(&d, &wide, ON).layer6.verdict, "sign-off");
        let narrow = Later { dependents: vec![("a".into(), vec!["x".into()])], ..Default::default() };
        assert_eq!(route(&d, &narrow, ON).layer6.verdict, "standard");
    }

    #[test]
    fn a_strengthening_without_a_wf_proof_is_flagged_but_not_sign_off() {
        let d = decide("feature", &[r("a", "external", "proved")], &[c(Some("a"), Some("a2"), "strengthen", None)], &[], false, ON);
        assert_eq!(d.layer2[0].verdict, "flag");
        assert_eq!(route(&d, &Later::default(), ON).layer6.verdict, "standard");
    }

    #[test]
    fn editing_a_file_of_an_earlier_pr_is_rejected() {
        let d = decide("feature", &[r("a", "external", "proved")], &[], &["Graph/Specs/PR03.lean".into()], true, ON);
        assert_eq!(d.blocked.unwrap().0, 1);
    }

    #[test]
    fn a_locked_spec_that_lost_its_proof_needs_sign_off() {
        let lost = Reproof { was_proved: true, ..r("a", "external", "bounded_ok") };
        let d = decide("feature", &[lost.clone()], &[c(None, Some("n"), "add", Some("R1"))], &[], true, ON);
        assert_eq!((d.layer1.verdict.as_str(), d.lost_proofs.clone()), ("flag", vec!["a".to_string()]));
        assert_eq!(route(&d, &Later { intent: Some(vec![]), mutants: 1, ..Default::default() }, ON).layer6.verdict, "sign-off");
        // Never proved before: small-run checks are all it ever had, so only a flag.
        let d = decide("feature", &[r("a", "external", "bounded_ok")], &[c(None, Some("n"), "add", Some("R1"))], &[], true, ON);
        assert_eq!(route(&d, &Later { intent: Some(vec![]), mutants: 1, ..Default::default() }, ON).layer6.verdict, "standard");
    }
}
