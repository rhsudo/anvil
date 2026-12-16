-- The orchestrator is capped by open PRs (work.rs OPEN_PR_LIMIT), not by a start budget.
ALTER TABLE orchestration DROP COLUMN budget;
ALTER TABLE orchestration DROP COLUMN queued;
