# fvs

`fvs` keeps machine-checked promises about a codebase across pull requests. An AI agent keeps a
Lean model of the code up to date, writes promises (Lean definitions over the events the code
produces), and `fvs2 check` proves each promise or searches every short run for one that breaks it.
The verdict (merge, stop or unsure) comes from those checks, not from the agent.

## Requirements

- Rust (`engine/rust-toolchain.toml`) and Lean through elan (`lean/lean-toolchain`, v4.34.1)
- The `claude` CLI (Claude Code), logged in; the agents run through it
- Python 3 with pytest, for the benches' code

## Build

```sh
cd lean && lake build && cd ..
cd engine && CARGO_TARGET_DIR=target-v2 cargo build --release -p fvs2 -p fvs2-bench -p fvs-cli
```

The binaries land in `engine/target-v2/release/`. `fvs2-bench` expects `fvs2` next to it.

## Run a bench

Each bench in `benches/` is one real bug: PRs 1–4 are correct, PR 5 has a buggy variant
(`<bench>-1`) and the fixed version (`correct`). Agents work in `~/.fvs-work` (or `$FVS_WORK`) and
never see `ground_truth/`.

```sh
B=engine/target-v2/release

# Open-ended: the agent picks its own promises
$B/fvs2-bench run --bench treg-961 --out runs/v2/treg-961-open \
  --from 1 --to 5 --variants 5:treg-961-1

# Targeted: an AI reviewer lists suspicions, one promise per suspicion
$B/fvs2-bench run --bench treg-961 --out runs/v2/treg-961-targeted \
  --from 1 --to 5 --variants 5:treg-961-1 --approach notest

# Results table
$B/fvs2-bench report --out runs/v2/treg-961-targeted
```

Benches: `treg-961`, `treg-1110`, `treg-1174`, `treg-1409`, `treg-1615`, `cacheout-60`.
Useful limits: `--max-usd-per-pr`, `--max-usd-total`, `--timeout-s`.

AI reviewer baseline (one verdict, no Lean), per PR and variant:

```sh
$B/fvs naive --bench treg-961 --eval treg-961 --run review --pr 5 --variant treg-961-1 --mode review
```

## Use fvs2 directly

Inside a project folder, the agent's loop is:

```sh
fvs2 status      # what changed, what broke, what to do next
fvs2 check       # compile, check no shortcuts, prove, search
fvs2 show <name> # one promise or lemma and its last error
fvs2 promises    # every promise so far
```

`fvs2 guide` prints the full instructions the agent gets.

## Layout

- `engine/crates/fvs2`: the `fvs2` CLI; `fvs2-bench`: runs an agent through a bench
- `lean/Fvs`: the shared Lean library (events, `Model`, `Spec`, invariants)
- `benches/`: the six bug-and-fix benches
