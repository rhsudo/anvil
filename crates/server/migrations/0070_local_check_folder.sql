-- Local checks on a folder's working tree (Local changes' Checks tab): owned by the LocalChecks actor.
-- A Local PR's run keeps both empty; a folder's run has number 0.
ALTER TABLE local_check_runs ADD COLUMN folder TEXT NOT NULL DEFAULT '';  -- the worktree's top level
ALTER TABLE local_check_runs ADD COLUMN tree TEXT NOT NULL DEFAULT '';    -- the snapshot's tree
CREATE INDEX local_check_runs_folder ON local_check_runs (repo_path, folder);
