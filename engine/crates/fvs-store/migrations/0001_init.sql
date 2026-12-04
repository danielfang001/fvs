-- One database file per eval run (runs/<eval_id>/fvs.db). An eval run holds
-- several engine runs (condition x repeat); every row carries its run_id.
-- Lean files in each run's graph repo are the source of truth; this is an index.

CREATE TABLE runs (
  id            TEXT PRIMARY KEY,
  condition     TEXT NOT NULL CHECK (condition IN ('property_tests', 'specs_from_scratch', 'graph_no_gate', 'full')),
  repeat_index  INTEGER NOT NULL,
  engine_commit TEXT NOT NULL,
  config        TEXT NOT NULL,            -- JSON: model, budget, gate layers on/off
  started_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE pr_runs (
  id        INTEGER PRIMARY KEY,
  run_id    TEXT NOT NULL REFERENCES runs(id),
  pr        INTEGER NOT NULL,
  tag       TEXT NOT NULL,
  base_tag  TEXT,
  variant   TEXT NOT NULL,                -- 'correct', a mutant id, or 'bug-first-commit'
  pr_kind   TEXT CHECK (pr_kind IN ('refactor', 'optimization', 'feature', 'initial')),
  status    TEXT NOT NULL DEFAULT 'pending',
  graph_commit TEXT,                      -- graph repo commit after admission
  title       TEXT NOT NULL DEFAULT '',
  description TEXT NOT NULL DEFAULT '',
  state       TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('merged', 'open', 'closed')),
  reviewer       TEXT,                    -- NULL while the review is waiting
  review_summary TEXT NOT NULL DEFAULT '',
  review_lines   INTEGER NOT NULL DEFAULT 0,
  UNIQUE (run_id, pr, variant)
);

CREATE TABLE requirements (
  pr_run_id INTEGER NOT NULL REFERENCES pr_runs(id),
  rid       TEXT NOT NULL,                -- 'R1', 'R2', ...
  text      TEXT NOT NULL,
  PRIMARY KEY (pr_run_id, rid)
);

-- kind 'axiom' is a written-down modeling assumption (no Lean `axiom` declarations).
-- kind 'observation' is a model's obs function: trusted, needs human audit when added or changed.
CREATE TABLE nodes (
  id            INTEGER PRIMARY KEY,
  run_id        TEXT NOT NULL REFERENCES runs(id),
  pr_run_id     INTEGER REFERENCES pr_runs(id),  -- the PR run that created it; NULL for axioms
  seeded_at_pr  INTEGER,                  -- axioms: first PR they were available to (they stay hidden before it)
  key           TEXT NOT NULL,            -- stable string id served to the frontend (usually the Lean name)
  label         TEXT NOT NULL,
  kind          TEXT NOT NULL CHECK (kind IN ('axiom', 'model', 'observation', 'lemma', 'spec')),
  level         TEXT CHECK (level IN ('external', 'internal')),
  lean_name     TEXT,
  file          TEXT,
  graph_commit  TEXT,
  statement     TEXT NOT NULL,
  doc           TEXT NOT NULL DEFAULT '',
  doc_provenance TEXT NOT NULL DEFAULT 'model' CHECK (doc_provenance IN ('human', 'model', 'model_confirmed')),
  preservation  INTEGER NOT NULL DEFAULT 0,  -- lemmas: "new model behaves like the old one"
  checks        TEXT NOT NULL DEFAULT '[]',  -- JSON list of {kind, text}
  blocked_reason TEXT,
  status        TEXT NOT NULL CHECK (status IN ('draft', 'proved', 'bounded', 'locked', 'rejected', 'superseded')),
  evidence      TEXT CHECK (evidence IN ('proof', 'bounded', 'none')),
  introduced_pr INTEGER,                  -- NULL for axioms (written assumptions), which exist before any PR
  superseded_by INTEGER REFERENCES nodes(id),
  UNIQUE (run_id, key),
  CHECK ((kind = 'axiom') = (introduced_pr IS NULL)),
  CHECK (kind = 'spec' OR level IS NULL),
  CHECK (kind <> 'spec' OR level IS NOT NULL),
  CHECK ((status = 'rejected') = (blocked_reason IS NOT NULL))
);

CREATE TABLE model_sources (
  model_id   INTEGER NOT NULL REFERENCES nodes(id),
  file       TEXT NOT NULL,
  repo_commit TEXT NOT NULL,
  step_lines TEXT NOT NULL,               -- JSON: step name -> list of line ranges
  PRIMARY KEY (model_id, file)
);

-- `dst` depends on `src`. 'proves': src is used to prove dst. 'assumes': model dst
-- relies on assumption src. 'observes': dst is the observation function of model src.
-- Blast radius follows all three.
CREATE TABLE edges (
  run_id  TEXT NOT NULL REFERENCES runs(id),
  src     INTEGER NOT NULL REFERENCES nodes(id),
  dst     INTEGER NOT NULL REFERENCES nodes(id),
  kind    TEXT NOT NULL CHECK (kind IN ('proves', 'assumes', 'observes')),
  PRIMARY KEY (src, dst, kind)
);

CREATE TABLE proof_history (
  id          INTEGER PRIMARY KEY,
  pr_run_id   INTEGER NOT NULL REFERENCES pr_runs(id),
  spec_id     INTEGER NOT NULL REFERENCES nodes(id),
  model_id    INTEGER NOT NULL REFERENCES nodes(id),
  result      TEXT NOT NULL CHECK (result IN ('proved', 'bounded_ok', 'counterexample', 'failed', 'timeout')),
  bound       TEXT,                       -- JSON config and depth, for bounded results
  trace       TEXT,                       -- counterexample steps
  lean_seconds REAL
);

