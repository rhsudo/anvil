-- G4b: Viewed marks. A row is a tick: `file:<content key>` for a file, `symbol:["<content key>","<id>"]` for a symbol.
-- Content keys hash the file's change, so a new head that leaves a file alone keeps its marks.
CREATE TABLE viewed (
  account TEXT NOT NULL,
  pr_url TEXT NOT NULL,
  key TEXT NOT NULL,
  viewed_at INTEGER NOT NULL,
  PRIMARY KEY (account, pr_url, key)
);
