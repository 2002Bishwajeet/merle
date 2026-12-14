-- Settings (#26): one row per value, and what agents may see per account and per mailbox.
CREATE TABLE settings (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;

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
