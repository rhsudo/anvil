-- G7: each PR's latest guide (one pi call's sections, validated), with what was left out and which sections the reader
-- marked reviewed. Regenerate replaces it; a guide whose head moved is still shown, marked stale.
CREATE TABLE guides (
  pr TEXT PRIMARY KEY,
  head_sha TEXT NOT NULL,
  written_ms INTEGER NOT NULL,
  guide TEXT NOT NULL,
  reviewed TEXT NOT NULL DEFAULT '[]'
);
