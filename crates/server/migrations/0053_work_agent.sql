-- An issue's named agent (its page's Agent pick): a copy of a pool agent's CLI and model, kept as picked so later pool
-- edits don't change it. Empty: none named, the pool's turn picks.
ALTER TABLE work_queue ADD COLUMN agent_kind TEXT NOT NULL DEFAULT '' CHECK (agent_kind IN ('', 'claude', 'pi'));
ALTER TABLE work_queue ADD COLUMN agent_model TEXT NOT NULL DEFAULT '';
