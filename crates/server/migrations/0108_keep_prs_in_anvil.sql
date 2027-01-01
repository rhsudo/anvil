-- "Keep pull requests in Anvil": a new goal's pull request in this repository is a Local one, also with origin on the
-- signed-in Forgejo. Owned by the Repos actor (local/repos.rs).
ALTER TABLE local_repos ADD COLUMN keep_prs INTEGER NOT NULL DEFAULT 0;
