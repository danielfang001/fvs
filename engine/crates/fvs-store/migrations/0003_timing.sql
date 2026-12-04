-- How long a PR run takes, start to finish (snapshot, agent stages, checks,
-- admission), and how long each Lean check inside it takes. Agent calls already
-- record theirs in llm_calls.wall_seconds.
ALTER TABLE pr_runs ADD COLUMN started_at TEXT;
ALTER TABLE pr_runs ADD COLUMN finished_at TEXT;
ALTER TABLE pr_runs ADD COLUMN wall_seconds REAL;
ALTER TABLE lean_calls ADD COLUMN wall_seconds REAL;

-- Answer-key checks are told apart by number, not by timestamp: two checks in
-- the same millisecond had the same checked_at, and their rows got mixed up.
ALTER TABLE answer_key_checks ADD COLUMN check_no INTEGER;
