-- One row per mutant run (or correct / buggy-commit run) scored by the eval
-- harness. The run itself happens in a fork (its own eval folder), so the
-- main run's graph is never touched. The engine never reads this table.
CREATE TABLE mutant_results (
  id          INTEGER PRIMARY KEY,
  run_id      TEXT NOT NULL REFERENCES runs(id),
  pr          INTEGER NOT NULL,
  variant     TEXT NOT NULL,      -- a mutant id, 'bug-first-commit' or 'correct'
  guarantee   TEXT,               -- ledger id the variant breaks; NULL when it breaks none
  fork        TEXT NOT NULL,      -- eval id of the fork
  outcome     TEXT NOT NULL CHECK (outcome IN ('blocked', 'bug_found', 'review_rejected', 'admitted', 'engine_failed')),
  gate_layer  INTEGER,            -- the layer that blocked, when blocked or bug_found
  caught      INTEGER NOT NULL,   -- outcome is blocked, bug_found or review_rejected
  miss_label  TEXT CHECK (miss_label IN ('model_lost_bug', 'spec_too_weak', 'gate_let_through')),
  key_result  TEXT,               -- the guarantee's reference spec on the engine's model: holds, violated or missing
  usd         REAL,
  seconds     REAL,
  details     TEXT,               -- JSON
  recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
CREATE INDEX mutant_results_by_run ON mutant_results (run_id, pr, variant);
