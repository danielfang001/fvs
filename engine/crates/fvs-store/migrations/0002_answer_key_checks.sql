-- Eval harness only: every reference spec in force at a PR, bounded-checked on the
-- engine's model of the correct code at that PR. Correct code breaks nothing, so a
-- 'violated' row means the model or the answer key is wrong. Scoring that PR waits
-- until the latest check for it, against the current answer key, has none.
CREATE TABLE answer_key_checks (
  id          INTEGER PRIMARY KEY,
  run_id      TEXT NOT NULL REFERENCES runs(id),
  pr          INTEGER NOT NULL,
  key_version TEXT NOT NULL,               -- SHA-256 of ground_truth/reference/FROZEN
  checked_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
  guarantee   TEXT NOT NULL,
  config      TEXT NOT NULL,
  result      TEXT NOT NULL CHECK (result IN ('holds', 'violated', 'missing')),
  complete    INTEGER,                     -- holds: whether the search finished within budget
  trace       TEXT                         -- violated: the counterexample's events
);
CREATE INDEX answer_key_checks_by_pr ON answer_key_checks (run_id, pr, checked_at);
