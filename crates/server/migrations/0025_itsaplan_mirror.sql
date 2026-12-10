-- A goal run on an itsaplan issue mirrors its progress there (goal itsaplan integration, group 3).

-- The writes still to make, in order per goal. Sent ones are kept, with sent_ms, as the record.
CREATE TABLE itsaplan_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    goal_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload TEXT NOT NULL DEFAULT '{}',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_ms INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    created_ms INTEGER NOT NULL,
    sent_ms INTEGER
);
CREATE INDEX itsaplan_outbox_waiting ON itsaplan_outbox (goal_id, id) WHERE sent_ms IS NULL;

-- What a goal published, and its itsaplan issue as Anvil last saw it.
CREATE TABLE itsaplan_mirror (
    goal_id TEXT PRIMARY KEY,
    itsaplan_id INTEGER NOT NULL,
    itsaplan_key TEXT NOT NULL,
    project_ref TEXT,
    doc_id INTEGER,
    doc_version INTEGER,
    -- The facts and plan as published; corrections are added under them.
    doc_base TEXT,
    -- A teammate changed the doc, so a correction did not overwrite it.
    conflict INTEGER NOT NULL DEFAULT 0,
    rev TEXT,
    seen TEXT,
    -- What teammates changed on the issue: a JSON array of lines.
    changed TEXT NOT NULL DEFAULT '[]'
);

-- Ids itsaplan gave the mirror's writes, for the writes after them: group:2, checklist:2, step:2.3.
CREATE TABLE itsaplan_mirror_refs (
    goal_id TEXT NOT NULL,
    ref TEXT NOT NULL,
    itsaplan_id INTEGER NOT NULL,
    PRIMARY KEY (goal_id, ref)
);
