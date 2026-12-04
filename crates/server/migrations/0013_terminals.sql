-- Agent terminals: every session started from the Local tab, kept after it ends until the reader dismisses it.
CREATE TABLE terminals (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,              -- claude | pi | shell
    cwd TEXT NOT NULL,
    argv TEXT NOT NULL,              -- JSON array, as started
    prompt TEXT NOT NULL DEFAULT '',
    agent_session_id TEXT NOT NULL DEFAULT '', -- the --session-id an agent CLI was given, for a resume
    started_ms INTEGER NOT NULL,
    ended_ms INTEGER,                -- NULL while it runs
    exit_code INTEGER NOT NULL DEFAULT 0,
    last_screen TEXT NOT NULL DEFAULT '' -- the visible screen as plain text, saved when it ends (shown after a crash, PR B)
);
