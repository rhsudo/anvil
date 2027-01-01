-- When the reader marked a milestone complete; NULL while it isn't. A completed one has no place in the order, and never
-- holds an open or in-progress issue (the issues actor keeps that rule).
ALTER TABLE milestones ADD COLUMN completed_ms INTEGER;
