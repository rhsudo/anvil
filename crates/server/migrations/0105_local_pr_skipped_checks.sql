-- What the reader merged a Local PR past ("Merge anyway"): the checks gate's words, then the reader's reason, as the
-- markdown its Summary shows. Empty when the checks had passed, or it isn't merged.
ALTER TABLE local_prs ADD COLUMN skipped_checks TEXT NOT NULL DEFAULT '';
