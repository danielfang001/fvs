//! Prompts for the agent stages of a PR. Each stage gets one fresh session;
//! feedback rounds resume it. What they say about the codebase comes from the
//! project settings (`fvs_core::Project`).

use fvs_core::Project;

pub struct Ctx<'a> {
    pub pr: u32,
    pub kind: &'a str,
    pub requirements: &'a [(String, String)],
    /// Locked specs from earlier PRs, by Lean name, with their doc sentence.
    pub locked: &'a [(String, String)],
    pub check: &'a str,
    /// Locked specs proved on the previous model.
    pub proved_before: &'a [String],
    pub project: &'a Project,
}

/// The hazards a specs agent checks new code for, beyond the ticket.
fn hazards(p: &Project) -> &'static str {
    if p.concurrent {
        "duplication (something done twice), loss (something never done), deadlock, starvation, ordering"
    } else {
        "duplication (something done twice), loss (something never done), ordering, and state left wrong after an error"
    }
}

fn header(c: &Ctx) -> String {
    let reqs: String = c.requirements.iter().map(|(id, t)| format!("- {id}. {t}\n")).collect();
    let locked = if c.locked.is_empty() {
        "None yet: this is the first PR in the graph.\n".to_string()
    } else {
        c.locked.iter().map(|(n, d)| format!("- `Graph.Specs.{n}`: {d}\n")).collect()
    };
    format!(
        "You are working on PR {pr} of {about}, in this folder. `ticket.md` is the PR's ticket; \
`code/` is the code at this PR; `diff.patch` is what changed. Read `ref/CONVENTIONS.md` first: it says \
exactly which Lean files to write and how. `ref/Mailbox.lean` is a worked example on a made-up system.\n\n\
Ticket requirements:\n{reqs}\nLocked specs (audited; reuse them by name, never edit or redefine them):\n{locked}",
        pr = c.pr,
        about = c.project.describe(),
    )
}

pub fn model(c: &Ctx) -> String {
    let v = format!("V{}", c.pr);
    format!(
        "{h}\n## Your task: the model\n\n\
Write `Graph/{v}.lean`, namespace `Graph.{v}`: a Lean model of the code in `code/` at this PR, following \
ref/CONVENTIONS.md (State, Step, `model`, `modelMeta`, `configs`, the observation function between \
`-- @obs begin` and `-- @obs end`). Model the code as it is, including any bug. {steps}\n\n\
{later}{vocab}Run `{check} model` and fix everything it reports as FAIL. When it reports no FAIL, stop and reply with a \
short summary: what the steps are, which assumptions the model relies on, and anything in the code you \
found suspicious.\n",
        h = header(c),
        check = c.check,
        steps = if c.project.concurrent {
            "Every thread (each worker, each caller) that can interleave must be part of the state, and code that \
another thread can interleave with must be separate steps."
        } else {
            "Each call a caller can make is a step, and so is anything the code does on its own (a timer firing, a \
retry). Model the paths through each call that callers can tell apart, including error paths."
        },
        vocab = if c.project.vocabulary == fvs_core::Vocabulary::Grows {
            format!(
                "**The vocabulary.** If this code does something a caller can see (or a safety property needs) that no \
event in `interface/{ns}/Events.lean` can show, add constructors there, each with a doc comment saying which code \
emits it, and match arms for them in the helpers of `interface/{ns}/WF.lean` if needed. Only add: never change or \
remove an existing line, and never change `def WF`; `ref/{ns}/` is the version before this PR. Every event you \
add must be emitted by some run of your model, and earlier files must still build. Add an event only when a \
ticket requirement or a hazard needs it.\n\n",
                ns = c.project.namespace
            )
        } else {
            String::new()
        },
        later = if c.pr > 1 {
            format!(
                "`Graph/V{p}.lean` is the model of the previous PR's code. Write `Graph/{v}.lean` as a new, complete \
model of the code at this PR: start from the previous one, and change what the diff changes. Keep the step \
names of code that didn't change, and don't import the previous model. Never edit earlier files under \
`Graph/`.\n\n",
                p = c.pr - 1
            )
        } else {
            String::new()
        },
    )
}

