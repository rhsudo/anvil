-- G7b: each PR's latest briefing (by URL), written only when the user asks. `key` is what it was written from (head,
-- title, description): a different key shows it as out of date. The daily briefing is the settings key
-- `daily_briefing`.
CREATE TABLE briefings (
  url TEXT PRIMARY KEY,
  key TEXT NOT NULL,
  status TEXT NOT NULL, -- ready | failed
  body TEXT NOT NULL DEFAULT '{}',
  error TEXT NOT NULL DEFAULT '',
  model TEXT NOT NULL DEFAULT '',
  updated_ms INTEGER NOT NULL
);
