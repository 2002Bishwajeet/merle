-- Account passwords and OAuth refresh tokens of a server, which has no OS keyring (ADR-0009): one row per login, as
-- `password_login` names it. `sealed` is a 24-byte nonce, then the secret under the root key (XChaCha20-Poly1305).
-- The desktop keeps them in the OS keyring, so its table stays empty.
CREATE TABLE credentials (
    login  TEXT PRIMARY KEY,
    sealed BLOB NOT NULL
) WITHOUT ROWID;
