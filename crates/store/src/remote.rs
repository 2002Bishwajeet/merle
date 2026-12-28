//! The grants of remote agents: the codes and tokens the server's own authorization server gives out for them
//! (docs/SECURITY-SERVER.md, AUTH-5 to AUTH-9).

use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use engine::{AccountId, Secret};
use rusqlite::{Connection, OptionalExtension, Row, params};
use sha2::{Digest as _, Sha256};

use crate::grants::{GRANT, LIVE, grant, new_secret};
use crate::messages::unix_seconds;
use crate::passkeys::is_passkey;
use crate::{AgentGrant, GrantName, Result, Store, TokenKey};

const CODE: &str = "merle_code_";
const ACCESS_TOKEN: &str = "merle_access_";
const REFRESH_TOKEN: &str = "merle_refresh_";

const CODE_LASTS: u64 = 60;
const ACCESS_LASTS: u64 = 60 * 60;
const IDLE_LASTS: u64 = 30 * 24 * 60 * 60;
const GRANT_LASTS: u64 = 90 * 24 * 60 * 60;
/// How soon after it is replaced a refresh token may come again, when the answer to its first use was lost.
const RETRY_WITHIN: u64 = 60;
/// Codes and refresh tokens remembered for one grant, which ends when it needs more: a forgotten one could come back
/// unnoticed. One that is refreshed every hour never has as many.
const REMEMBERED_PER_GRANT: u32 = 4000;

/// What the owner agreed to for a remote agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreement {
    /// The id of the passkey the owner signed in with.
    pub passkey: u64,
    pub label: String,
    pub scopes: Vec<String>,
    pub accounts: Vec<AccountId>,
    pub client_id: String,
    /// The address of the MCP endpoint the tokens are for.
    pub resource: String,
    pub redirect_uri: String,
    /// The SHA-256 of the client's PKCE verifier, in base64url.
    pub challenge: String,
}

/// What a client shows to get tokens for its code.
#[derive(Clone, Copy)]
pub struct CodeTrade<'a> {
    pub code: &'a str,
    pub client_id: &'a str,
    pub resource: &'a str,
    pub redirect_uri: &'a str,
    pub verifier: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Tokens {
    pub grant: GrantName,
    pub scopes: String,
    pub access: Secret,
    pub refresh: Secret,
    /// How long the access token lasts.
    pub lasts: Duration,
}

/// The answer to a code or a refresh token.
#[derive(Debug, PartialEq, Eq)]
pub enum Traded {
    Tokens(Tokens),
    Refused,
    /// It was used before, so somebody else may have it. Its grant is revoked now.
    Revoked(GrantName),
    /// Its grant was refreshed more often than can be remembered, and is revoked now.
    TooOften(GrantName),
}

/// A code or token that is kept, and what of its grant decides about it.
struct Kept {
    id: u64,
    expires_at: Option<u64>,
    replaced_at: Option<u64>,
    redirect_uri: Option<String>,
    challenge: Option<String>,
    grant: GrantName,
    scopes: String,
    created_at: u64,
    client_id: String,
    resource: String,
}

impl Kept {
    /// The `kind` of token whose HMAC is `hash`, unless its grant ended by `now`.
    fn of(conn: &Connection, hash: &[u8], kind: &str, now: u64) -> Result<Option<Kept>> {
        let read = |row: &Row| {
            Ok(Kept {
                id: row.get(0)?,
                expires_at: row.get(1)?,
                replaced_at: row.get(2)?,
                redirect_uri: row.get(3)?,
                challenge: row.get(4)?,
                grant: GrantName {
                    id: row.get(5)?,
                    label: row.get(6)?,
                },
                scopes: row.get(7)?,
                created_at: row.get(8)?,
                client_id: row.get(9)?,
                resource: row.get(10)?,
            })
        };
        Ok(conn
            .query_row(
                &format!(
                    "SELECT t.id, t.expires_at, t.replaced_at, t.redirect_uri, t.challenge, g.id, g.label,
                     g.scopes, g.created_at, g.client_id, g.resource
                     FROM agent_tokens t JOIN agent_grants g ON g.id = t.grant_id
                     WHERE {LIVE} AND t.hash = ?2 AND t.kind = ?3"
                ),
                params![now, hash, kind],
                read,
            )
            .optional()?)
    }
}

