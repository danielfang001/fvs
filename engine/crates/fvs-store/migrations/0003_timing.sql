-- How long a PR run takes, start to finish (snapshot, agent stages, checks,
-- admission), and how long each Lean check inside it takes. Agent calls already
-- record theirs in llm_calls.wall_seconds.
ALTER TABLE pr_runs ADD COLUMN started_at TEXT;
ALTER TABLE pr_runs ADD COLUMN finished_at TEXT;
ALTER TABLE pr_runs ADD COLUMN wall_seconds REAL;
ALTER TABLE lean_calls ADD COLUMN wall_seconds REAL;
