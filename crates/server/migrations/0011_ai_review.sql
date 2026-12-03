-- G14b: AI code review. The last run per review; its findings are drafts, marked by run until the reader edits them.
CREATE TABLE ai_reviews (
    pr TEXT PRIMARY KEY, -- the review's key: a PR's "owner/name#number", a local review's worktree url
    run_id TEXT NOT NULL,
    head_sha TEXT NOT NULL,
    model TEXT NOT NULL,
    prompt TEXT NOT NULL,
    written_ms INTEGER NOT NULL,
    summary TEXT NOT NULL -- JSON: correctness, explanation, confidence, counts
);

ALTER TABLE review_drafts ADD COLUMN severity TEXT NOT NULL DEFAULT '';
ALTER TABLE review_drafts ADD COLUMN reasoning TEXT NOT NULL DEFAULT '';
ALTER TABLE review_drafts ADD COLUMN ai_run TEXT NOT NULL DEFAULT '';
ALTER TABLE review_drafts ADD COLUMN start_line INTEGER NOT NULL DEFAULT 0;
