-- The naive baselines: one agent call decides whether a PR variant should be
-- merged or stopped, with none of the engine's pipeline (`fvs naive`).
-- `review`: tickets, code and diff, and any command. `lean`: the same plus
-- the Lean library and an empty graph. The engine never reads this table.
-- No foreign key: these runs are not in `runs`.
CREATE TABLE naive_results (
  id          INTEGER PRIMARY KEY,
  run_id      TEXT NOT NULL,
  mode        TEXT NOT NULL CHECK (mode IN ('review', 'lean')),
  pr          INTEGER NOT NULL,
  variant     TEXT NOT NULL,
  guarantee   TEXT,              -- the ledger id the variant breaks; NULL for correct and harmless
  decision    TEXT NOT NULL,     -- 'stop', 'merge', or 'none' (no readable verdict; counts as merge)
  reason      TEXT,
  stopped     INTEGER NOT NULL,  -- decision = 'stop'
  usd         REAL,
  seconds     REAL,
  details     TEXT,              -- JSON: the agent's final reply, the Lean record, cache_hit
  recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
