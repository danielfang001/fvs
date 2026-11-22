# grok-chat

Real bugs from Grok Build (xAI's Rust coding agent,
https://github.com/xai-org/grok-build), set up as a bench in the toolq-bench
format.

## The code

A slice of the `xai-chat-state` crate: the actor that owns the agent's
conversation history. One tokio task takes commands from a cloneable
`ChatStateHandle`, appends and saves items, repairs unanswered tool calls,
keeps a running token count next to the provider's reported count, handles
rewinds and history replaces, and answers queries about the current turn.

Each `versions/prNN/` is a standalone Cargo workspace that builds and tests
offline (`cargo test --offline`; tokio, tokio-util and tracing come from
crates.io, pinned by `Cargo.lock`):

- `src/`: the slice, about 2000 lines in pr05 (1280 without comments and
  blank lines), plus `src/actor/tests.rs` and small test modules.
- `stubs/xai-grok-sampling-types`: a stand-in for the 14 000-line upstream
  types crate. Conversation types, constructors and the tool-call repair
  functions are copied from upstream; fields the actor never reads are dropped.
- `stubs/xai-token-estimation`: the upstream crate, unchanged.

What was cut from upstream, the same way in every version: request building
(`request_builder.rs`, except one constant), compaction utilities, image
budgets and image stripping, the usage ledger, credentials, harness traces,
the disk-acknowledged working-directory switch, and the narrow queries that
need any of those. Everything kept is upstream text, apart from removed
fields and imports, one dead-code `allow`, and two short section comments.
`ground_truth/build_tools/make_version.py` does the cutting.

## PRs

Each PR is the slice at one upstream commit.

| PR | Upstream | Date | What changes |
|---|---|---|---|
| 1 | 19d42e35 | 2026-08-19 | The actor as it was |
| 2 | 07b2f714 | 2026-08-23 | `push_model_output` / `push_unreported_model_output` |
| 3 | bc7f02ed | 2026-08-28 | Reasoning estimate; every rewrite scales the total by the provider ratio |
| 4 | bb7f39d5 | 2026-08-31 | Report reassembly after output-limit cuts; dead continue reminders removed; batch push |
| 5 | 72a61251 | 2026-09-01 | Whole-turn assistant text; acknowledged batch push |

PRs 1 and 2 contain the code that PRs 2 to 4 later fixed. That is the
history: the bugs shipped.

## Variants

`ground_truth/prs/prNN.yaml` lists each variant as exact text edits on that
PR's version. A harmful variant undoes one upstream fix (or part of one) and
leaves the rest of the PR alone. 7 harmful, 2 harmless:

| Id | Bug |
|---|---|
| gc-02-1 | Provider-counted model output is added to the estimate again |
| gc-03-1 | A reasoning item's text and encrypted copy are both counted |
| gc-03-2 | A non-compaction replace resets the total to the raw estimate |
| gc-03-3 | A rewind (`truncate_to_prompt_index`) resets the total to the raw estimate |
| gc-04-1 | A new user input does not remove a dead continue reminder |
| gc-04-2 | A harness halt does not remove a dead continue reminder |
| gc-04-3 | Only a new prompt removes a dead reminder; mid-turn inputs do not |
| gc-03-h, gc-05-h | Harmless rewrites |

## Regression tests

The tests upstream added with each fix live in
`ground_truth/oracle_tests/prNN.rs`, never in `versions/`. Shipping them would
hand the bug to the reviewer, and the buggy code originally shipped without
them. Upstream's test `non_compaction_replace_does_not_carry_overhead` (PRs 1
and 2), which asserted the old behavior, is left out for the same reason.

## Validation

```
python3 ground_truth/oracle_tests/run.py --memcap ../../tools/memcap.py
```

For each PR it copies the version, appends the regression tests of that PR
and all earlier ones to `src/actor/tests.rs`, and runs `cargo test`. Every
correct version passes. Every harmful variant fails exactly the tests listed
in its `tests:` field. Both harmless variants pass. The run also checks each
variant against the repo's own tests alone: none of the 9 fails them, so a
reviewer cannot find these bugs by running `cargo test`.
