//! Who mail is from: what came of checking each message once, the senders the user knows, and the tier of
//! each message, worked out again only when its sender's profile changes (ADR-0008).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::trust::{
    AccountTrust, AuthStatus, Authentication, KnownBy, Profile, Tier, can_be_known, is_relay, may_be_known,
    tier,
};
use engine::{AccountId, Envelope, MessageId};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::categories::{header_to_keep, keep_header};
use crate::contacts::{is_forgotten, is_own_address, is_sent_here};
use crate::messages::{PURPOSE, decode_addresses, in_junk, marks_from, unix_seconds};
use crate::{IMPORTED, Result, Store};

/// A key or policy from the DNS is asked for again after this long, and isn't kept longer.
const RECORDS_KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A server's name is suggested once it was seen on mail from this many domains.
const SEEN_FOR_DOMAINS: usize = 10;
/// The most domains counted for a server's name, and kept in a profile.
const DOMAINS_SEEN: usize = 50;
const DOMAINS_KEPT: usize = 4;
/// `contacts.known` of someone the user removed, who doesn't become known again by itself.
const REMOVED: &str = "removed";
/// The domains of the addresses of account `?1`.
const OWN_DOMAINS: &str =
    "SELECT lower(substr(email, instr(email, '@') + 1)) FROM identities WHERE account_id = ?1";
/// `auth_results.signed_by` of a signature by a key that isn't kept, and of one by a key that was the sender's.
const UNKNOWN_KEY: &str = "?";
pub const FORMER_KEY: &str = "";

/// Who a message is from, as far as it was checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageTrust {
    pub tier: Tier,
    pub authentication: Authentication,
    /// When it was checked, unless it wasn't.
    pub checked_at: Option<SystemTime>,
}

/// A sender the user knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownSender {
    pub address: String,
    pub name: Option<String>,
    pub by: KnownBy,
    pub since: SystemTime,
    pub profile: Profile,
    pub first_authenticated: Option<SystemTime>,
    pub last_authenticated: Option<SystemTime>,
}

impl Store {
    pub fn trust(&self, message: MessageId) -> Result<MessageTrust> {
        let found = self
            .conn
            .prepare_cached(
                "SELECT tier, status, domain, selector, algorithm, checked_at FROM auth_results
                 WHERE message_id = ?1",
            )?
            .query_row([message.0], |row| {
                Ok(MessageTrust {
                    tier: Tier::from_key(&row.get::<_, String>(0)?),
                    authentication: Authentication {
                        status: AuthStatus::from_key(&row.get::<_, String>(1)?),
                        domain: row.get(2)?,
                        selector: row.get(3)?,
                        algorithm: row.get(4)?,
                    },
                    checked_at: row.get::<_, Option<u64>>(5)?.map(from_unix),
                })
            })
            .optional()?;
        Ok(found.unwrap_or_default())
    }

    /// Up to `limit` messages of `account` nobody has looked at yet, the last first, and once there are none, of
    /// those to look at again since it trusts more.
    pub fn trust_due(&mut self, account: AccountId, limit: usize) -> Result<Vec<MessageId>> {
        let due = self
            .conn
            .prepare_cached(
                "SELECT a.message_id FROM auth_results a CROSS JOIN messages m ON m.id = a.message_id
                 WHERE a.due AND m.account_id = ?1 ORDER BY a.message_id DESC LIMIT ?2",
            )?
            .query_map(params![account.0, limit], |row| row.get(0).map(MessageId))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        match due.is_empty() {
            true => self.recheck(account, limit),
            false => Ok(due),
        }
    }

