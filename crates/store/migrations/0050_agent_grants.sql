-- What lets an agent use the server's MCP endpoint (docs/SECURITY-SERVER.md, AUTH-8 and AUTH-9). A grant is who the
-- agent is, so its id is never given to another one, and its row stays when it is revoked, for the logs that name it.
-- `token` is the HMAC-SHA256 of its token, and `scopes` are names with a space between them.
CREATE TABLE agent_grants (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    label        TEXT NOT NULL,
    scopes       TEXT NOT NULL,
    token        BLOB NOT NULL,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at   INTEGER
);

-- NULL for an agent without one, which is known by the name it gives itself, as over stdio.
ALTER TABLE agent_log ADD COLUMN grant_id INTEGER;
ALTER TABLE agent_drafts ADD COLUMN grant_id INTEGER;
ALTER TABLE agent_changes ADD COLUMN grant_id INTEGER;
CREATE INDEX agent_changes_by_grant ON agent_changes (grant_id, at);

ALTER TABLE client_log ADD COLUMN grant_id INTEGER;
-- How many requests the row stands for.
ALTER TABLE client_log ADD COLUMN count INTEGER NOT NULL DEFAULT 1;

-- Who failed to sign in lately, by address (REQ-5): `recent` are the times, in seconds, with a space between them.
CREATE TABLE auth_failures (
    source       TEXT PRIMARY KEY,
    recent       TEXT NOT NULL,
    last_at      INTEGER NOT NULL,
    locked_until INTEGER
) WITHOUT ROWID;
CREATE INDEX auth_failures_by_last_at ON auth_failures (last_at);
