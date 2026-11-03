//! Prompts for the three agent stages of a PR. Each stage gets one fresh
//! session; feedback rounds resume it.

pub struct Ctx<'a> {
    pub pr: u32,
    pub kind: &'a str,
    pub requirements: &'a [(String, String)],
    /// Locked specs from earlier PRs, by Lean name, with their doc sentence.
    pub locked: &'a [(String, String)],
    pub check: &'a str,
}

fn header(c: &Ctx) -> String {
    let reqs: String = c.requirements.iter().map(|(id, t)| format!("- {id}. {t}\n")).collect();
    let locked = if c.locked.is_empty() {
        "None yet: this is the first PR in the graph.\n".to_string()
    } else {
        c.locked.iter().map(|(n, d)| format!("- `Graph.Specs.{n}`: {d}\n")).collect()
    };
    format!(
        "You are working on PR {pr} of a Python codebase, in this folder. `ticket.md` is the PR's ticket; \
`code/` is the code at this PR; `diff.patch` is what changed. Read `ref/CONVENTIONS.md` first: it says \
exactly which Lean files to write and how. `ref/Mailbox.lean` is a worked example on a made-up system.\n\n\
Ticket requirements:\n{reqs}\nLocked specs (audited; reuse them by name, never edit or redefine them):\n{locked}",
        pr = c.pr,
    )
}

pub fn model(c: &Ctx) -> String {
    let v = format!("V{}", c.pr);
    format!(
        "{h}\n## Your task: the model\n\n\
Write `Graph/{v}.lean`, namespace `Graph.{v}`: a Lean model of the code in `code/` at this PR, following \
ref/CONVENTIONS.md (State, Step, `model`, `modelMeta`, `configs`, the observation function between \
`-- @obs begin` and `-- @obs end`). Model the code as it is, including any bug. Every thread (each worker, \
each caller) that can interleave must be part of the state, and code that another thread can interleave \
with must be separate steps.\n\n\
Run `{check} model` and fix everything it reports as FAIL. When it reports no FAIL, stop and reply with a \
short summary: what the steps are, which assumptions the model relies on, and anything in the code you \
found suspicious.\n",
        h = header(c),
        check = c.check,
    )
}

pub fn specs(c: &Ctx) -> String {
    let (v, k) = (format!("V{}", c.pr), format!("PR{:02}", c.pr));
    format!(
        "{h}\n## Your task: specs and examples\n\n\
The model is in `Graph/{v}.lean` (don't change it). This PR is a {kind}.\n\n\
1. Write `Graph/Specs/{k}.lean`: 3 to 5 candidate specs (namespace `Graph.Specs`), and `Graph.{k}.drafts` \
tagging each with the requirement or hazard it covers. Cover every ticket requirement that describes \
behavior. Then check the new steps and states only for these hazards: duplication (something done twice), \
loss (something never done), deadlock, starvation, ordering. Specs must be about events, never the model's \
state, so they stay true on later versions of the code.\n\
2. Write `Graph/Examples/{k}.lean` (`Graph.{k}.examples`): for each draft, at least one good example that \
is a run of the model, and at least one bad example (a scenario the ticket rules out) the spec must reject.\n\n\
Run `{check} specs` and fix everything it reports as FAIL, except one kind: if the model breaks a draft on a \
bounded run, decide whether the code has a bug (keep the spec and say so) or the spec is too strong (fix the \
spec, never by weakening it below what the ticket asks). Then reply with each draft's name, what it promises, \
and anything you think is a bug in the code.\n",
        h = header(c),
        kind = c.kind,
        check = c.check,
    )
}

pub fn proofs(c: &Ctx, drafts: &[String]) -> String {
    let (v, k) = (format!("V{}", c.pr), format!("PR{:02}", c.pr));
    let list: String = drafts.iter().map(|d| format!("- `{d}_{v}`\n")).collect();
    format!(
        "{h}\n## Your task: proofs\n\n\
The model is `Graph/{v}.lean`, the drafts are in `Graph/Specs/{k}.lean`; don't change either. Write \
`Graph/Proofs/{k}.lean` (namespace `Graph.Proofs`) with a theorem `<name>_{v} : Graph.{v}.model.Satisfies \
Graph.Specs.<name>` for as many of these as you can:\n{list}\n\
State each theorem with the exact term in the draft's `spec` field (for example `Graph.Specs.<name>.ofExt` \
if that is what the draft says); the check compares them. Use `Fvs.Model.satisfies_of_inv` as in \
ref/Mailbox.lean. Never change or weaken a spec to make its proof go through.\n\n\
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
        let c = Ctx { pr: 1, kind: "initial", requirements: &reqs, locked: &[], check: "/x/fvs-check" };
        assert!(model(&c).contains("`/x/fvs-check model`"));
        assert!(specs(&c).contains("`/x/fvs-check specs`"));
        assert!(proofs(&c, &["a".into()]).contains("`/x/fvs-check proofs`"));
    }
}
