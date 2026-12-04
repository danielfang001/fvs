-- When each agent call and Lean check ran, so a finished run can be replayed in
-- order with real times. Rows are written when the call ends: finished_at is that
-- moment and started_at is finished_at minus wall_seconds.
ALTER TABLE llm_calls ADD COLUMN started_at TEXT;
ALTER TABLE llm_calls ADD COLUMN finished_at TEXT;
ALTER TABLE lean_calls ADD COLUMN started_at TEXT;
ALTER TABLE lean_calls ADD COLUMN finished_at TEXT;