    /// Makes the next `limit` messages due that `account` may be able to check since it trusts more, those stored
    /// before this was kept too.
    fn recheck(&mut self, account: AccountId, limit: usize) -> Result<Vec<MessageId>> {
        let under: Option<u64> = self
            .conn
            .prepare_cached("SELECT recheck FROM account_trust WHERE account_id = ?1")?
            .query_row([account.0], |row| row.get(0))
            .optional()?
            .flatten();
        let Some(under) = under else {
            return Ok(Vec::new());
        };
        // With `+` they come by their ids, rather than all of the account's sorted for each batch.
        let due = self
            .conn
            .prepare_cached(
                "SELECT m.id FROM messages m CROSS JOIN bodies b ON b.message_id = m.id
                 LEFT JOIN auth_results a ON a.message_id = m.id
                 WHERE m.id < ?2 AND +m.account_id = ?1 AND coalesce(a.status, 'unchecked') = 'unchecked'
                 ORDER BY m.id DESC LIMIT ?3",
            )?
            .query_map(params![account.0, under, limit], |row| row.get(0).map(MessageId))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let tx = self.write()?;
        for &message in &due {
            row_for(&tx, message)?;
            tx.prepare_cached("UPDATE auth_results SET due = 1 WHERE message_id = ?1")?
                .execute([message.0])?;
        }
        // Unless what it trusts was changed meanwhile, which starts over.
        tx.execute(
            "UPDATE account_trust SET recheck = ?3 WHERE account_id = ?1 AND recheck = ?2",
            params![account.0, under, due.last().map(|message| message.0)],
        )?;
        tx.commit()?;
        Ok(due)
    }

