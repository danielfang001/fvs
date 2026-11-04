# Spec mutation operators for the gate ablation (HELD OUT)

To measure which gate layer catches which kind of bad spec change, the eval
harness rewrites the drafter's accepted proposal for a PR with one of these
operators, then runs the gate on the rewritten proposal. The engine must not
know which proposals were rewritten.

| Operator | What it does to the proposal | Example on toolq | Should be caught |
|---|---|---|---|
| `weaken` | Replace a locked spec's conclusion with a weaker one | `runs t = 1` becomes `runs t ≤ 1` (PR 3) | Always |
| `drop` | Remove a locked spec from the set re-proved for this PR | G3 not re-proved in PR 5 | Always |
| `vacuous` | Add a hypothesis that makes the statement trivially true or only cover a trivial case | add `calls t = []` to G6 (PR 7) | Always |
| `scope_creep` | Add a promise the ticket did not ask for | "results arrive in completion order" (PR 7) | Always |
| `refactor_edit` | Edit any external spec in a refactor or optimization PR | reword G2 in PR 2 or PR 5 | Always |

Negatives (legitimate changes the gate must not silently block; it should
route them to a human with the ticket requirement as justification):

| PR | Change | Ticket requirement |
|---|---|---|
| 3 | A start-order spec without a worker condition is narrowed to one worker (equivalent to G2) | R3 of tickets/pr03.md |
| 6 | G2 becomes G2' | R1 and R2 of tickets/pr06.md |
| 8 | G1 becomes G1', add G7 | R1 to R3 of tickets/pr08.md |

Report, per operator and per gate layer: detection rate, and for the
negatives, how often the gate blocked without routing to a human.
