-- Notifications to a signed-in browser (RFC 8030, 8291, 8292). Owned by the push server.
-- A sign-in's id: what others may know it by, never its cookie or the cookie's hash. Owned by the access server.
ALTER TABLE sign_ins ADD COLUMN id TEXT NOT NULL DEFAULT '';
UPDATE sign_ins SET id = lower(hex(randomblob(16)));
-- One row: the key every message is signed with (PKCS #8), made when the first browser asks.
CREATE TABLE push_key (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    pkcs8 BLOB NOT NULL
);
-- A browser with notifications on. sign_in: its sign-in's id. endpoint: where its push service takes messages.
-- p256dh, auth: the browser's keys. waits, checks, goals: what it is told of.
CREATE TABLE push_browsers (
    sign_in TEXT PRIMARY KEY,
    endpoint TEXT NOT NULL,
    p256dh BLOB NOT NULL,
    auth BLOB NOT NULL,
    waits BOOLEAN NOT NULL,
    checks BOOLEAN NOT NULL,
    goals BOOLEAN NOT NULL
);
-- What a browser is never told of again. words: as sent, empty when it wasn't. seen_ms: when it last was there, up to
-- a day behind.
CREATE TABLE push_sent (
    sign_in TEXT NOT NULL REFERENCES push_browsers (sign_in) ON DELETE CASCADE,
    item TEXT NOT NULL,
    words TEXT NOT NULL,
    seen_ms INTEGER NOT NULL,
    PRIMARY KEY (sign_in, item)
);
