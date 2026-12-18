-- A lane's goal statement (markdown) and when the reader archived it (NULL while it shows). Both are the issues
-- actor's, like the rest of `lanes`. `position` is left as kept: the reader's order.
ALTER TABLE lanes ADD COLUMN goal TEXT NOT NULL DEFAULT '';
ALTER TABLE lanes ADD COLUMN archived_ms INTEGER;
