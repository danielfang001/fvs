-- What a run is doing, for a person watching it live (DESIGN.md section 10).
-- Append-only. Never read by the engine, never shown to an agent.
CREATE TABLE events (
  id      INTEGER PRIMARY KEY AUTOINCREMENT,
  run_id  TEXT NOT NULL REFERENCES runs(id),
  pr      INTEGER,
  at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  kind    TEXT NOT NULL,
  data    TEXT NOT NULL                    -- JSON object
);
CREATE INDEX events_by_run ON events (run_id, id);
