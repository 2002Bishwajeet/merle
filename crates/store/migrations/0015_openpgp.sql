-- OpenPGP in the app (#52). Contacts' public keys, one per address (lower-cased), as binary
-- transferable public keys: imported by the user (`autocrypt_at` NULL), or offered by the
-- Autocrypt header of mail from the address sent at `autocrypt_at` (Unix seconds).
CREATE TABLE public_keys (
    address TEXT PRIMARY KEY,
    key BLOB NOT NULL,
    autocrypt_at INTEGER
) WITHOUT ROWID;

-- Whether a draft goes out encrypted and signed.
ALTER TABLE drafts ADD COLUMN encrypt INTEGER NOT NULL DEFAULT 0;
ALTER TABLE drafts ADD COLUMN sign INTEGER NOT NULL DEFAULT 0;
