-- The property-test baseline, scored: its suite after PR k run on PR k's
-- correct code and on each variant. The engine never reads this table.
CREATE TABLE test_results (
  id          INTEGER PRIMARY KEY,
  run_id      TEXT NOT NULL REFERENCES runs(id),
  pr          INTEGER NOT NULL,
  variant     TEXT NOT NULL,      -- 'correct', a mutant id, or 'bug-first-commit'
  guarantee   TEXT,               -- ledger id the variant breaks; NULL when it breaks none
  runs        INTEGER NOT NULL,   -- how many times the suite ran
  failed_runs INTEGER NOT NULL,   -- how many of those failed
  caught      INTEGER NOT NULL,   -- failed_runs > 0
  output      TEXT,               -- last lines of the first failing run
  seconds     REAL,
  recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
CREATE INDEX test_results_by_run ON test_results (run_id, pr, variant);
