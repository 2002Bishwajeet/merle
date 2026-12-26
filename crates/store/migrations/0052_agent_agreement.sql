-- Which accounts the user has let agents see (#744), who are not asked about again. The ones agents
-- have a level for when this runs keep it and count as agreed.
ALTER TABLE agent_accounts ADD COLUMN agreed INTEGER NOT NULL DEFAULT 0;
UPDATE agent_accounts SET agreed = 1 WHERE access != 'nothing';
