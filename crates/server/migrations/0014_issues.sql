-- New issue (goals/new-issue): a terminal's purpose, and the work record of the issues its agent proposes.
ALTER TABLE terminals ADD purpose TEXT NOT NULL DEFAULT ''; -- '' | 'issue'

CREATE TABLE issues (
  id TEXT PRIMARY KEY,
  cwd TEXT NOT NULL,             -- the repository folder the session ran in
  session_id TEXT NOT NULL,      -- the terminal session that proposed it
  kind TEXT NOT NULL,            -- claude | pi
  title TEXT NOT NULL,
  body TEXT NOT NULL,            -- markdown
  progress TEXT NOT NULL,        -- drafted | approved | saved | filed
  forgejo_url TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE INDEX issues_session ON issues (session_id);

-- Each stage of an issue, Plannotator style: markdown with its JSON beside it.
CREATE TABLE issue_stages (
  issue_id TEXT NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
  stage TEXT NOT NULL,           -- interview | proposal | issue
  n INTEGER NOT NULL,            -- 1, 2… within the stage
  markdown TEXT NOT NULL,
  json TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  PRIMARY KEY (issue_id, stage, n)
);
