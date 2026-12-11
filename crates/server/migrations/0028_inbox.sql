-- The inbox (goals/sessions-message-each-other-through-anvi): threads per repository where the reader and agent
-- sessions write and tag running sessions. Every change is also an event in the ledger (subject `thread`).
CREATE TABLE inbox_threads (
  id TEXT PRIMARY KEY,
  repo TEXT NOT NULL,             -- the repository's main checkout folder
  subject TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);

CREATE TABLE inbox_messages (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL,
  at_ms INTEGER NOT NULL,
  author TEXT NOT NULL,           -- reader | session
  author_session TEXT NOT NULL,   -- '' for the reader
  author_name TEXT NOT NULL,      -- the session's name when it wrote; '' for the reader
  body TEXT NOT NULL,
  questions_json TEXT NOT NULL,   -- [{id, prompt, options: [{id, label}], multiple}]
  answers_json TEXT NOT NULL,     -- {question id: [option ids]}
  held INTEGER NOT NULL           -- 0 never held; 1 past the agent-to-agent cap; 2 released by the reader
);
CREATE INDEX inbox_messages_thread ON inbox_messages (thread_id, at_ms);

CREATE TABLE inbox_tags (
  message_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  session_name TEXT NOT NULL,
  delivered_ms INTEGER,           -- NULL until the session is given the message
  PRIMARY KEY (message_id, session_id)
);
CREATE INDEX inbox_tags_session ON inbox_tags (session_id, delivered_ms);
