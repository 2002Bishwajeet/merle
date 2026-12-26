//! The grants that let agents use a server's MCP endpoint, and who failed to show one
//! (docs/SECURITY-SERVER.md, AUTH-8, AUTH-9, REQ-5 and REQ-8).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use engine::{AccountId, Secret};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rusqlite::{OptionalExtension, Row, ToSql, params};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::key::KEY_LEN;
use crate::messages::unix_seconds;
use crate::{Error, Key, Result, Store};

/// What a token for the local listener starts with.
const LOCAL_TOKEN: &str = "merle_local_";
/// What the root key's subkey for tokens is derived with (ADR-0009, section 6).
const TOKEN_KEY: &[u8] = b"merle agent-token hmac-sha256";

const MINUTE: Duration = Duration::from_secs(60);
const TEN_MINUTES: Duration = Duration::from_secs(10 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const FAILURES_PER_MINUTE: usize = 10;
const FAILURES_TO_LOCK: usize = 20;
const SOURCES_KEPT: u32 = 10_000;

/// The key that agents' tokens are hashed with.
pub struct TokenKey(Key);

impl TokenKey {
    pub const fn new(key: Key) -> TokenKey {
        TokenKey(key)
    }

    pub(crate) fn of_root(root: &Key) -> Result<TokenKey> {
        let mut key = Key::from_bytes([0; KEY_LEN]);
        Hkdf::<Sha256>::new(None, &root.0)
            .expand(TOKEN_KEY, &mut key.0)
            .map_err(|error| Error::Key(error.to_string()))?;
        Ok(TokenKey(key))
    }

    fn hmac(&self, token: &str) -> Result<Hmac<Sha256>> {
        let mut hmac =
            Hmac::<Sha256>::new_from_slice(&self.0.0).map_err(|error| Error::Key(error.to_string()))?;
        hmac.update(token.as_bytes());
        Ok(hmac)
    }

    /// What the store keeps of `token`.
    pub(crate) fn hash(&self, token: &str) -> Result<[u8; 32]> {
        Ok(self.hmac(token)?.finalize().into_bytes().into())
    }
}

/// A new secret of 256 random bits, after `prefix`.
pub(crate) fn new_secret(prefix: &str) -> Result<Secret> {
    let mut random = Zeroizing::new([0; KEY_LEN]);
    getrandom::fill(&mut *random).map_err(|error| Error::Key(error.to_string()))?;
    let secret = Zeroizing::new(BASE64_URL_SAFE_NO_PAD.encode(*random));
    Ok(Secret::from([prefix, &secret].concat()))
}

/// Who an agent is: its grant, or without one the name it gives itself, as over stdio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The MCP client, as it named itself when it connected.
    pub client: String,
    pub grant: Option<u64>,
}

impl From<&str> for Agent {
    fn from(client: &str) -> Agent {
        Agent {
            client: client.to_owned(),
            grant: None,
        }
    }
}

impl From<&Agent> for Agent {
    fn from(agent: &Agent) -> Agent {
        agent.clone()
    }
}

impl Agent {
    /// Whether `other` is this agent. With a grant its name says nothing, as the agent chooses it.
    pub fn is(&self, other: &Agent) -> bool {
        self.grant == other.grant && (self.grant.is_some() || self.client == other.client)
    }

    /// The condition for this agent's rows, whose parameter is what follows it.
    pub(crate) fn rows(&self) -> (&'static str, &dyn ToSql) {
        match &self.grant {
            Some(grant) => ("grant_id = ?1", grant),
            None => ("grant_id IS NULL AND client = ?1", &self.client),
        }
    }
}

/// A grant as the logs name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantName {
    pub id: u64,
    pub label: String,
}

