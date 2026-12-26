-- Browser access through Tailscale. Owned by the access server. access.state gains 'tailscale'.
-- The port VS Code's previews are served on, picked once and kept, so a Tailscale entry can point at it.
ALTER TABLE access ADD COLUMN webview_port INTEGER;
-- What Anvil added to Tailscale, or was about to when it stopped. what: anvil | previews.
CREATE TABLE tailscale_entries (
    what TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    port INTEGER NOT NULL,
    target TEXT NOT NULL
);