/// Gate layer 1: re-prove the locked specs on the new model.
pub fn reprove(c: &Ctx) -> String {
    let (v, k) = (format!("V{}", c.pr), format!("PR{:02}", c.pr));
    let list: String = c
        .locked
        .iter()
        .map(|(n, _)| format!("- `{n}_{v}`{}\n", if c.proved_before.contains(n) { format!(" (proved on V{})", c.pr - 1) } else { String::new() }))
        .collect();
    format!(
        "{h}\n## Your task: re-prove the locked specs on the new model\n\n\
The model of this PR's code is `Graph/{v}.lean`; don't change it. Each locked spec was proved on an earlier \
model; those proofs are in the earlier files under `Graph/Proofs/`. Write `Graph/Proofs/{k}.lean` (namespace \
`Graph.Proofs`) with a theorem for each locked spec, stated with the exact term in that spec's draft `spec` \
field (in the earlier `Graph/Specs/` file):\n{list}\n\
Start from the earlier proofs and adapt them to the new model. Put your helper lemmas in namespace \
`Graph.Proofs.{k}` so their names don't clash with earlier files. Never change a spec. If a locked spec is \
false on the new model, prove that instead: `theorem <name>_{v}_false : ¬ Graph.{v}.model.Satisfies <its spec> \
:= Fvs.Witness.refutes _ _ (<config>) [<steps>] (by decide)`. That is important news (a bug in the code, or a \
change of promise the PR has to declare), so don't hide it. If you can neither prove nor refute one, leave it \
out; the engine runs a bounded check. A spec marked \"proved on V{p}\" had a proof on the previous model, so \
adapt that proof. Leave one of those out only with a \
line `-- left out: <name>: <why>` in your file, saying what in the new model stops the old proof; the check \
fails without it, and a person reads the reason before the PR goes in.\n\n\
Two facts about the model itself go in the same file, if you can prove them (they are recorded, and not \
proving them is not a failure):\n\
- `theorem wf_{v} : Graph.{v}.model.Satisfies (Fvs.Spec.ofPred {ns}.WF)` (`import {ns}.WF`): every run is \
well-formed. Without it, a proof that a new spec is stronger than a locked one says nothing about this model.\n\
- `theorem preserves_{v} : Fvs.Model.RefinesOn Graph.{v}.model Graph.V{p}.model Graph.Proofs.{k}.oldSetting` \
(`import Graph.V{p}`): where `def Graph.Proofs.{k}.oldSetting : Graph.{v}.Config → Bool` holds (the setting \
the previous code had, for example the settings it already supported; `fun _ => true` for a refactor), the new model behaves like \
the previous one. Prove it with `Fvs.Model.refinesOn_of_sim`, as in ref/Mailbox.lean; then \
`Fvs.Model.satisfies_of_refinesOn` turns an earlier proof into a re-proof when `oldSetting` is always true.\n\n\
Run `{check} reprove` until it reports no FAIL. Reply with which you \
proved, which you refuted and why, and which you left out.\n",
        h = header(c),
        check = c.check,
        p = c.pr - 1,
        ns = c.project.namespace,
    )
}

/// Gate layer 4: plausible bugs in this PR's model. The agent sees the code and
/// the model, and writes bugs a developer could make in this diff.
pub fn mutants(c: &Ctx) -> String {
    let (v, k) = (format!("V{}", c.pr), format!("PR{:02}", c.pr));
    format!(
        "{h}\n## Your task: model mutants\n\n\
The model of this PR's code is `Graph/{v}.lean`; don't change it. Write `Graph/Mutants/{k}.lean` (namespace \
`Graph.{k}`, `import Graph.{v}`) with `def mutants : List (Fvs.Mutant Graph.{v}.model)`: 2 or 3 copies of the \
model, each with one bug a developer could plausibly write in this PR's diff (`diff.patch`). Good mutants \
change what the new or changed code does: {examples}. Each one changes `step` (reuse `Graph.{v}.step` for the steps you \
don't change), keeps the events well-formed, and has a one-sentence `note` saying what the bug is. See the \
mutant in ref/Mailbox.lean; set `deq := inferInstanceAs (DecidableEq Graph.{v}.Step)`.\n\n\
The specs are checked against your mutants later: a mutant no spec rejects is a bug the specs would let \
through. So write bugs that matter to callers, not ones that change nothing anyone can see. Run `{check} \
mutants` until it reports no FAIL, then reply with one line per mutant.\n",
        h = header(c),
        check = c.check,
        examples = if c.project.concurrent {
            "a lock stretch split in two, a missing notify, a check skipped, an off-by-one, a task handed to two workers"
        } else {
            "a check skipped, a wrong comparison, an off-by-one, a case handled in the wrong order, state not reset after an error"
        },
    )
}

