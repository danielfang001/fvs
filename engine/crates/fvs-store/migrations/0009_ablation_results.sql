-- Gate ablation: a PR's accepted proposal rewritten with one operator from
-- spec_mutations.md, then judged by the gate (with some layers off, maybe).
-- The engine never reads this table.
CREATE TABLE ablation_results (
  id             INTEGER PRIMARY KEY,
  run_id         TEXT NOT NULL REFERENCES runs(id),
  pr             INTEGER NOT NULL,
  operator       TEXT NOT NULL,
  layers_off     TEXT NOT NULL,      -- JSON list of gate layers switched off
  fork           TEXT NOT NULL,
  rewrite        TEXT,               -- the rewriter's change.md
  outcome        TEXT NOT NULL CHECK (outcome IN ('blocked', 'bug_found', 'review_rejected', 'admitted', 'engine_failed')),
  block_layer    INTEGER,            -- the layer that blocked
  flagged_layers TEXT,               -- JSON list of layers that flagged or rejected
  risk           TEXT,               -- the review level it was routed to
  caught         INTEGER NOT NULL,   -- blocked, bug_found, or rejected at review
  usd            REAL,
  details        TEXT,
  recorded_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
