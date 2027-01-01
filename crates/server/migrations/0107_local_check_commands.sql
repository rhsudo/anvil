-- A repository's saved check commands, in order: what its local checks run when a commit has no workflow files.
-- Owned by the LocalChecks actor (local/checks.rs).
CREATE TABLE local_check_commands (
  repo_path TEXT NOT NULL,          -- the repository's main checkout
  position INTEGER NOT NULL,
  name TEXT NOT NULL,
  command TEXT NOT NULL,
  PRIMARY KEY (repo_path, position)
);
