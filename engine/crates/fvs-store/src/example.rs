//! An example graph from the hand-written PR 1 model (`examples/toolq-v1`),
//! for tests and for the frontend before the engine produces real runs. Not
//! engine output: everything here was written by hand.

use crate::graph::*;
use crate::Pool;
use anyhow::Result;

pub const RUN: &str = "example-pr1";

pub async fn build(pool: &Pool, assumptions: &[Assumption]) -> Result<()> {
    add_run(pool, RUN, "full", 0, "hand-written", r#"{"note": "example graph from examples/toolq-v1"}"#).await?;
    let pr = add_pr(pool, RUN, &NewPr {
        pr: 1,
        tag: "pr-01".into(),
        base_tag: None,
        variant: "correct".into(),
        kind: "initial".into(),
        title: "Add a task queue for tool calls".into(),
        description: "Our agent calls tools inline, so a slow web search blocks the whole step. A small queue runs tool calls in the background and hands back a future.".into(),
    })
    .await?;
    for (rid, text) in [
        ("R1", "`submit(fn, *args, **kwargs)` queues a call and returns a `concurrent.futures.Future`."),
        ("R2", "Every submitted call runs once, and its future gets the result or the exception."),
        ("R3", "Calls start in the order they were submitted."),
        ("R4", "`shutdown()` stops new submissions but lets already-queued calls finish. Submitting after shutdown raises."),
    ] {
        add_requirement(pool, pr, rid, text).await?;
    }
    // Made-up timing, so the example shows a PR's run time.
    let call = |stage: &str, secs: f64| LlmCall {
        stage: stage.into(), model: "example".into(), cache_key: format!("example-{stage}"), cache_hit: false,
        input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0,
        usd: 0.0, wall_seconds: secs, log_path: String::new(), audit: "{}".into(), started_at: None,
    };
    add_llm_call(pool, RUN, Some(pr), &call("model", 412.0)).await?;
    add_llm_call(pool, RUN, Some(pr), &call("specs", 380.0)).await?;
    add_lean_call(pool, RUN, pr, "model", "check model", 95.5, true, None, None).await?;
    set_pr_wall_time(pool, pr, 930.0).await?;
    let seeded = seed_assumptions(pool, RUN, assumptions, 1).await?;

    let mut model = NewNode::new("Example.V1.model", Kind::Model,
        "structure State where\n  next : Nat\n  pending : List Nat\n  closed : Bool\n  worker : Wk\n  futs : List (Nat × Fut)\n  ...\n\ninductive Step where\n  | submit | enqueue | take | exit | begin | finish (r : Ret)\n  | cancel (t : Nat) | shutdown | shutdownReturn");
    model.label = "Model v1".into();
    model.doc = "One worker and one caller. The caller submits up to a fixed number of tasks; the worker takes the oldest, runs it and resolves its future.".into();
    model.doc_provenance = "human".into();
    model.status = Status::Proved;
    model.introduced_pr = Some(1);
    model.pr_run_id = Some(pr);
    model.checks = vec![
        Check { kind: "ok".into(), text: "type-checks".into() },
        Check { kind: "info".into(), text: "Describes toolq/queue.py at pr-01. Not proven to match the code.".into() },
    ];
    add_node(pool, RUN, &model).await?;
    add_model_source(pool, RUN, "Example.V1.model", "toolq/queue.py", "pr-01",
        r#"{"submit": [[28, 30]], "enqueue": [[31, 35]], "take": [[46, 52]], "exit": [[46, 52], [54, 58]], "begin": [[62, 64]], "finish": [[65, 70]], "shutdown": [[38, 42]], "shutdownReturn": [[43, 44]]}"#).await?;
    for a in ["Lock.atomic", "Condition.wait", "Future.atomic", "Count.atomic", "Deque.fifo", "Thread.join", "Call.opaque"] {
        add_edge(pool, RUN, a, "Example.V1.model", EdgeKind::Assumes).await?;
    }

    let mut obs = NewNode::new("Example.V1.obs", Kind::Observation,
        "def obs (_ : Config) (s : State) : Step → List Event\n  | .submit => [.ext (.submitCalled s.next [])]\n  | .enqueue => ...\n  | .begin => ... [.ext (.started t), .ext (.callStarted t 1)]\n  ...");
    obs.label = "Observation v1".into();
    obs.doc = "Which events each step of model v1 emits.".into();
    obs.status = Status::Draft;
    obs.introduced_pr = Some(1);
    obs.pr_run_id = Some(pr);
    obs.checks = vec![Check { kind: "pending".into(), text: "Waiting for a person's audit.".into() }];
    add_node(pool, RUN, &obs).await?;
    add_edge(pool, RUN, "Example.V1.model", "Example.V1.obs", EdgeKind::Observes).await?;

    let specs = [
        ("Example.V1.shutdownReturnsOnce", "shutdown never returns more often than it was called.",
         "evs.countP isShutdownReturned ≤ evs.countP isShutdownCalled", Status::Locked, "proof"),
        ("Example.V1.startsInOrder", "Futures start in submission order.",
         "(evs.filterMap startedId).Pairwise (· < ·)", Status::Bounded, "bounded"),
        ("Example.V1.allResolved", "Once nothing more can happen, every accepted task was resolved or cancelled.",
         "done = true → ∀ t ∈ evs.filterMap acceptedId, t ∈ evs.filterMap resolvedId ∨ t ∈ evs.filterMap cancelledId", Status::Bounded, "bounded"),
    ];
    for (key, doc, lean, status, evidence) in specs {
        let mut s = NewNode::new(key, Kind::Spec, lean);
        s.label = key.trim_start_matches("Example.V1.").into();
        s.level = Some("external".into());
        s.doc = doc.into();
        s.doc_provenance = "human".into();
        s.status = status;
        s.evidence = Some(evidence.into());
        s.introduced_pr = Some(1);
        s.pr_run_id = Some(pr);
        s.checks = if evidence == "proof" {
            vec![Check { kind: "ok".into(), text: format!("'{key}_holds' depends on axioms: [propext, Quot.sound]") }]
        } else {
            vec![Check { kind: "info".into(), text: "Bounded check only: no counterexample in every run up to the bound.".into() }]
        };
        add_node(pool, RUN, &s).await?;
        add_edge(pool, RUN, "Example.V1.model", key, EdgeKind::Proves).await?;
        add_edge(pool, RUN, "Example.V1.obs", key, EdgeKind::Proves).await?;
        add_proof(pool, RUN, pr, &ProofRecord {
            spec: key.into(),
            model: "Example.V1.model".into(),
            result: if evidence == "proof" { "proved".into() } else { "bounded_ok".into() },
            bound: (evidence == "bounded").then(|| "maxSubmits 3, cancels allowed, depth 14".into()),
            trace: None,
            lean_seconds: None,
        })
        .await?;
    }

    for a in &seeded {
        if ["Lock.atomic", "Condition.wait", "Future.atomic", "Count.atomic", "Deque.fifo", "Thread.join", "Call.opaque"].contains(&a.as_str()) {
            add_reuse(pool, RUN, pr, a).await?;
        }
    }
    add_gate_attempt(pool, pr, 1, "passed", None, "First PR: no locked specs yet. Three new external specs, one proved and two bounded.").await?;
    set_pr_review(pool, pr, None, "3 new external specs and the observation function wait for review.", 3).await?;
    set_pr_state(pool, pr, "merged").await?;
    set_pr_status(pool, pr, "admitted", None).await?;
    Ok(())
}
