-- G14: local repositories reviewed without Forgejo, and each worktree's chat.
CREATE TABLE local_repos (
    path TEXT PRIMARY KEY NOT NULL,
    added_ms INTEGER NOT NULL
);

CREATE TABLE local_chats (
    -- The worktree's top level.
    path TEXT PRIMARY KEY NOT NULL,
    chat_id TEXT NOT NULL,
    -- The review context the chat was last given (ReviewContext.key).
    context_key TEXT NOT NULL
);
