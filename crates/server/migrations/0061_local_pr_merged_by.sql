-- Who merged a Local PR (MergedBy's as_str): 'reader', or 'contact' (the point of contact, with "merges PRs" on,
-- standing in for the reader's approval). Empty while it isn't merged.
ALTER TABLE local_prs ADD COLUMN merged_by TEXT NOT NULL DEFAULT '';
