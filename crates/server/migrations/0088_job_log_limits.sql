-- Settings › Job logs now has a default limit. The settings form saved its empty fields as 0/0 with every other setting,
-- so a stored 0/0 is that old default, not a choice: removed, the new default applies. Any other value stays.
DELETE FROM settings
WHERE key = 'job_logs'
  AND json_extract(value, '$.maxAgeDays') = 0
  AND json_extract(value, '$.maxTotalMb') = 0;
