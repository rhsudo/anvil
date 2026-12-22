-- What changed on a goal's pull request that its work session, or the point of contact in its place, is still to be told:
-- stored with the event that found it, and gone once told, so a restart or a contact that ends loses none.
CREATE TABLE notify_handoffs (
  id INTEGER PRIMARY KEY,
  session_id TEXT NOT NULL,  -- the goal's work session
  repo TEXT NOT NULL,        -- the goal's repository, whose point of contact may be told instead
  said TEXT NOT NULL,        -- all of it, for the contact
  wakes TEXT NOT NULL        -- what the session itself must act on; '' for none
);
