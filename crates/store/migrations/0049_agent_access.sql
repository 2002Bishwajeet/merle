-- How far agents may go with each account (#668): 'read', 'draft' or 'send' (engine::AgentAccess::key),
-- and nothing without a row. It replaces the hidden mark, whose missing row meant visible, and the one
-- switch for sending. Each account gets the narrower of what both allowed: hidden, or agents off, is
-- nothing; without anyone on the allowlist no draft could be written, so that is read.
ALTER TABLE agent_accounts ADD COLUMN access TEXT NOT NULL DEFAULT 'nothing';
INSERT OR IGNORE INTO agent_accounts (account_id, hidden, decrypt) SELECT id, FALSE, FALSE FROM accounts;
UPDATE agent_accounts SET access = CASE
    WHEN NOT EXISTS (SELECT 1 FROM agent_recipients) THEN 'read'
    WHEN EXISTS (SELECT 1 FROM settings WHERE name = 'agents_send' AND value = '1') THEN 'send'
    ELSE 'draft'
END
WHERE NOT hidden AND EXISTS (SELECT 1 FROM settings WHERE name = 'agents' AND value = '1');

-- An account at nothing keeps only what narrows it, so a later level revives nothing.
DELETE FROM agent_accounts WHERE access = 'nothing';
DELETE FROM agent_tools WHERE account_id NOT IN (SELECT account_id FROM agent_accounts);
DELETE FROM agent_mailboxes WHERE visible AND account_id NOT IN (SELECT account_id FROM agent_accounts);

-- An older build opens this store too, and must find agents off: the switch gets a new name, and
-- reading the accounts fails there without the hidden column.
ALTER TABLE agent_accounts DROP COLUMN hidden;
UPDATE settings SET name = 'agents_enabled' WHERE name = 'agents';
DELETE FROM settings WHERE name = 'agents_send';