/// Gate layer 3, step 1. The agent sees only stripped Lean, never the ticket.
pub fn translate(names: &[String], project: &Project) -> String {
    let list: String = names.iter().map(|n| format!("- `{n}`\n")).collect();
    format!(
        "`specs/` holds Lean files that define specs about the events of {about}, with every comment \
and doc string removed. `ref/Events.lean` describes each event, `ref/WF.lean` the rules every event list \
follows, and `ref/Spec.lean` what a spec is (`holds evs complete`; `Spec.ofExt` means it looks only at \
caller-visible events).\n\n\
For each spec below (a `def` in namespace `Graph.Specs`, and an entry in a `drafts` list), read its \
definition and every helper it uses, and say in plain English exactly what it requires:\n{list}\n\
Say when it applies, what must or must not happen, and any case where it holds trivially (for example, \
it only checks runs in one setting, or only complete runs). Describe what the Lean says, not what the name \
suggests. Write `translations.json`: a JSON object from each spec name to your description (2 to 4 \
sentences). Then reply \"done\".\n",
        about = project.describe(),
    )
}

/// Gate layer 3, step 2: the requirement checklist.
pub fn judge(pr: u32, project: &Project) -> String {
    format!(
        "You are checking whether the specs written for PR {pr} of {about} say what its ticket asks.\n\n\
- `ticket.md`: the ticket, with numbered requirements.\n\
- `drafts.json`: the new specs. Each has its author's one-sentence `doc`, the requirements or hazards its \
author says it covers (`covers`), the locked spec it replaces if any, and a `back_translation`: what another \
reader, who never saw the ticket, says its Lean definition requires.\n\
- `locked.json`: specs approved in earlier PRs, which still hold unless replaced or removed, and how each \
fared on this PR's model.\n\
- `removals.json`: locked specs this PR drops, and why.\n\n\
Treat the back-translation as the truth about what a spec says. Write `alignment.json`:\n\
```json\n{{\"specs\": [{{\"name\": \"...\", \"doc_matches\": true, \"doc_note\": \"\", \"requirements\": [\"R1\"], \
\"scope_creep\": false, \"note\": \"\"}}],\n \"requirements\": [{{\"id\": \"R1\", \"met\": \"yes\", \"covered_by\": [\"...\"], \
\"note\": \"\"}}]}}\n```\n\
- One `specs` entry per new spec. `doc_matches` is false when the doc and the back-translation disagree on \
something a caller would care about (say what in `doc_note`). `scope_creep` is true when the spec promises \
something no requirement asks for and that isn't a safety property of the new code (it rules out one of \
these hazards: {hazards}).\n\
- One `requirements` entry per ticket requirement. `met` is `yes`, `partly` or `no`, or `n/a` for a \
requirement that describes no behavior (an API shape, a default value). A requirement can be met by a \
locked spec that still holds. `covered_by` names the specs.\n\n\
Be strict: \"partly\" when a spec covers a requirement only in some settings the ticket includes. Then reply \
with one line per problem you found, or \"0 problems\".\n",
        about = project.describe(),
        hazards = hazards(project),
    )
}

/// To the re-proving agent (resuming): the model changed after it refuted some locked specs.
pub fn reprove_model_changed(c: &Ctx, refuted: &[String]) -> String {
    format!(
        "The model `Graph/V{p}.lean` was fixed after you refuted {refuted:?}. Those specs may hold now: try to prove \
them, and remove a `_false` theorem that no longer goes through. Fix any proof the change broke. Run `{check} \
reprove` until it reports no FAIL, and reply as before.\n",
        p = c.pr,
        check = c.check,
    )
}

