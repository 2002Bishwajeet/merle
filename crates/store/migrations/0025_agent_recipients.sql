-- The recipient allowlist (ADR-0008): the only addresses agents may draft or send to, lowercased.
-- Empty until the user adds one in the app.
CREATE TABLE agent_recipients (address TEXT PRIMARY KEY) WITHOUT ROWID;
