-- Projects (the issues actor's): a name and a key prefix, fixed once made, and the repositories linked to it, each in
-- at most one. An issue's key is its project and number, kept on the issue for life: `next_n` only goes up, so a
-- number is never reused, and a repository moving project leaves its issues' keys as they are.
CREATE TABLE projects (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    prefix TEXT NOT NULL UNIQUE,
    next_n INTEGER NOT NULL DEFAULT 1,
    created_ms INTEGER NOT NULL
);
CREATE TABLE project_repos (
    path TEXT PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id)
);
ALTER TABLE issues ADD COLUMN project_id INTEGER REFERENCES projects(id);
ALTER TABLE issues ADD COLUMN key_n INTEGER;
-- The repository an issue was made in (its main checkout), set at creation, so a link keys it with no git. Null on
-- issues from before this: a link finds those through git.
ALTER TABLE issues ADD COLUMN repo TEXT;
CREATE UNIQUE INDEX issues_key ON issues(project_id, key_n) WHERE key_n IS NOT NULL;