/// What a token lets its agent do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentGrant {
    pub id: u64,
    pub label: String,
    pub scopes: Vec<String>,
    /// The accounts it is for, or every one that is open to agents.
    pub accounts: Option<Vec<AccountId>>,
    /// The id of the OAuth client it was given to, unless its agent is on this machine.
    pub client: Option<String>,
    pub expires_at: Option<SystemTime>,
    pub created_at: SystemTime,
    pub last_used_at: Option<SystemTime>,
}

/// Why a failed sign-in gets no other answer than to come back later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthRefused {
    pub retry_after: Duration,
    /// This failure is the one that locked its source out.
    pub locked_now: bool,
}

impl Store {
    /// Makes a grant for an agent on this machine and returns its id and its token, which nothing can show
    /// again.
    pub fn create_local_token(
        &mut self,
        label: &str,
        scopes: &[&str],
        key: &TokenKey,
        now: SystemTime,
    ) -> Result<(u64, Secret)> {
        let token = new_secret(LOCAL_TOKEN)?;
        let id = self.keep_token(label, scopes, token.expose(), key, now)?;
        Ok((id, token))
    }

    /// A token that is the same for the same `label`, with a grant made the first time.
    #[cfg(any(test, feature = "testing"))]
    pub fn give_local_token(&mut self, label: &str, scopes: &[&str], key: &TokenKey) -> Result<String> {
        let token = [LOCAL_TOKEN, label].concat();
        if self.grant_of(&token, key)?.is_none() {
            self.keep_token(label, scopes, &token, key, SystemTime::now())?;
        }
        Ok(token)
    }

    fn keep_token(
        &mut self,
        label: &str,
        scopes: &[&str],
        token: &str,
        key: &TokenKey,
        now: SystemTime,
    ) -> Result<u64> {
        self.conn.execute(
            "INSERT INTO agent_grants (label, scopes, token, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![label, scopes.join(" "), key.hash(token)?, unix_seconds(now),],
        )?;
        Ok(self.conn.last_insert_rowid().cast_unsigned())
    }

