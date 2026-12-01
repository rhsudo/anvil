-- G2a: the review queue. Rows are per account (lowercased login); JSON columns hold anvil-core serde types.

-- The last full read of each PR and its status, so a restart does not re-read every PR.
CREATE TABLE pr_cache (
  account TEXT NOT NULL,
  url TEXT NOT NULL,
  member TEXT NOT NULL,
  signals TEXT,
  PRIMARY KEY (account, url)
);

-- Starred and muted PRs keep the whole member, so a closed PR stays listed and unmuting needs no network call.
CREATE TABLE starred_prs (
  account TEXT NOT NULL,
  url TEXT NOT NULL,
  member TEXT NOT NULL,
  starred_at TEXT NOT NULL,
  PRIMARY KEY (account, url)
);

CREATE TABLE muted_prs (
  account TEXT NOT NULL,
  url TEXT NOT NULL,
  member TEXT NOT NULL,
  muted_at TEXT NOT NULL,
  PRIMARY KEY (account, url)
);

CREATE TABLE snoozed_prs (
  account TEXT NOT NULL,
  url TEXT NOT NULL,
  entry TEXT NOT NULL,
  PRIMARY KEY (account, url)
);

-- Why a PR came back from a snooze, shown until it is read.
CREATE TABLE snooze_backs (
  account TEXT NOT NULL,
  url TEXT NOT NULL,
  back TEXT NOT NULL,
  PRIMARY KEY (account, url)
);

-- The donor's QueueViewsState: saved views, the active view and the unsaved queue draft.
CREATE TABLE saved_views (
  account TEXT PRIMARY KEY,
  state TEXT NOT NULL
);