fn keep(conn: &Connection, hash: &[u8], grant: u64, kind: &str, expires_at: Option<u64>) -> Result<()> {
    conn.execute(
        "INSERT INTO agent_tokens (hash, grant_id, kind, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![hash, grant, kind, expires_at],
    )?;
    Ok(())
}

fn revoke(conn: &Connection, grant: u64, now: u64) -> Result<()> {
    conn.execute(
        "UPDATE agent_grants SET revoked_at = ?2 WHERE id = ?1",
        params![grant, now],
    )?;
    Ok(())
}

/// The next access and refresh token of the grant of `used`, which they replace.
fn renew(conn: &Connection, used: Kept, key: &TokenKey, now: u64) -> Result<Traded> {
    let grant = used.grant.id;
    let remembered: u32 = conn.query_row(
        "SELECT count(*) FROM agent_tokens WHERE grant_id = ?1 AND kind != 'access'",
        [grant],
        |row| row.get(0),
    )?;
    if remembered >= REMEMBERED_PER_GRANT {
        revoke(conn, grant, now)?;
        return Ok(Traded::TooOften(used.grant));
    }
    let ends = (now + IDLE_LASTS).min(used.created_at + GRANT_LASTS);
    let lasts = ACCESS_LASTS.min(ends - now);
    let (access, refresh) = (new_secret(ACCESS_TOKEN)?, new_secret(REFRESH_TOKEN)?);
    conn.execute(
        "UPDATE agent_tokens SET replaced_at = ?2 WHERE id = ?1",
        params![used.id, now],
    )?;
    conn.execute(
        "UPDATE agent_grants SET expires_at = ?2 WHERE id = ?1",
        params![grant, ends],
    )?;
    keep(
        conn,
        &key.hash(access.expose())?,
        grant,
        "access",
        Some(now + lasts),
    )?;
    keep(conn, &key.hash(refresh.expose())?, grant, "refresh", None)?;
    conn.execute(
        "DELETE FROM agent_tokens WHERE grant_id = ?1 AND kind = 'access' AND expires_at <= ?2",
        params![grant, now],
    )?;
    Ok(Traded::Tokens(Tokens {
        grant: used.grant,
        scopes: used.scopes,
        access,
        refresh,
        lasts: Duration::from_secs(lasts),
    }))
}

impl Store {
    /// Makes the grant the owner agreed to, unless their passkey was removed, and returns its id and the code its
    /// client trades for tokens. A grant whose code is not traded within a minute expires.
    pub fn agree(
        &mut self,
        agreement: &Agreement,
        key: &TokenKey,
        now: SystemTime,
    ) -> Result<Option<(u64, Secret)>> {
        let now = unix_seconds(now);
        let code = new_secret(CODE)?;
        let accounts: Vec<String> = agreement.accounts.iter().map(|id| id.0.to_string()).collect();
        let tx = self.write()?;
        if !is_passkey(&tx, agreement.passkey)? {
            return Ok(None);
        }
        tx.execute(
            "DELETE FROM agent_tokens WHERE grant_id IN
             (SELECT id FROM agent_grants WHERE revoked_at IS NOT NULL OR expires_at <= ?1)",
            [now],
        )?;
        tx.execute(
            "INSERT INTO agent_grants (label, scopes, token, created_at, client_id, resource, accounts, expires_at)
             VALUES (?1, ?2, x'', ?3, ?4, ?5, ?6, ?7)",
            params![
                agreement.label,
                agreement.scopes.join(" "),
                now,
                agreement.client_id,
                agreement.resource,
                accounts.join(" "),
                now + CODE_LASTS,
            ],
        )?;
        let id = tx.last_insert_rowid().cast_unsigned();
        tx.execute(
            "INSERT INTO agent_tokens (hash, grant_id, kind, expires_at, redirect_uri, challenge)
             VALUES (?1, ?2, 'code', ?3, ?4, ?5)",
            params![
                key.hash(code.expose())?,
                id,
                now + CODE_LASTS,
                agreement.redirect_uri,
                agreement.challenge,
            ],
        )?;
        tx.commit()?;
        Ok(Some((id, code)))
    }