    /// The grant of `token`, unless it is revoked or `token` is not one for the local listener.
    pub fn grant_of(&self, token: &str, key: &TokenKey) -> Result<Option<AgentGrant>> {
        if !token.starts_with(LOCAL_TOKEN) {
            return Ok(None);
        }
        let hmac = key.hmac(token)?;
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {GRANT}, token FROM agent_grants g WHERE revoked_at IS NULL AND client_id IS NULL"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let kept: Vec<u8> = row.get("token")?;
            if hmac.clone().verify_slice(&kept).is_ok() {
                return Ok(Some(grant(row)?));
            }
        }
        Ok(None)
    }

    /// The grants that are neither revoked nor expired at `now`, oldest first.
    pub fn grants(&self, now: SystemTime) -> Result<Vec<AgentGrant>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {GRANT} FROM agent_grants g WHERE {LIVE} ORDER BY id"
        ))?;
        let rows = stmt.query_map([unix_seconds(now)], grant)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn grant_used(&mut self, id: u64, now: SystemTime) -> Result<()> {
        self.conn.execute(
            "UPDATE agent_grants SET last_used_at = ?2 WHERE id = ?1",
            params![id, unix_seconds(now)],
        )?;
        Ok(())
    }

    /// Whether grant `id` was there to revoke.
    pub fn revoke_grant(&mut self, id: u64, now: SystemTime) -> Result<bool> {
        let revoked = self.conn.execute(
            "UPDATE agent_grants SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL",
            params![id, unix_seconds(now)],
        )?;
        Ok(revoked > 0)
    }

    /// Counts a failed sign-in from `source` at `now`. After 10 in a minute, and for an hour after 20 in ten
    /// minutes, the source has to wait (REQ-5). Of more than 10 000 sources the oldest is forgotten (REQ-8).
    pub fn count_failed_auth(&mut self, source: &str, now: SystemTime) -> Result<Option<AuthRefused>> {
        let tx = self.write()?;
        let kept: Option<(String, Option<u64>)> = tx
            .query_row(
                "SELECT recent, locked_until FROM auth_failures WHERE source = ?1",
                [source],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let now = unix_seconds(now);
        let (recent, locked_until) = kept.unwrap_or_default();
        if let Some(until) = locked_until.filter(|until| *until > now) {
            return Ok(Some(AuthRefused {
                retry_after: Duration::from_secs(until - now),
                locked_now: false,
            }));
        }
        let within = |window: Duration| move |at: &u64| *at > now.saturating_sub(window.as_secs());
        let mut recent: Vec<u64> = recent
            .split_whitespace()
            .filter_map(|at| at.parse().ok())
            .filter(within(TEN_MINUTES))
            .collect();
        recent.push(now);
        let locks = recent.len() >= FAILURES_TO_LOCK;
        let refused = if locks {
            recent.clear();
            Some(HOUR)
        } else {
            let last_minute: Vec<u64> = recent.iter().copied().filter(within(MINUTE)).collect();
            (last_minute.len() > FAILURES_PER_MINUTE)
                .then(|| Duration::from_secs((last_minute[0] + MINUTE.as_secs()).saturating_sub(now)))
        };
        let recent: Vec<String> = recent.iter().map(u64::to_string).collect();
        tx.execute(
            "INSERT OR REPLACE INTO auth_failures (source, recent, last_at, locked_until)
             VALUES (?1, ?2, ?3, ?4)",
            params![source, recent.join(" "), now, locks.then(|| now + HOUR.as_secs())],
        )?;
        tx.execute(
            "DELETE FROM auth_failures WHERE source IN (SELECT source FROM auth_failures
             ORDER BY last_at DESC LIMIT -1 OFFSET ?1)",
            [SOURCES_KEPT],
        )?;
        tx.commit()?;
        Ok(refused.map(|retry_after| AuthRefused {
            retry_after,
            locked_now: locks,
        }))
    }

    /// How long `source` is still locked out after `now`.
    pub fn locked_out(&self, source: &str, now: SystemTime) -> Result<Option<Duration>> {
        let now = unix_seconds(now);
        let until: Option<u64> = self
            .conn
            .prepare_cached("SELECT locked_until FROM auth_failures WHERE source = ?1 AND locked_until > ?2")?
            .query_row(params![source, now], |row| row.get(0))
            .optional()?;
        Ok(until.map(|until| Duration::from_secs(until - now)))
    }
}

pub(crate) fn revoke_all(conn: &rusqlite::Connection, now: SystemTime) -> Result<()> {
    conn.execute(
        "UPDATE agent_grants SET revoked_at = ?1 WHERE revoked_at IS NULL",
        [unix_seconds(now)],
    )?;
    Ok(())
}

/// What [`grant`] reads of a row of `agent_grants g`.
pub(crate) const GRANT: &str =
    "g.id, g.label, g.scopes, g.created_at, g.last_used_at, g.accounts, g.client_id, g.expires_at";
/// Whether the grant `g` holds at the time `?1`.
pub(crate) const LIVE: &str = "g.revoked_at IS NULL AND (g.expires_at IS NULL OR g.expires_at > ?1)";

pub(crate) fn grant(row: &Row) -> rusqlite::Result<AgentGrant> {
    let scopes: String = row.get(2)?;
    let accounts: Option<String> = row.get(5)?;
    let ids = |ids: String| {
        ids.split_whitespace()
            .filter_map(|id| id.parse().ok())
            .map(AccountId)
            .collect()
    };
    Ok(AgentGrant {
        id: row.get(0)?,
        label: row.get(1)?,
        scopes: scopes.split_whitespace().map(str::to_owned).collect(),
        accounts: accounts.map(ids),
        client: row.get(6)?,
        expires_at: row.get::<_, Option<u64>>(7)?.map(time),
        created_at: time(row.get(3)?),
        last_used_at: row.get::<_, Option<u64>>(4)?.map(time),
    })
}

pub(crate) fn time(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}
