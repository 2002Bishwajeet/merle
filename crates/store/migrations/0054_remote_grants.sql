-- Grants the owner gives an agent over OAuth (docs/SECURITY-SERVER.md, AUTH-5 to AUTH-9), which have a client. A
-- local token has none of these columns. A remote grant has no HMAC in `token`: those of its codes and tokens are in
-- agent_tokens. `accounts` are ids with a space between them, and each new refresh token moves `expires_at` on.
ALTER TABLE agent_grants ADD COLUMN client_id TEXT;
ALTER TABLE agent_grants ADD COLUMN resource TEXT;
ALTER TABLE agent_grants ADD COLUMN accounts TEXT;
ALTER TABLE agent_grants ADD COLUMN expires_at INTEGER;

-- The authorization code and the tokens of remote grants, by their HMAC-SHA256. A code and a refresh token are kept
-- once they are replaced, so that a second use is noticed.
CREATE TABLE agent_tokens (
    id           INTEGER PRIMARY KEY,
    hash         BLOB NOT NULL UNIQUE,
    grant_id     INTEGER NOT NULL REFERENCES agent_grants (id),
    kind         TEXT NOT NULL CHECK (kind IN ('code', 'access', 'refresh')),
    -- NULL for a refresh token, which lasts as long as its grant.
    expires_at   INTEGER,
    replaced_at  INTEGER,
    -- What a code is bound to besides its grant: where it was sent, and the PKCE challenge.
    redirect_uri TEXT,
    challenge    TEXT
);
CREATE INDEX agent_tokens_by_grant ON agent_tokens (grant_id);

-- The owner's passkeys (AUTH-10). `public_key` is an uncompressed P-256 point. The id of a removed one is never given
-- to another, for the log that names it.
CREATE TABLE passkeys (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    credential   BLOB NOT NULL UNIQUE,
    public_key   BLOB NOT NULL,
    sign_count   INTEGER NOT NULL,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER
);

-- The HMAC-SHA256 of the code that lets a passkey be added, at most one.
CREATE TABLE passkey_code (
    hash       BLOB PRIMARY KEY,
    expires_at INTEGER NOT NULL
) WITHOUT ROWID;
