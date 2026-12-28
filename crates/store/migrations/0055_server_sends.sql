-- On a server a send waits for the owner on Merle's own page (docs/SECURITY-SERVER.md, AGENT-4 and AGENT-5). NULL for
-- one that waits in the app. `source` is where the request came from, `digest` is of everything that will be sent
-- (crates/service/src/approval.rs), and an unanswered send counts as rejected from `expires_at` on.
ALTER TABLE agent_sends ADD COLUMN grant_id INTEGER REFERENCES agent_grants (id);
ALTER TABLE agent_sends ADD COLUMN source TEXT;
ALTER TABLE agent_sends ADD COLUMN digest BLOB;
ALTER TABLE agent_sends ADD COLUMN expires_at INTEGER;
CREATE INDEX agent_sends_by_draft ON agent_sends (draft);
CREATE INDEX agent_sends_by_grant ON agent_sends (grant_id);
