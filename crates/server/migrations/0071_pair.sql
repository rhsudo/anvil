-- Pair's per-repository conversations and FTS5 archive, owned by the PairActor.
-- `repo` is the repository's main checkout path (worktrees share it).
CREATE TABLE pair_turns (
  id TEXT PRIMARY KEY,
  repo TEXT NOT NULL,
  role TEXT NOT NULL,
  text TEXT NOT NULL,
  attachments TEXT NOT NULL DEFAULT '[]',
  sources TEXT NOT NULL DEFAULT '[]',
  links TEXT NOT NULL DEFAULT '[]',
  unsourced INTEGER NOT NULL DEFAULT 0,
  state TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE INDEX pair_turns_repo_time ON pair_turns (repo, created_ms, id);
-- Searchable turn text for the archive. Joins pair_turns by its implicit rowid for repository and turn id.
CREATE VIRTUAL TABLE pair_turns_fts USING fts5(
  text,
  content='pair_turns',
  content_rowid='rowid',
  tokenize='porter unicode61'
);
CREATE TRIGGER pair_turns_ai AFTER INSERT ON pair_turns BEGIN
  INSERT INTO pair_turns_fts(rowid, text) VALUES (new.rowid, new.text);
END;
CREATE TRIGGER pair_turns_ad AFTER DELETE ON pair_turns BEGIN
  INSERT INTO pair_turns_fts(pair_turns_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
END;
CREATE TRIGGER pair_turns_au AFTER UPDATE OF text ON pair_turns BEGIN
  INSERT INTO pair_turns_fts(pair_turns_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
  INSERT INTO pair_turns_fts(rowid, text) VALUES (new.rowid, new.text);
END;