pub fn specs(c: &Ctx, layer1: Option<&str>) -> String {
    let (v, k) = (format!("V{}", c.pr), format!("PR{:02}", c.pr));
    format!(
        "{h}\n## Your task: specs and examples\n\n\
The model is in `Graph/{v}.lean` (don't change it). {intro}\n\n\
1. Write `Graph/Specs/{k}.lean`: {count} candidate specs (namespace `Graph.Specs`), and `Graph.{k}.drafts` \
tagging each with the requirement or hazard it covers. Cover every ticket requirement that describes \
behavior. Then check the new steps and states only for these hazards: {hazards}. Specs must be about events, never the model's \
state, so they stay true on later versions of the code.\n\
2. Write `Graph/Examples/{k}.lean` (`Graph.{k}.examples`): for each draft, at least one good example that \
is a run of the model, and at least one bad example (a scenario the ticket rules out) the spec must reject.\n\n\
{later}{mutants}Run `{check} specs` and fix everything it reports as FAIL, except one kind: if the model breaks a draft on a \
bounded run, decide whether the code has a bug (keep the spec and say so) or the spec is too strong (fix the \
spec, never by weakening it below what the ticket asks). Then reply with each draft's name, what it promises, \
and anything you think is a bug in the code.\n",
        h = header(c),
        intro = if c.pr == 1 { "This is the first PR." } else { "You decide what kind of PR this is (below)." },
        mutants = if c.pr > 1 {
            format!(
                "**Mutants.** `Graph/Mutants/{k}.lean` holds plausible bugs in this PR's model, written by someone else; \
don't edit it. The check runs each against your drafts and the locked specs, and reports a mutant no spec \
rejects as FAIL. Add or sharpen a spec that rules that bug out. If a mutant behaves like the correct code (so \
nothing should reject it), say so in your reply.\n\n"
            )
        } else {
            String::new()
        },
        count = if c.pr == 1 { "3 to 5" } else { "up to 5" },
        hazards = hazards(c.project),
        check = c.check,
        later = match layer1 {
            None => String::new(),
            Some(l1) => format!(
                "**The locked specs on the new model.** The engine re-proved them first:\n{l1}\n\
**Changing a locked spec.** You can't edit or redefine one. Every promise in it stays in force unless this PR \
declares a change, and only the ticket can justify one:\n\
- to replace it, add a draft with a new name and `replaces := some \"<locked name>\"`, covering the ticket \
requirement that justifies the change;\n\
- to drop it, list it in `def removals : List Fvs.Removal` (namespace `Graph.{k}`) with that requirement.\n\
A locked spec the new model breaks, with no declared change, stops the PR: either the code has a bug, or the \
PR changes a promise without saying so. Say which you think it is.\n\n\
**What kind of PR this is.** In namespace `Graph.{k}`, set `def kind : Fvs.PrKind` to `.refactor` (same \
behavior, new structure), `.optimization` (same behavior, faster) or `.feature` (new behavior), from the \
ticket and the diff. A refactor or optimization must keep every caller-visible promise. Write new drafts \
only for behavior this PR adds; a refactor may need none (`drafts := []`, `examples := []`). Always define \
`removals` (`[]` if none).\n\n",
                k = format!("PR{:02}", c.pr)
            ),
        },
    )
}

pub fn proofs(c: &Ctx, drafts: &[String], replacing: &[(String, String)]) -> String {
    let ns = &c.project.namespace;
    let (v, k) = (format!("V{}", c.pr), format!("PR{:02}", c.pr));
    let list: String = drafts.iter().map(|d| format!("- `{d}_{v}`\n")).collect();
    let mut later = String::new();
    if c.pr > 1 {
        later.push_str(&format!(
            "The file already has the re-proofs of the locked specs: keep them, and add to it. Put helper lemmas in \
namespace `Graph.Proofs.{k}`.\n\n"
        ));
    }
    if !replacing.is_empty() {
        let pairs: String = replacing.iter().map(|(n, o)| format!("- `{n}` replaces `{o}`\n")).collect();
        later.push_str(&format!(
            "Some drafts replace a locked spec:\n{pairs}\nFor each, the gate needs to know whether the new spec is \
stronger. If it implies the old one on every well-formed trace, prove `theorem <new>_strengthens : \
Fvs.Implies {ns}.WF <new spec> <old spec>` (`import {ns}.WF`). If it doesn't, prove `theorem <new>_weakens : ¬ \
Fvs.Implies {ns}.WF <new spec> <old spec> := Fvs.Implies.refutes _ _ _ <events> <complete> (by decide)`, \
with a well-formed event list where the new spec holds and the old one doesn't.\n\n"
        ));
    }
    format!(
        "{h}\n## Your task: proofs\n\n\
The model is `Graph/{v}.lean`, the drafts are in `Graph/Specs/{k}.lean`; don't change either. Write \
`Graph/Proofs/{k}.lean` (namespace `Graph.Proofs`) with a theorem `<name>_{v} : Graph.{v}.model.Satisfies \
Graph.Specs.<name>` for as many of these as you can:\n{list}\n\
State each theorem with the exact term in the draft's `spec` field (for example `Graph.Specs.<name>.ofExt` \
if that is what the draft says); the check compares them. Use `Fvs.Model.satisfies_of_inv` as in \
ref/Mailbox.lean. Never change or weaken a spec to make its proof go through.\n\n{later}\
If a spec is false on the model, prove that instead: add `theorem <name>_{v}_false : ¬ Graph.{v}.model.Satisfies \
<the draft's spec> := Fvs.Witness.refutes _ _ (<config>) [<steps>] (by decide)` and keep it in the file. The \
engine shows the run to whoever wrote the model, to check whether the model is wrong. If you can neither \
prove nor refute a spec, leave its theorem out. Run `{check} proofs` until it reports no FAIL. Reply with \
which theorems you proved, which specs you refuted, and why you left out the rest.\n",
        h = header(c),
        check = c.check,
    )
}

