-- What the reader last read of each file, to compare it with now. A row is a Viewed mark on a whole file: the two
-- commits the change lay between, and a side's text only where it was uncommitted. The two newest rows of a file are
-- kept. Owned by the PR actor, as `viewed` is.
CREATE TABLE file_reads (
  account TEXT NOT NULL,
  pr_url TEXT NOT NULL,
  path TEXT NOT NULL,              -- empty: marked before this table existed, when a mark named no path
  key TEXT NOT NULL,               -- the content key of the file's mark in `viewed`
  read_at INTEGER NOT NULL,
  previous_path TEXT,
  status TEXT NOT NULL,            -- added | modified | deleted | renamed
  base_sha TEXT NOT NULL,
  head_sha TEXT NOT NULL,
  base_text TEXT,
  text TEXT,
  lost TEXT,                       -- why an uncommitted side's text was not kept (CantTell)
  PRIMARY KEY (account, pr_url, path, key)
);

-- The files a pull request had when the reader last read any of it: one that is not listed is new.
CREATE TABLE pr_files_read (
  account TEXT NOT NULL,
  pr_url TEXT NOT NULL,
  paths TEXT NOT NULL,             -- a JSON array
  PRIMARY KEY (account, pr_url)
);

INSERT INTO file_reads (account, pr_url, path, key, read_at, status, base_sha, head_sha, lost)
SELECT account, pr_url, '', substr(key, 6), viewed_at, 'modified', '', '', 'marked-before'
FROM viewed WHERE key LIKE 'file:%';
