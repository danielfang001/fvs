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
  kind          TEXT NOT NULL CHECK (kind IN ('axiom', 'model', 'observation', 'lemma', 'spec')),
  level         TEXT CHECK (level IN ('external', 'internal')),
  lean_name     TEXT,
  file          TEXT,
  graph_commit  TEXT,
  statement     TEXT NOT NULL,
  doc           TEXT,
  status        TEXT NOT NULL CHECK (status IN ('draft', 'proved', 'bounded', 'locked', 'rejected', 'superseded')),
  evidence      TEXT CHECK (evidence IN ('proof', 'bounded', 'none')),
  introduced_pr INTEGER NOT NULL,
  superseded_by INTEGER REFERENCES nodes(id)
);

CREATE TABLE model_sources (
  model_id   INTEGER NOT NULL REFERENCES nodes(id),
  file       TEXT NOT NULL,
  repo_commit TEXT NOT NULL,
  step_lines TEXT NOT NULL,               -- JSON: step name -> list of line ranges
  PRIMARY KEY (model_id, file)
);

-- 'proves': A is used to prove B. 'assumes': model B relies on assumption A.
-- 'observes': observation function A belongs to model B. Blast radius follows all three.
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
  kind      TEXT NOT NULL CHECK (kind IN ('code_bug', 'spec_too_strong')),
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
