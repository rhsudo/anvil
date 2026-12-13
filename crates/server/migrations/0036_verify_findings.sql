-- A verifier round's findings as data (goals/a-verifier-agent-per-goal-it-proves-each, group 2): how many the round's
-- review found, so verify_conclude's guard can check each has a verdict. From now on `findings` holds the verifier's
-- verdicts as JSON, by finding number in the review's order: {"1": {"verdict": "Confirmed", "evidence": "..."}}.
ALTER TABLE verify_rounds ADD COLUMN findings_total INTEGER NOT NULL DEFAULT 0;
UPDATE verify_rounds SET findings = '{}' WHERE findings = '';