    /// Gives the client of a code its first tokens. A code that comes a second time revokes its grant.
    pub fn trade_code(&mut self, trade: &CodeTrade, key: &TokenKey, now: SystemTime) -> Result<Traded> {
        let now = unix_seconds(now);
        let tx = self.write()?;
        let Some(code) = Kept::of(&tx, &key.hash(trade.code)?, "code", now)? else {
            return Ok(Traded::Refused);
        };
        if code.replaced_at.is_some() {
            revoke(&tx, code.grant.id, now)?;
            tx.commit()?;
            return Ok(Traded::Revoked(code.grant));
        }
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(trade.verifier));
        let as_agreed = code.expires_at.is_some_and(|at| at > now)
            && code.client_id == trade.client_id
            && code.resource == trade.resource
            && code.redirect_uri.as_deref() == Some(trade.redirect_uri)
            && code.challenge == Some(challenge);
        if !as_agreed {
            return Ok(Traded::Refused);
        }
        let traded = renew(&tx, code, key, now)?;
        tx.commit()?;
        Ok(traded)
    }

    /// Replaces the refresh token `token`. An old one revokes its grant, unless it is the one just replaced.
    pub fn refresh(
        &mut self,
        token: &str,
        client_id: &str,
        resource: &str,
        key: &TokenKey,
        now: SystemTime,
    ) -> Result<Traded> {
        let now = unix_seconds(now);
        let tx = self.write()?;
        let Some(used) = Kept::of(&tx, &key.hash(token)?, "refresh", now)? else {
            return Ok(Traded::Refused);
        };
        if let Some(replaced_at) = used.replaced_at {
            let replaced_since: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM agent_tokens WHERE grant_id = ?1 AND kind = 'refresh'
                 AND replaced_at IS NOT NULL AND id > ?2)",
                params![used.grant.id, used.id],
                |row| row.get(0),
            )?;
            if !replaced_since && now <= replaced_at + RETRY_WITHIN {
                return Ok(Traded::Refused);
            }
            revoke(&tx, used.grant.id, now)?;
            tx.commit()?;
            return Ok(Traded::Revoked(used.grant));
        }
        if used.client_id != client_id || used.resource != resource {
            return Ok(Traded::Refused);
        }
        let traded = renew(&tx, used, key, now)?;
        tx.commit()?;
        Ok(traded)
    }

    /// The grant of the access token `token`, while both last and if it was given for `resource`.
    pub fn remote_grant_of(
        &self,
        token: &str,
        resource: &str,
        key: &TokenKey,
        now: SystemTime,
    ) -> Result<Option<AgentGrant>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {GRANT} FROM agent_tokens t JOIN agent_grants g ON g.id = t.grant_id
                 WHERE {LIVE} AND t.expires_at > ?1 AND t.hash = ?2 AND t.kind = 'access' AND g.resource = ?3"
            ))?
            .query_row(params![unix_seconds(now), key.hash(token)?, resource], grant)
            .optional()?)
    }

    /// Revokes the grant of `token`, which its client `client_id` gives back, and names it.
    pub fn end_grant_of(
        &mut self,
        token: &str,
        client_id: &str,
        key: &TokenKey,
        now: SystemTime,
    ) -> Result<Option<GrantName>> {
        let now = unix_seconds(now);
        let tx = self.write()?;
        let hash = key.hash(token)?;
        let kept = match Kept::of(&tx, &hash, "refresh", now)? {
            None => Kept::of(&tx, &hash, "access", now)?,
            refresh => refresh,
        };
        let Some(kept) = kept.filter(|kept| kept.client_id == client_id) else {
            return Ok(None);
        };
        revoke(&tx, kept.grant.id, now)?;
        tx.commit()?;
        Ok(Some(kept.grant))
    }
}