    /// Keeps what came of checking `message` at `at`, which is no longer due. One already checked keeps what
    /// was found then, whatever `found` says.
    pub fn save_authentication(
        &mut self,
        message: MessageId,
        found: &Authentication,
        at: SystemTime,
    ) -> Result<()> {
        let is_checked = found.status != AuthStatus::Unchecked;
        let header = match is_checked {
            true => header_to_keep(&self.conn, message)?,
            false => None,
        };
        let tx = self.write()?;
        keep_header(&tx, message, header.as_ref())?;
        row_for(&tx, message)?;
        tx.prepare_cached("UPDATE auth_results SET due = 0 WHERE message_id = ?1")?
            .execute([message.0])?;
        let news = is_checked
            && tx
                .prepare_cached(
                    "UPDATE auth_results SET status = ?2, domain = ?3, selector = ?4, algorithm = ?5,
                         checked_at = ?6
                     WHERE message_id = ?1 AND status = 'unchecked'",
                )?
                .execute(params![
                    message.0,
                    found.status.key(),
                    found.domain,
                    found.selector,
                    found.algorithm,
                    unix_seconds(at)
                ])?
                > 0;
        if news {
            let sender = sender_of(&tx, message)?;
            let profile_changed = match (&found.domain, found.status) {
                (Some(domain), AuthStatus::Pass) => {
                    authenticated(&tx, &sender, domain, at)? | answers(&tx, message, &sender, at)?
                }
                _ => false,
            };
            match profile_changed {
                true => retier(&tx, &sender)?,
                false => work_out(&tx, "a.message_id = ?1", message.0, &sender)?,
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes which key made the OpenPGP signature of `message`: `signer`, when the signature checks out with it,
    /// [`FORMER_KEY`] when its key has ended, or one that isn't kept, whatever the signature claims. That one counts only against a sender whose key
    /// the user verified, and only while no signature of the message checked out.
    pub fn signed_by(&mut self, message: MessageId, signer: Option<&str>) -> Result<()> {
        let header = header_to_keep(&self.conn, message)?;
        let tx = self.write()?;
        keep_header(&tx, message, header.as_ref())?;
        row_for(&tx, message)?;
        let noted = tx
            .prepare_cached(
                "UPDATE auth_results SET signed_by = coalesce(?2, ?3)
                 WHERE message_id = ?1 AND signed_by IS NOT coalesce(?2, ?3)
                 AND (?2 IS NOT NULL OR signed_by IS NULL AND EXISTS (
                     SELECT 1 FROM contacts WHERE address = sender AND pgp_fingerprint IS NOT NULL))",
            )?
            .execute(params![message.0, signer, UNKNOWN_KEY])?;
        if noted > 0 {
            let sender = sender_of(&tx, message)?;
            work_out(&tx, "a.message_id = ?1", message.0, &sender)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Makes `fingerprint` the only OpenPGP key that vouches for `email`, or with `None` lets no key do.
    pub fn pin_key(&mut self, email: &str, fingerprint: Option<&str>) -> Result<()> {
        let email = email.trim().to_lowercase();
        let another = self
            .conn
            .prepare_cached("SELECT 1 FROM contacts WHERE address = ?1 AND pgp_fingerprint IS NOT ?2")?
            .exists(params![email, fingerprint])?;
        if !another {
            return Ok(());
        }
        let tx = self.write()?;
        tx.execute(
            "UPDATE auth_results SET signed_by = ?2 WHERE sender = ?1
             AND signed_by = (SELECT pgp_fingerprint FROM contacts WHERE address = ?1)",
            params![email, FORMER_KEY],
        )?;
        tx.execute(
            "UPDATE contacts SET pgp_fingerprint = ?2 WHERE address = ?1",
            params![email, fingerprint],
        )?;
        retier(&tx, &email)?;
        tx.commit()?;
        Ok(())
    }

    /// Everyone the user knows, the last first.
    pub fn known_senders(&self) -> Result<Vec<KnownSender>> {
        let mut known = self.conn.prepare_cached(
            "SELECT address, name, known, known_at, dkim_domains, pgp_fingerprint, first_authenticated,
                 last_authenticated
             FROM contacts WHERE known IS NOT NULL ORDER BY known_at DESC, address",
        )?;
        let known = known.query_map([], |row| {
            let Some(by) = KnownBy::from_key(&row.get::<_, String>(2)?) else {
                return Ok(None);
            };
            Ok(Some(KnownSender {
                address: row.get(0)?,
                name: row.get(1)?,
                by,
                since: from_unix(row.get(3)?),
                profile: Profile {
                    known: true,
                    domains: words(&row.get::<_, String>(4)?),
                    key: row.get(5)?,
                },
                first_authenticated: row.get::<_, Option<u64>>(6)?.map(from_unix),
                last_authenticated: row.get::<_, Option<u64>>(7)?.map(from_unix),
            }))
        })?;
        Ok(known
            .filter_map(rusqlite::Result::transpose)
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Whether `email` is an address of the user's own.
    pub fn is_own(&self, email: &str) -> Result<bool> {
        is_own_address(&self.conn, &email.trim().to_lowercase())
    }

    /// Whether the user knows `email`.
    pub fn knows(&self, email: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT 1 FROM contacts WHERE address = ?1 AND known IS NOT NULL AND known != ?2",
            )?
            .exists(params![email.trim().to_lowercase(), REMOVED])?)
    }

    /// What is known of `email` from before.
    pub fn sender_profile(&self, email: &str) -> Result<Profile> {
        profile(&self.conn, &email.trim().to_lowercase())
    }

    /// Makes `email` known at `at`, unless it can't be, or was removed and isn't added by hand. Whether it is
    /// known now.
    pub fn know_sender(&mut self, email: &str, by: KnownBy, at: SystemTime) -> Result<bool> {
        let email = email.trim().to_lowercase();
        let tx = self.write()?;
        if know(&tx, &email, by, at)? {
            retier(&tx, &email)?;
        }
        tx.commit()?;
        self.knows(&email)
    }

    /// Forgets that the user knows `email` and which domains sign for it. Only the user can add it again.
    pub fn remove_known_sender(&mut self, email: &str) -> Result<()> {
        let email = email.trim().to_lowercase();
        let tx = self.write()?;
        let known = profile(&tx, &email)?.known;
        mark_removed(&tx, &email)?;
        if known {
            retier(&tx, &email)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn account_trust(&self, account: AccountId) -> Result<AccountTrust> {
        let trust = self
            .conn
            .prepare_cached("SELECT trusted_authserv_ids, lookups FROM account_trust WHERE account_id = ?1")?
            .query_row([account.0], |row| {
                Ok(AccountTrust {
                    authserv_ids: words(&row.get::<_, String>(0)?),
                    lookups: row.get(1)?,
                })
            })
            .optional()?;
        Ok(trust.unwrap_or_default())
    }

    /// Changes what `account` trusts. Mail nobody could check before is due again when that is more.
    pub fn set_account_trust(&mut self, account: AccountId, trust: &AccountTrust) -> Result<()> {
        let before = self.account_trust(account)?;
        let new_server = |id: &String| !before.authserv_ids.contains(id);
        let trusts_more = trust.lookups && !before.lookups || trust.authserv_ids.iter().any(new_server);
        self.conn.execute(
            "INSERT INTO account_trust (account_id, trusted_authserv_ids, lookups, recheck)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account_id) DO UPDATE SET trusted_authserv_ids = ?2, lookups = ?3,
                 recheck = coalesce(?4, recheck)",
            params![
                account.0,
                trust.authserv_ids.join(" ").to_lowercase(),
                trust.lookups,
                trusts_more.then_some(i64::MAX)
            ],
        )?;
        Ok(())
    }

    /// Counts the servers `ids` as seen on mail to `account` from `domain`: from so many domains, and always from
    /// the account's own.
    pub fn saw_server_ids(&mut self, account: AccountId, ids: &[String], domain: &str) -> Result<()> {
        for id in ids {
            self.conn
                .prepare_cached(&format!(
                    "INSERT OR IGNORE INTO authserv_ids_seen (account_id, authserv_id, domain)
                     SELECT ?1, ?2, ?3 WHERE ?3 IN ({OWN_DOMAINS}) OR (SELECT count(*)
                         FROM authserv_ids_seen WHERE account_id = ?1 AND authserv_id = ?2) < ?4"
                ))?
                .execute(params![account.0, id, domain, DOMAINS_SEEN])?;
        }
        Ok(())
    }

    /// The name of a server that looks like the one checking mail for `account`, for the user to confirm: it
    /// was on mail from many domains, the account's own among them.
    pub fn suggested_server(&self, account: AccountId) -> Result<Option<String>> {
        let trusted = self.account_trust(account)?.authserv_ids;
        let mut suggested = self.conn.prepare_cached(&format!(
            "SELECT authserv_id FROM authserv_ids_seen WHERE account_id = ?1 GROUP BY authserv_id
             HAVING count(*) >= ?2 AND max(domain IN ({OWN_DOMAINS}))
             ORDER BY count(*) DESC, authserv_id"
        ))?;
        let suggested = suggested.query_map(params![account.0, SEEN_FOR_DOMAINS], |row| row.get(0))?;
        for id in suggested {
            let id: String = id?;
            if !trusted.contains(&id) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// The TXT record of `name` as the DNS had it lately, '' when it had none.
    pub fn txt_record(&self, name: &str, now: SystemTime) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT record FROM txt_records WHERE name = ?1 AND at > ?2")?
            .query_row(params![name, oldest_record(now)], |row| row.get(0))
            .optional()?)
    }

    pub fn keep_txt_record(&mut self, name: &str, record: &str, now: SystemTime) -> Result<()> {
        let tx = self.write()?;
        tx.prepare_cached("DELETE FROM txt_records WHERE at <= ?1")?
            .execute([oldest_record(now)])?;
        tx.prepare_cached("INSERT OR REPLACE INTO txt_records (name, record, at) VALUES (?1, ?2, ?3)")?
            .execute(params![name, record, unix_seconds(now)])?;
        tx.commit()?;
        Ok(())
    }
}

/// Leaves message `id`, whose header or body was just stored, to be checked, unless it was already or is imported:
/// no account checks that, so it would be in the way of each one's own.
pub(crate) fn body_stored(tx: &Transaction, id: MessageId, envelope: &Envelope) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO auth_results (message_id, sender, due)
         SELECT id, ?2, account_id != ?3 FROM messages WHERE id = ?1
         ON CONFLICT (message_id) DO UPDATE SET due = excluded.due WHERE status = 'unchecked'",
    )?
    .execute(params![id.0, only_sender(envelope), IMPORTED.0])?;
    Ok(())
}

/// Makes those known who answered `sent`, a message of the user's just stored, before it was: mail from the
/// Sent folder may come after the answers to it. What was sent from here made known whom it should when it left:
/// not whom an agent wrote to, or whom the user only answered, which the header doesn't always say.
pub(crate) fn answered_before(tx: &Transaction, sent: &Envelope) -> Result<()> {
    let (Some(id), None, true) = (&sent.message_id, &sent.in_reply_to, sent.references.is_empty()) else {
        return Ok(());
    };
    if is_sent_here(tx, id)? {
        return Ok(());
    }
    let answers: Vec<(u64, String, u64)> = tx
        .prepare_cached(
            "SELECT a.message_id, a.sender, a.checked_at FROM message_refs r
             JOIN auth_results a ON a.message_id = r.message_id WHERE r.ref = ?1 AND a.status = 'pass'",
        )?
        .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (message, sender, at) in answers {
        let written_to = sent.to.iter().chain(&sent.cc);
        let written_to = written_to.map(|address| address.email.trim().to_lowercase());
        if written_to.into_iter().any(|address| address == sender)
            && one_persons(tx, message)?
            && know(tx, &sender, KnownBy::Replied, from_unix(at))?
        {
            retier(tx, &sender)?;
        }
    }
    Ok(())
}

/// Works out again the tier of every message from `sender`.
pub(crate) fn retier(tx: &Transaction, sender: &str) -> Result<()> {
    work_out(tx, "a.sender = ?1", sender, sender)
}

fn work_out(tx: &Transaction, which: &str, key: impl rusqlite::ToSql, sender: &str) -> Result<()> {
    let profile = profile(tx, sender)?;
    let relay = is_relay(sender);
    let mut messages = tx.prepare_cached(&format!(
        "SELECT a.message_id, a.tier, a.status, a.domain, a.signed_by, coalesce(m.list_id, ''),
             coalesce(m.header_marks, 0)
         FROM auth_results a JOIN messages m ON m.id = a.message_id WHERE {which}"
    ))?;
    let mut rows = messages.query([key])?;
    let mut changed = Vec::new();
    while let Some(row) = rows.next()? {
        let found = Authentication {
            domain: row.get(3)?,
            ..Authentication::of(AuthStatus::from_key(&row.get::<_, String>(2)?))
        };
        let signed_by = row
            .get::<_, Option<String>>(4)?
            .filter(|signer| signer != FORMER_KEY);
        let listed = !row.get::<_, String>(5)?.is_empty();
        let relayed = relay || marks_from(row.get(6)?).automatic;
        let tier = tier(&found, signed_by.as_deref(), &profile, listed, relayed);
        if row.get::<_, String>(1)? != tier.key() {
            changed.push((row.get::<_, u64>(0)?, tier));
        }
    }
    let mut keep = tx.prepare_cached("UPDATE auth_results SET tier = ?2 WHERE message_id = ?1")?;
    for (message, tier) in changed {
        keep.execute(params![message, tier.key()])?;
    }
    Ok(())
}

fn profile(conn: &Connection, email: &str) -> Result<Profile> {
    let profile = conn
        .prepare_cached("SELECT known, dkim_domains, pgp_fingerprint FROM contacts WHERE address = ?1")?
        .query_row([email], |row| {
            Ok(Profile {
                known: row
                    .get::<_, Option<String>>(0)?
                    .is_some_and(|known| KnownBy::from_key(&known).is_some()),
                domains: words(&row.get::<_, String>(1)?),
                key: row.get(2)?,
            })
        })
        .optional()?;
    Ok(profile.unwrap_or_default())
}

/// Notes in the profile of `sender` that `domain` signed for them at `at`. Whether that changes what the
/// profile vouches for: a known sender keeps the domains they had.
fn authenticated(tx: &Transaction, sender: &str, domain: &str, at: SystemTime) -> Result<bool> {
    let mut profile = profile(tx, sender)?;
    let new = !profile.domains.iter().any(|known| known == domain);
    if new {
        if profile.known && !profile.domains.is_empty() || profile.domains.len() >= DOMAINS_KEPT {
            return Ok(false);
        }
        profile.domains.push(domain.to_owned());
    }
    let kept = tx
        .prepare_cached(
            "UPDATE contacts SET dkim_domains = ?2,
                 first_authenticated = min(coalesce(first_authenticated, ?3), ?3),
                 last_authenticated = max(coalesce(last_authenticated, ?3), ?3)
             WHERE address = ?1",
        )?
        .execute(params![sender, profile.domains.join(" "), unix_seconds(at)])?;
    Ok(new && kept > 0)
}

/// Makes the `sender` of `message`, which passed, known when it answers mail the user wrote to them out of
/// their own accord. Whether that is news.
fn answers(tx: &Transaction, message: MessageId, sender: &str, at: SystemTime) -> Result<bool> {
    if !one_persons(tx, message.0)? {
        return Ok(false);
    }
    let written_to: Vec<(String, [String; 2])> = tx
        .prepare_cached(&format!(
            "SELECT r.ref, p.recipients, p.cc FROM message_refs r JOIN messages m ON m.id = r.message_id
             JOIN messages p ON p.account_id = m.account_id AND p.message_id = r.ref
             WHERE r.message_id = ?1 AND p.in_reply_to IS NULL AND p.refs = '' AND EXISTS (
                 SELECT 1 FROM mailbox_messages c JOIN mailboxes b ON b.id = c.mailbox_id
                 WHERE c.message_id = p.id AND {PURPOSE} = 'sent')"
        ))?
        .query_map([message.0], |row| Ok((row.get(0)?, [row.get(1)?, row.get(2)?])))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, addresses) in written_to {
        let mut addresses = addresses.iter().flat_map(|addresses| decode_addresses(addresses));
        if addresses.any(|address| address.email.trim().eq_ignore_ascii_case(sender))
            && !is_sent_here(tx, &id)?
        {
            return know(tx, sender, KnownBy::Replied, at);
        }
    }
    Ok(false)
}

/// Whether `message` is one person's own, not a mailing list's, a machine's or junk.
fn one_persons(tx: &Transaction, message: u64) -> Result<bool> {
    let (list, marks): (String, u8) = tx
        .prepare_cached(
            "SELECT coalesce(list_id, ''), coalesce(header_marks, 0) FROM messages WHERE id = ?1",
        )?
        .query_row([message], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(list.is_empty() && !marks_from(marks).automatic && !in_junk(tx, message)?)
}

/// Keeps `email` from becoming known again by itself.
pub(crate) fn mark_removed(tx: &Transaction, email: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO contacts (address, words, last_seen, bulk, known) VALUES (?1, ' ' || ?1, 0, 1, ?2)
         ON CONFLICT (address) DO UPDATE SET known = ?2, dkim_domains = ''",
        params![email, REMOVED],
    )?;
    Ok(())
}

pub(crate) fn is_removed(tx: &Transaction, email: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM contacts WHERE address = ?1 AND known = ?2")?
        .exists([email, REMOVED])?)
}

/// Makes `email` known, unless it can't be or is already. Whether that is news.
fn know(tx: &Transaction, email: &str, by: KnownBy, at: SystemTime) -> Result<bool> {
    let by_hand = by == KnownBy::Added;
    let allowed = if by_hand {
        can_be_known(email)
    } else {
        may_be_known(email)
    };
    // Only writing to someone the user forgot brings them back.
    let forgotten = by == KnownBy::Replied && is_forgotten(tx, email)?;
    if !allowed || forgotten || is_own_address(tx, email)? || is_list(tx, email)? {
        return Ok(false);
    }
    let news = tx
        .prepare_cached(
            "INSERT INTO contacts (address, words, last_seen, known, known_at) VALUES (?1, ' ' || ?1, ?3, ?2, ?3)
             ON CONFLICT (address) DO UPDATE SET known = ?2, known_at = ?3, bulk = iif(known = ?5, NULL, bulk)
             WHERE known IS NULL OR (?4 AND known = ?5)",
        )?
        .execute(params![email, by.key(), unix_seconds(at), by_hand, REMOVED])?;
    if by_hand {
        tx.execute("DELETE FROM forgotten_contacts WHERE address = ?1", [email])?;
    }
    Ok(news > 0)
}

/// Whether mail came through a mailing list at `email`.
fn is_list(tx: &Transaction, email: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM messages WHERE list_id != '' AND list_id = ?1")?
        .exists([email.replace('@', ".")])?)
}

/// A message stored before this was kept has no row.
fn row_for(tx: &Transaction, message: MessageId) -> Result<()> {
    let sender: Option<String> = tx
        .prepare_cached(
            "SELECT sender FROM messages WHERE id = ?1
             AND NOT EXISTS (SELECT 1 FROM auth_results WHERE message_id = ?1)",
        )?
        .query_row([message.0], |row| row.get(0))
        .optional()?;
    if let Some(sender) = sender {
        let from = Envelope {
            from: decode_addresses(&sender),
            ..Envelope::default()
        };
        body_stored(tx, message, &from)?;
    }
    Ok(())
}

fn sender_of(tx: &Transaction, message: MessageId) -> Result<String> {
    Ok(tx
        .prepare_cached("SELECT sender FROM auth_results WHERE message_id = ?1")?
        .query_row([message.0], |row| row.get(0))
        .optional()?
        .unwrap_or_default())
}

fn only_sender(envelope: &Envelope) -> String {
    match envelope.from.as_slice() {
        [sender] => sender.email.trim().to_lowercase(),
        _ => String::new(),
    }
}

fn words(kept: &str) -> Vec<String> {
    kept.split_whitespace().map(str::to_owned).collect()
}

fn oldest_record(now: SystemTime) -> u64 {
    unix_seconds(now).saturating_sub(RECORDS_KEPT.as_secs())
}

fn from_unix(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}
