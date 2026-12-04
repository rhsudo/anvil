-- G8: a guide section's picture, kept with the guide (same key as guides.pr) until the guide is written again.
-- `picture` is the section's Picture message as proto3 JSON: {"ready": {...}} or {"omitted": "why"}.
CREATE TABLE guide_pictures (
  pr TEXT NOT NULL,
  section INTEGER NOT NULL,
  picture TEXT NOT NULL,
  PRIMARY KEY (pr, section)
);
