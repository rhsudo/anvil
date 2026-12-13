-- An itsaplan issue's lane (its initiative: id and title, 0 and empty when none) and priority (urgent, high, medium,
-- low or empty), as Anvil set or last read them; `rev` is its `issue:<id>` marker when last read, so a change made on
-- itsaplan is read back.
ALTER TABLE itsaplan_issues ADD COLUMN lane_id INTEGER NOT NULL DEFAULT 0;
ALTER TABLE itsaplan_issues ADD COLUMN lane TEXT NOT NULL DEFAULT '';
ALTER TABLE itsaplan_issues ADD COLUMN priority TEXT NOT NULL DEFAULT '';
ALTER TABLE itsaplan_issues ADD COLUMN rev TEXT;
