-- Which accounts the user agreed agents may see (#744). The ones agents see when this runs keep their
-- access and are not asked about.
ALTER TABLE agent_accounts ADD COLUMN agreed INTEGER NOT NULL DEFAULT 0;
INSERT INTO agent_accounts (account_id, hidden, decrypt, agreed)
    SELECT id, 0, 0, 1 FROM accounts
    WHERE EXISTS (SELECT 1 FROM settings WHERE name = 'agents' AND value = '1')
    ON CONFLICT (account_id) DO UPDATE SET agreed = NOT hidden;
