-- What each agent call touched, so the activity view can link a call to its draft or send, and
-- the MCP client that made it, as it named itself in `initialize`.
ALTER TABLE agent_log ADD COLUMN client TEXT;
ALTER TABLE agent_log ADD COLUMN account_id INTEGER;
ALTER TABLE agent_log ADD COLUMN draft INTEGER;
ALTER TABLE agent_log ADD COLUMN message_id TEXT;
ALTER TABLE agent_log ADD COLUMN send_id INTEGER;
CREATE INDEX agent_log_by_at ON agent_log (at);

-- Drafts an agent wrote, which it may revise or discard until the user edits them. Their ids
-- start at 2^40, above the app's own (store/src/agent_log.rs, AGENT_DRAFTS).
CREATE TABLE agent_drafts (
    draft INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    client TEXT NOT NULL,
    message_id TEXT NOT NULL
);
CREATE INDEX agent_drafts_by_account ON agent_drafts (account_id);
CREATE INDEX agent_drafts_by_message_id ON agent_drafts (message_id);

-- Mail an agent asked to send: a draft waiting for the user's approval in the app, then what the
-- user decided. Pending and approved ones count against the agents' send limits.
CREATE TABLE agent_sends (
    id INTEGER PRIMARY KEY,
    draft INTEGER NOT NULL,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    client TEXT NOT NULL,
    asked_at INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending'
);
CREATE INDEX agent_sends_by_asked_at ON agent_sends (asked_at);
CREATE INDEX agent_sends_by_account ON agent_sends (account_id);