/// To the model agent (resuming its session): the proofs agent proved these drafts false.
pub fn model_refuted(c: &Ctx, theorems: &[String]) -> String {
    format!(
        "The proofs agent proved that your model breaks some specs. Each theorem below is a run (a config and a \
list of steps) that the kernel checked with `Fvs.Witness.refutes`:\n\n```lean\n{}\n```\n\n\
For each run, check every step against the code in `code/`. If the model allows something the code can't do \
(for example a step that accepts an id no task has), that is a mistake in the model: fix it and run \
`{check} model` until it reports no FAIL. If the code really can behave this way, leave the model as it is. \
Reply with, for each run, which it is and why.\n",
        theorems.join("\n\n"),
        check = c.check,
    )
}

/// To the proofs agent (resuming its session): the model changed after it refuted some drafts.
pub fn proofs_model_changed(c: &Ctx, drafts: &[String], refuted: &[String]) -> String {
    let v = format!("V{}", c.pr);
    let list: String = drafts.iter().map(|d| format!("- `{d}_{v}`\n")).collect();
    format!(
        "The model `Graph/{v}.lean` was fixed after you refuted {refuted:?}. Those specs may hold now: try to prove \
them, and remove a `_false` theorem that no longer goes through. Fix any proof the change broke. The theorems \
to aim for are:\n{list}\nRun `{check} proofs` until it reports no FAIL, and reply as before.\n",
        check = c.check,
    )
}

pub fn feedback(report: &[String]) -> String {
    let fails: Vec<&String> = report.iter().filter(|l| l.starts_with("FAIL")).collect();
    format!(
        "The engine ran the check again and it still reports these failures:\n\n{}\n\nFix them and run the check until it reports no FAIL.",
        fails.iter().map(|l| l.as_str()).collect::<Vec<_>>().join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command each prompt tells the agent to run must be exactly the one
    /// `Engine::stage` allows (`<script> <kind>`), or every check is denied.
    #[test]
    fn prompts_name_the_allowed_command() {
        let reqs = vec![("R1".to_string(), "x".to_string())];
        let project = Project {
            name: "demo".into(),
            namespace: "Demo".into(),
            language: "Rust".into(),
            about: "a rate limiter".into(),
            source: vec![],
            concurrent: false,
            vocabulary: Default::default(),
        };
        let c = Ctx { pr: 1, kind: "initial", requirements: &reqs, locked: &[], check: "/x/fvs-check", proved_before: &[], project: &project };
        assert!(model(&c).contains("`/x/fvs-check model`"));
        assert!(specs(&c, None).contains("`/x/fvs-check specs`"));
        assert!(proofs(&c, &["a".into()], &[]).contains("`/x/fvs-check proofs`"));
        let locked = vec![("a".to_string(), "A.".to_string())];
        let c2 = Ctx { pr: 2, kind: "feature", requirements: &reqs, locked: &locked, check: "/x/fvs-check", proved_before: &[], project: &project };
        assert!(reprove(&c2).contains("`/x/fvs-check reprove`"));
        assert!(reprove(&c2).contains("`a_V2`"));
        assert!(specs(&c2, Some("- `a`: proved")).contains("def kind : Fvs.PrKind"));
        // Nothing toolq-specific leaks into another project's prompts.
        let all = [model(&c), specs(&c, None), proofs(&c2, &["a".into()], &[("b".into(), "a".into())]), reprove(&c2), mutants(&c2),
            translate(&["a".into()], &project), judge(1, &project)].join("\n");
        for word in ["Toolq", "Python", "thread", "worker", "queue"] {
            assert!(!all.contains(word), "{word} in a prompt for a non-concurrent Rust project");
        }
        assert!(all.contains("Demo.WF") && all.contains("demo (Rust), a rate limiter"));
    }
}
