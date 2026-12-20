-- A review session that stopped without recording, after two nudges: failed_ms is set and failure names the cause
-- (ReviewFailure, parsed once on read). NULL failure means none.
ALTER TABLE review_sessions ADD COLUMN failed_ms INTEGER;
ALTER TABLE review_sessions ADD COLUMN failure TEXT;
