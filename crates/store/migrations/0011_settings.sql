-- Settings (#26): values go in `settings` (0010); this adds what agents may see per account and
-- per mailbox.

CREATE TABLE agent_accounts (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    hidden INTEGER NOT NULL,
    decrypt INTEGER NOT NULL
);

CREATE TABLE agent_mailboxes (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    mailbox TEXT NOT NULL,
    visible INTEGER NOT NULL,
    PRIMARY KEY (account_id, mailbox)
) WITHOUT ROWID;

-- OpenPGP secret keys, without a passphrase: the database is encrypted (SPEC §3.6).
CREATE TABLE secret_keys (fingerprint TEXT PRIMARY KEY, key BLOB NOT NULL);
