-- "I merge this one" (goals/overnight-work): the reader merges this queued item's PR, never the point of contact.
ALTER TABLE work_queue ADD COLUMN reader_merges INTEGER NOT NULL DEFAULT 0;
