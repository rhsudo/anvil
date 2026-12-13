-- A goal's verifier rounds (goals/a-verifier-agent-per-goal-it-proves-each): after its last group closes, a verifier
-- session proves the goal's facts at the PR's head. Each round keeps that head, the PR's CI there (JSON: state and its
-- red jobs), the PR-wide AI review's findings (markdown), the verifier's fact verdicts (JSON: id → verdict, evidence,
-- expected, got) and finding verdicts (markdown), and how it ended (empty while running).
CREATE TABLE verify_rounds (
    goal_id TEXT NOT NULL REFERENCES goals(id) ON DELETE CASCADE,
    n INTEGER NOT NULL,
    session_id TEXT NOT NULL DEFAULT '',
    head TEXT NOT NULL DEFAULT '',
    ci TEXT NOT NULL DEFAULT '',
    review TEXT NOT NULL DEFAULT '',
    facts TEXT NOT NULL DEFAULT '{}',
    findings TEXT NOT NULL DEFAULT '',
    started_ms INTEGER NOT NULL,
    ended_ms INTEGER,
    conclusion TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (goal_id, n)
);
