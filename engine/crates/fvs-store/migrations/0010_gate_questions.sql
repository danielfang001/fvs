-- Sign-off questions the gate raises about a PR as a whole, not about one
-- new spec: a locked spec that lost its proof, or mutants no spec rejects.
CREATE TABLE gate_questions (
  id         INTEGER PRIMARY KEY,
  pr_run_id  INTEGER NOT NULL REFERENCES pr_runs(id),
  kind       TEXT NOT NULL CHECK (kind IN ('lost_proof', 'surviving_mutants')),
  subject    TEXT NOT NULL,             -- the spec, or the mutants
  question   TEXT NOT NULL,             -- what the reviewer is asked
  details    TEXT,                      -- what the reviewer needs to answer it
  decision   TEXT CHECK (decision IN ('approve', 'reject')),
  reviewer   TEXT,
  minutes    REAL,
  note       TEXT
);
