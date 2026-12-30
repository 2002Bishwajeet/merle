-- Who mail is from (#173). One row for each message whose body or header is stored. `sender`: the only address
-- in its From, in lower case; '' for more or none. `status` with the d=, selector and algorithm of the
-- signature it comes from, once checked at `checked_at`. `signed_by`: the fingerprint of the key of its good
-- OpenPGP signature, '?' when it isn't by the key verified for the sender, '' when that key was replaced since.
-- `due`: 1 until it was first looked at, but for imported mail, which nobody looks at.
CREATE TABLE auth_results (
    message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    sender TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'unchecked',
    domain TEXT,
    selector TEXT,
    algorithm TEXT,
    checked_at INTEGER,
    signed_by TEXT,
    tier TEXT NOT NULL DEFAULT 'unauthenticated',
    due INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX auth_results_sender ON auth_results (sender);
CREATE INDEX auth_results_due ON auth_results (message_id) WHERE due;

-- `known`: how the user came to know them (engine::trust::KnownBy), 'removed' for one who isn't to become known
-- again by itself, or NULL. `dkim_domains`: the domains that signed their mail, with a space between.
ALTER TABLE contacts ADD COLUMN known TEXT;
ALTER TABLE contacts ADD COLUMN known_at INTEGER;
ALTER TABLE contacts ADD COLUMN dkim_domains TEXT NOT NULL DEFAULT '';
ALTER TABLE contacts ADD COLUMN pgp_fingerprint TEXT;
ALTER TABLE contacts ADD COLUMN first_authenticated INTEGER;
ALTER TABLE contacts ADD COLUMN last_authenticated INTEGER;
CREATE INDEX contacts_known ON contacts (known_at) WHERE known IS NOT NULL;

-- Whether an address is a mailing list's.
CREATE INDEX messages_by_list ON messages (list_id) WHERE list_id != '';

-- What an account trusts to check mail: the names of its own servers, with a space between, and the DNS.
-- `recheck`: its mail with a lower id that nobody could check is to be looked at again, as it trusts more now.
CREATE TABLE account_trust (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    trusted_authserv_ids TEXT NOT NULL DEFAULT '',
    lookups INTEGER NOT NULL DEFAULT 0,
    recheck INTEGER
);

-- The domains of senders a server's name was seen for, above the account's own hop.
CREATE TABLE authserv_ids_seen (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    authserv_id TEXT NOT NULL,
    domain TEXT NOT NULL,
    PRIMARY KEY (account_id, authserv_id, domain)
) WITHOUT ROWID;

-- The keys and policies domains publish in the DNS, as they were at `at`.
CREATE TABLE txt_records (name TEXT PRIMARY KEY, record TEXT NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
