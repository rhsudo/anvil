-- The inbox reads the latest pull request events (action 'pr_event') on each publish: by action, newest first, so it
-- stops after the ones it shows instead of sorting every goal event.
CREATE INDEX events_action ON events (action, id);
