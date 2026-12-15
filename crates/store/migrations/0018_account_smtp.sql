-- Where an account submits mail (#142, SPEC §3.1). Accounts saved before this took the server
-- named like their IMAP one, over implicit TLS on 465.
ALTER TABLE accounts ADD COLUMN smtp_host TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN smtp_port INTEGER NOT NULL DEFAULT 465;
ALTER TABLE accounts ADD COLUMN smtp_tls TEXT NOT NULL DEFAULT 'implicit';
UPDATE accounts SET smtp_host = CASE WHEN host LIKE 'imap.%' THEN 'smtp.' || substr(host, 6) ELSE host END;