CREATE TABLE spec_changes (
  id          INTEGER PRIMARY KEY,
  pr_run_id   INTEGER NOT NULL REFERENCES pr_runs(id),
  old_spec    INTEGER REFERENCES nodes(id),
  new_spec    INTEGER REFERENCES nodes(id),
  change      TEXT NOT NULL CHECK (change IN ('add', 'strengthen', 'weaken', 'remove', 'unchanged')),
  declared    INTEGER NOT NULL DEFAULT 0,
  requirement TEXT                         -- ticket requirement that justifies it
);

CREATE TABLE examples (
  id        INTEGER PRIMARY KEY,
  pr_run_id INTEGER NOT NULL REFERENCES pr_runs(id),
  spec_id   INTEGER NOT NULL REFERENCES nodes(id),
  kind      TEXT NOT NULL CHECK (kind IN ('good', 'bad')),
  trace     TEXT NOT NULL,
  expected  INTEGER NOT NULL,
  actual    INTEGER
);

CREATE TABLE gate_log (
  id             INTEGER PRIMARY KEY,
  pr_run_id      INTEGER NOT NULL REFERENCES pr_runs(id),
  spec_change_id INTEGER REFERENCES spec_changes(id),
  layer          INTEGER NOT NULL CHECK (layer BETWEEN 1 AND 6),
  enabled        INTEGER NOT NULL,
  verdict        TEXT NOT NULL CHECK (verdict IN ('pass', 'flag', 'reject')),
  details        TEXT                     -- JSON
);

CREATE TABLE reviews (
  id          INTEGER PRIMARY KEY,
  pr_run_id   INTEGER NOT NULL REFERENCES pr_runs(id),
  node_id     INTEGER REFERENCES nodes(id),
  spec_change_id INTEGER REFERENCES spec_changes(id),
  reviewer    TEXT NOT NULL,              -- 'simulated' or a person
  decision    TEXT NOT NULL CHECK (decision IN ('approve', 'reject')),
  lines_shown INTEGER,
  minutes     REAL,
  note        TEXT
);

CREATE TABLE findings (
  id        INTEGER PRIMARY KEY,
  pr_run_id INTEGER NOT NULL REFERENCES pr_runs(id),
  kind      TEXT NOT NULL CHECK (kind IN ('code_bug', 'spec_too_strong', 'undecided')),  -- undecided until review
  spec_id   INTEGER REFERENCES nodes(id),
  trace     TEXT NOT NULL
);

CREATE TABLE llm_calls (
  id          INTEGER PRIMARY KEY,
  run_id      TEXT NOT NULL REFERENCES runs(id),
  pr_run_id   INTEGER REFERENCES pr_runs(id),
  stage       TEXT NOT NULL,
  model       TEXT NOT NULL,
  cache_key   TEXT NOT NULL,
  cache_hit   INTEGER NOT NULL,
  input_tokens  INTEGER, output_tokens INTEGER,
  cache_read_tokens INTEGER, cache_write_tokens INTEGER,
  usd         REAL,
  wall_seconds REAL,
  log_path    TEXT NOT NULL,
  audit       TEXT                         -- JSON: blocked or out-of-workspace tool calls
);

CREATE TABLE lean_calls (
  id          INTEGER PRIMARY KEY,
  run_id      TEXT NOT NULL REFERENCES runs(id),
  pr_run_id   INTEGER REFERENCES pr_runs(id),
  stage       TEXT NOT NULL,
  kind        TEXT NOT NULL,
  cpu_seconds REAL,
  ok          INTEGER NOT NULL,
  log_path    TEXT
);

-- Gate attempts for a PR, in order (what the frontend shows per PR).
CREATE TABLE gate_attempts (
  pr_run_id    INTEGER NOT NULL REFERENCES pr_runs(id),
  attempt      INTEGER NOT NULL,
  result       TEXT NOT NULL CHECK (result IN ('passed', 'blocked', 'bug_found')),
  layer_number INTEGER,
  layer_name   TEXT,
  reason       TEXT NOT NULL,
  PRIMARY KEY (pr_run_id, attempt),
  CHECK ((result = 'passed') = (layer_number IS NULL))
);

-- Existing nodes a PR built on (also the numerator of the graph hit rate).
CREATE TABLE pr_reuse (
  pr_run_id INTEGER NOT NULL REFERENCES pr_runs(id),
  node_id   INTEGER NOT NULL REFERENCES nodes(id),
  PRIMARY KEY (pr_run_id, node_id)
);

-- Eval harness only. One row per (run, PR, variant) scored.
CREATE TABLE eval_cells (
  id         INTEGER PRIMARY KEY,
  pr_run_id  INTEGER NOT NULL REFERENCES pr_runs(id),
  guarantee  TEXT,                         -- guarantee the mutant breaks; NULL for correct code and harmless mutants
  caught     INTEGER,
  caught_by  TEXT,                         -- 're_proof', 'bounded_check', 'gate_layer_N', 'tests'
  miss_label TEXT CHECK (miss_label IN ('model_lost_bug', 'spec_too_weak', 'gate_let_through')),
  details    TEXT                          -- JSON: reference-spec check results
);

-- Eval harness only: after each PR, is each in-force guarantee still covered by the locked specs?
CREATE TABLE coverage (
  pr_run_id  INTEGER NOT NULL REFERENCES pr_runs(id),
  guarantee  TEXT NOT NULL,
  covered    INTEGER,                      -- NULL when the reference spec is not written yet
  method     TEXT NOT NULL,                -- 'mutant' or 'reference_spec'
  details    TEXT,
  PRIMARY KEY (pr_run_id, guarantee, method)
);
