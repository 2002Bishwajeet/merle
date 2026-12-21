-- Where each account submits mail (#256). Accounts kept only their IMAP server before, and sent
-- to the SMTP server named like it: imap.x submits to smtp.x, over implicit TLS on port 465.
ALTER TABLE accounts ADD COLUMN smtp_host TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN smtp_port INTEGER NOT NULL DEFAULT 465;
ALTER TABLE accounts ADD COLUMN smtp_tls TEXT NOT NULL DEFAULT 'implicit';
ALTER TABLE accounts ADD COLUMN smtp_username TEXT NOT NULL DEFAULT '';
UPDATE accounts SET
    smtp_host = CASE WHEN substr(host, 1, 5) = 'imap.' THEN 'smtp.' || substr(host, 6) ELSE host END,
    smtp_username = username;
