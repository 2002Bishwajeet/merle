//! The passkeys the owner signs in with to give agents access (docs/SECURITY-SERVER.md, AUTH-10).

use std::time::SystemTime;

use engine::Secret;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::grants::{new_secret, time};
use crate::messages::unix_seconds;
use crate::{Result, Store, TokenKey};

const CODE: &str = "merle_passkey_";
const CODE_LASTS: u64 = 10 * 60;
const PASSKEY: &str = "SELECT id, public_key, created_at, last_used_at FROM passkeys";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passkey {
    pub id: u64,
    /// An uncompressed P-256 point.
    pub public_key: Vec<u8>,
    pub created_at: SystemTime,
    pub last_used_at: Option<SystemTime>,
}

fn passkey(row: &Row) -> rusqlite::Result<Passkey> {
    Ok(Passkey {
        id: row.get(0)?,
        public_key: row.get(1)?,
        created_at: time(row.get(2)?),
        last_used_at: row.get::<_, Option<u64>>(3)?.map(time),
    })
}

fn is_code(conn: &Connection, code: &str, key: &TokenKey, now: u64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM passkey_code WHERE hash = ?1 AND expires_at > ?2)",
        params![key.hash(code)?, now],
        |row| row.get(0),
    )?)
}

pub(crate) fn is_passkey(conn: &Connection, id: u64) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM passkeys WHERE id = ?1)")?
        .query_row([id], |row| row.get(0))?)
}

impl Store {
    /// A code that adds one passkey within the next ten minutes, in place of the one before.
    pub fn new_passkey_code(&mut self, key: &TokenKey, now: SystemTime) -> Result<Secret> {
        let code = new_secret(CODE)?;
        let tx = self.write()?;
        tx.execute("DELETE FROM passkey_code", [])?;
        tx.execute(
            "INSERT INTO passkey_code (hash, expires_at) VALUES (?1, ?2)",
            params![key.hash(code.expose())?, unix_seconds(now) + CODE_LASTS],
        )?;
        tx.commit()?;
        Ok(code)
    }

    /// Whether `code` still adds a passkey.
    pub fn is_passkey_code(&self, code: &str, key: &TokenKey, now: SystemTime) -> Result<bool> {
        is_code(&self.conn, code, key, unix_seconds(now))
    }

    /// Whether a code to add a passkey with waits to be used.
    pub fn awaits_passkey(&self, now: SystemTime) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM passkey_code WHERE expires_at > ?1)",
            [unix_seconds(now)],
            |row| row.get(0),
        )?)
    }

    /// Uses `code` up to keep a passkey, and returns its id.
    pub fn add_passkey(
        &mut self,
        code: &str,
        credential: &[u8],
        public_key: &[u8],
        sign_count: u32,
        key: &TokenKey,
        now: SystemTime,
    ) -> Result<Option<u64>> {
        let now = unix_seconds(now);
        let tx = self.write()?;
        if !is_code(&tx, code, key, now)? {
            return Ok(None);
        }
        tx.execute("DELETE FROM passkey_code", [])?;
        tx.execute(
            "INSERT INTO passkeys (credential, public_key, sign_count, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![credential, public_key, sign_count, now],
        )?;
        let id = tx.last_insert_rowid().cast_unsigned();
        tx.commit()?;
        Ok(Some(id))
    }

    /// The passkeys, oldest first.
    pub fn passkeys(&self) -> Result<Vec<Passkey>> {
        let mut stmt = self.conn.prepare_cached(&format!("{PASSKEY} ORDER BY id"))?;
        let rows = stmt.query_map([], passkey)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether passkey `id` was not removed.
    pub fn has_passkey(&self, id: u64) -> Result<bool> {
        is_passkey(&self.conn, id)
    }

    /// The passkey whose credential id is `credential`.
    pub fn passkey(&self, credential: &[u8]) -> Result<Option<Passkey>> {
        Ok(self
            .conn
            .prepare_cached(&format!("{PASSKEY} WHERE credential = ?1"))?
            .query_row([credential], passkey)
            .optional()?)
    }

    /// Notes a sign-in with passkey `id`, unless its counter did not go up, as a copy of the passkey would show.
    /// One that doesn't count always says 0.
    pub fn passkey_used(&mut self, id: u64, sign_count: u32, now: SystemTime) -> Result<bool> {
        let noted = self.conn.execute(
            "UPDATE passkeys SET sign_count = ?2, last_used_at = ?3
             WHERE id = ?1 AND (sign_count < ?2 OR sign_count = 0)",
            params![id, sign_count, unix_seconds(now)],
        )?;
        Ok(noted > 0)
    }

    /// Whether passkey `id` was there to remove.
    pub fn remove_passkey(&mut self, id: u64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM passkeys WHERE id = ?1", [id])? > 0)
    }
}
