-- Whether the private `key` in a row is sealed under a server's root key (ADR-0009): a 24-byte nonce, then the key
-- (XChaCha20-Poly1305). A server seals what is kept unsealed when it opens the store, since only it has the root key.
-- The desktop has none, and the encryption of the store protects its keys.
ALTER TABLE secret_keys ADD COLUMN sealed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE smime_identities ADD COLUMN sealed INTEGER NOT NULL DEFAULT 0;
