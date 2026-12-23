-- The tools agents may change an account's mail with (#386), each off until the user switches it
-- on. `tool` is the MCP tool's name (engine::AgentTool::key).
CREATE TABLE agent_tools (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    tool TEXT NOT NULL,
    PRIMARY KEY (account_id, tool)
) WITHOUT ROWID;

-- Each change an agent made to mail, with the state of the messages before and after (JSON), so
-- `undo_action` can take it back and the limits count it per agent.
CREATE TABLE agent_changes (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    client TEXT NOT NULL,
    tool TEXT NOT NULL,
    before TEXT NOT NULL,
    after TEXT NOT NULL,
    undone_at INTEGER
);
CREATE INDEX agent_changes_by_client ON agent_changes (client, at);

-- The actions a change queued, one per mailbox, and how to take each back: `queued` is its outbox
-- row (0 for a POP3 account's, made locally), and `reverse` is 'queue' with the action to queue
-- once the replay claimed it, in the outbox's columns, 'nothing' or 'impossible'.
CREATE TABLE agent_change_actions (
    change_id INTEGER NOT NULL REFERENCES agent_changes (id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    queued INTEGER NOT NULL,
    reverse TEXT NOT NULL,
    action TEXT,
    mailbox TEXT,
    uid_validity INTEGER,
    uids TEXT,
    mode TEXT,
    flags INTEGER,
    keywords TEXT,
    target TEXT,
    message_ids TEXT
);
CREATE INDEX agent_change_actions_by_change ON agent_change_actions (change_id);
CREATE INDEX agent_change_actions_by_account ON agent_change_actions (account_id);
