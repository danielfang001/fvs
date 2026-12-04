-- Gate layer 6: the review level a PR was routed to (DESIGN.md section 12).
ALTER TABLE pr_runs ADD COLUMN risk TEXT CHECK (risk IN ('light', 'standard', 'sign-off'));
