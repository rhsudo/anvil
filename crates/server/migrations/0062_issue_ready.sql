-- The reader's mark that an issue is ready for work: only a ready issue can be queued. Every issue starts not ready.
ALTER TABLE issues ADD COLUMN ready INTEGER NOT NULL DEFAULT 0;
