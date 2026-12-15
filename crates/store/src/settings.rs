use std::time::SystemTime;

use engine::{Accent, AccountId, Agents, Appearance, Density, MailboxAccess, Settings};
use rusqlite::{OptionalExtension as _, params};

use crate::messages::unix_seconds;
use crate::{Result, Store};

const APPEARANCE: &str = "appearance";
const DENSITY: &str = "density";
const ACCENT: &str = "accent";
const AUTO_ENCRYPT: &str = "auto_encrypt";
const COMPOSE_PLAIN: &str = "compose_plain";
const AGENTS: &str = "agents";
const AGENTS_SEND: &str = "agents_send";

/// A contact's OpenPGP public key as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptKey {
    pub key: Vec<u8>,
    /// The user imported it, rather than an Autocrypt header offering it.
    pub imported: bool,
}

impl Store {
    /// The saved settings; the default for any never saved, or saved by a newer version.
    pub fn settings(&self) -> Result<Settings> {
        let mut values = self.conn.prepare("SELECT name, value FROM settings")?;
        let values: Vec<(String, String)> = values
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let value = |name: &str| {
            values
                .iter()
                .find(|(saved, _)| saved == name)
                .map(|(_, value)| value.as_str())
        };
        let flag = |name: &str, default: bool| value(name).map_or(default, |value| value == "1");
        let defaults = Settings::default();
        let mut agents = Agents {
            enabled: flag(AGENTS, defaults.agents.enabled),
            send_with_approval: flag(AGENTS_SEND, defaults.agents.send_with_approval),
            ..Agents::default()
        };
        let mut accounts = self
            .conn
            .prepare("SELECT account_id, hidden, decrypt FROM agent_accounts ORDER BY account_id")?;
        for row in accounts.query_map([], |row| Ok((AccountId(row.get(0)?), row.get(1)?, row.get(2)?)))? {
            let (account, hidden, decrypt): (AccountId, bool, bool) = row?;
            if hidden {
                agents.hidden_accounts.push(account);
            }
            if decrypt {
                agents.decrypt_accounts.push(account);
            }
        }
        let mut mailboxes = self.conn.prepare(
            "SELECT account_id, mailbox, visible FROM agent_mailboxes ORDER BY account_id, mailbox",
        )?;
        agents.mailboxes = mailboxes
            .query_map([], |row| {
                Ok(MailboxAccess {
                    account: AccountId(row.get(0)?),
                    mailbox: row.get(1)?,
                    visible: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Settings {
            appearance: value(APPEARANCE)
                .and_then(Appearance::from_key)
                .unwrap_or(defaults.appearance),
            density: value(DENSITY)
                .and_then(Density::from_key)
                .unwrap_or(defaults.density),
            accent: value(ACCENT)
                .and_then(Accent::from_key)
                .unwrap_or(defaults.accent),
            auto_encrypt: flag(AUTO_ENCRYPT, defaults.auto_encrypt),
            compose_plain: flag(COMPOSE_PLAIN, defaults.compose_plain),
            agents,
        })
    }

    /// Replaces the saved settings with `settings`.
    pub fn save_settings(&mut self, settings: &Settings) -> Result<()> {
        let flag = |on: bool| if on { "1" } else { "0" };
        let agents = &settings.agents;
        let tx = self.write()?;
        for (name, value) in [
            (APPEARANCE, settings.appearance.key()),
            (DENSITY, settings.density.key()),
            (ACCENT, settings.accent.key()),
            (AUTO_ENCRYPT, flag(settings.auto_encrypt)),
            (COMPOSE_PLAIN, flag(settings.compose_plain)),
            (AGENTS, flag(agents.enabled)),
            (AGENTS_SEND, flag(agents.send_with_approval)),
        ] {
            tx.execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = ?2",
                params![name, value],
            )?;
        }
        tx.execute("DELETE FROM agent_accounts", [])?;
        let mut accounts = agents.hidden_accounts.clone();
        accounts.extend(&agents.decrypt_accounts);
        accounts.sort();
        accounts.dedup();
        for account in accounts {
            tx.execute(
                "INSERT INTO agent_accounts (account_id, hidden, decrypt) VALUES (?1, ?2, ?3)",
                params![
                    account.0,
                    agents.hidden_accounts.contains(&account),
                    agents.decrypt_accounts.contains(&account)
                ],
            )?;
        }
        tx.execute("DELETE FROM agent_mailboxes", [])?;
        for access in &agents.mailboxes {
            tx.execute(
                "INSERT INTO agent_mailboxes (account_id, mailbox, visible) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id, mailbox) DO UPDATE SET visible = ?3",
                params![access.account.0, access.mailbox, access.visible],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes the account with its mailboxes, messages, drafts, queued actions and what agents
    /// may see of it.
    pub fn remove_account(&mut self, account: AccountId) -> Result<()> {
        self.conn
            .execute("DELETE FROM accounts WHERE id = ?1", [account.0])?;
        Ok(())
    }

    /// Forgets what the account synced from its server and queued for it: mailboxes, messages,
    /// queued actions and the draft copies left there. The account, its identities and drafts
    /// stay. For an account now logging in elsewhere, whose UIDs mean other messages.
    pub fn forget_server(&mut self, account: AccountId) -> Result<()> {
        let tx = self.conn.transaction()?;
        for table in ["outbox", "draft_versions", "mailboxes", "messages"] {
            tx.execute(&format!("DELETE FROM {table} WHERE account_id = ?1"), [account.0])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Keeps an OpenPGP secret key, replacing the one with the same fingerprint.
    pub fn save_secret_key(&mut self, fingerprint: &str, key: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO secret_keys (fingerprint, key) VALUES (?1, ?2)
             ON CONFLICT (fingerprint) DO UPDATE SET key = ?2",
            params![fingerprint, key],
        )?;
        Ok(())
    }

    /// Every secret key, oldest first.
    pub fn secret_keys(&self) -> Result<Vec<Vec<u8>>> {
        let mut keys = self.conn.prepare("SELECT key FROM secret_keys ORDER BY rowid")?;
        let keys = keys.query_map([], |row| row.get(0))?;
        Ok(keys.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps `key` as the OpenPGP public key of `address`, as the user imported it: it replaces
    /// any key the address had.
    pub fn import_public_key(&mut self, address: &str, key: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO public_keys (address, key, autocrypt_at) VALUES (?1, ?2, NULL)",
            params![address.to_lowercase(), key],
        )?;
        Ok(())
    }

    /// Keeps `key`, which the Autocrypt header of mail from `address` sent at `at` offered,
    /// unless the user imported a key for the address or mail sent later offered one.
    pub fn collect_autocrypt_key(&mut self, address: &str, key: &[u8], at: SystemTime) -> Result<()> {
        self.conn.execute(
            "INSERT INTO public_keys (address, key, autocrypt_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (address) DO UPDATE SET key = ?2, autocrypt_at = ?3
             WHERE autocrypt_at IS NOT NULL AND autocrypt_at < ?3",
            params![address.to_lowercase(), key, unix_seconds(at)],
        )?;
        Ok(())
    }

    /// The OpenPGP public key of `address`, if one is kept.
    pub fn public_key(&self, address: &str) -> Result<Option<KeptKey>> {
        Ok(self
            .conn
            .query_row(
                "SELECT key, autocrypt_at IS NULL FROM public_keys WHERE address = ?1",
                [address.to_lowercase()],
                |row| {
                    Ok(KeptKey {
                        key: row.get(0)?,
                        imported: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Every public key kept, with its address, by address.
    pub fn public_keys(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut keys = self
            .conn
            .prepare("SELECT address, key FROM public_keys ORDER BY address")?;
        let keys = keys.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(keys.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps an S/MIME private key and its certificate chain, replacing the one whose
    /// certificate has the same fingerprint.
    pub fn save_smime_identity(&mut self, fingerprint: &str, key: &[u8], chain: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO smime_identities (fingerprint, key, chain) VALUES (?1, ?2, ?3)",
            params![fingerprint, key, chain],
        )?;
        Ok(())
    }

    /// Every S/MIME private key with its certificate chain, by fingerprint.
    pub fn smime_identities(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut identities = self
            .conn
            .prepare("SELECT key, chain FROM smime_identities ORDER BY fingerprint")?;
        let identities = identities.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(identities.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remove_smime_identity(&mut self, fingerprint: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM smime_identities WHERE fingerprint = ?1",
            [fingerprint],
        )?;
        Ok(())
    }

    /// Keeps `certificate` (DER), valid from `not_before` (Unix seconds), as the S/MIME
    /// certificate of `address`, unless the one kept is as new: reading older mail never brings
    /// back a certificate its sender has replaced.
    pub fn save_smime_certificate(
        &mut self,
        address: &str,
        certificate: &[u8],
        not_before: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO smime_certificates (address, certificate, not_before) VALUES (?1, ?2, ?3)
             ON CONFLICT (address) DO UPDATE SET certificate = ?2, not_before = ?3
             WHERE not_before < ?3",
            params![address.to_lowercase(), certificate, not_before],
        )?;
        Ok(())
    }

    /// The S/MIME certificate of `address`, if one is kept.
    pub fn smime_certificate(&self, address: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT certificate FROM smime_certificates WHERE address = ?1",
                [address.to_lowercase()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Every correspondent's S/MIME certificate, with its address, by address.
    pub fn smime_certificates(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut certs = self
            .conn
            .prepare("SELECT address, certificate FROM smime_certificates ORDER BY address")?;
        let certs = certs.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(certs.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remove_smime_certificate(&mut self, address: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM smime_certificates WHERE address = ?1",
            [address.to_lowercase()],
        )?;
        Ok(())
    }
}
