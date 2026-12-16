-- A repository's work queue control (the Work queue page's Start, Stop and Stop after the current goal), keyed by
-- `work_queue.cwd`. No row: stopped, so every queue is stopped after this upgrade until the reader presses Start.
CREATE TABLE work_control (
  cwd TEXT PRIMARY KEY,
  state TEXT NOT NULL CHECK (state IN ('started', 'stopped', 'stopping'))
);
