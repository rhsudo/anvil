-- New issue's type, chosen on the form (bug | work | idea; '' for any other session): the session's first words
-- carry it, and its issue is created with it.
ALTER TABLE terminals ADD issue_type TEXT NOT NULL DEFAULT '';
