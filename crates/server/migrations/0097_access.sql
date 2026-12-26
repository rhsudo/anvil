-- Browser access: who may use Anvil over HTTP. Owned by the access server.
-- One row. state: off | this_mac. password: its Argon2id hash, NULL until one is set. name: this Anvil's, NULL for the
-- Mac's own.
CREATE TABLE access (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL,
    password TEXT,
    name TEXT
);
INSERT INTO access (id, state) VALUES (1, 'off');
-- A signed-in browser. cookie: the SHA-256 of its cookie. used_at: Unix ms, written at most once an hour.
CREATE TABLE sign_ins (
    cookie TEXT PRIMARY KEY,
    used_at INTEGER NOT NULL
);
