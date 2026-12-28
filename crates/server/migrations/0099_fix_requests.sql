-- "Ask an agent to fix it": which session was asked to fix which failed check. Owned by the PR server.
CREATE TABLE fix_requests (
    repo TEXT NOT NULL,           -- owner/name, or a Local PR's repository key
    number INTEGER NOT NULL,      -- the pull request's
    check_id TEXT NOT NULL,       -- job:<id> | status:<id>
    attempt INTEGER NOT NULL,
    session_id TEXT NOT NULL,
    started INTEGER NOT NULL,     -- 1: the request started the session, which counts to the limit while it is open
    asked_ms INTEGER NOT NULL,
    PRIMARY KEY (repo, number, check_id, attempt)
);
