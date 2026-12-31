use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{Address, Envelope, MailboxRole, holds_junk, is_automated};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

use crate::messages::{FIRST_COPY, PURPOSE, decode_addresses, parse_role, unix_seconds};
use crate::{Result, Store, address_book, trust};

const COUNTED_KEY_LEN: usize = 16;
/// What the keys of messages sent from here begin with, beside `S` and `R` for those counted as sent and received.
const SENT_HERE: char = 'H';
/// How fast a sighting of a contact fades from its rank: it counts half as much after this long,
/// so the people written to lately come before those written to often long ago.
const HALF_LIFE_SECS: f64 = 30.0 * 24.0 * 3600.0;
/// A message sent to a contact counts for this many received from it.
const SENT_WEIGHT: f64 = 2.0;
/// [`Store::suggest`]'s query, read in rank order from the `contacts_rank` index alone.
const SUGGEST: &str = "SELECT name, address FROM contacts
     WHERE words GLOB ?1 AND (sent_count > 0 OR bulk IS NOT 1)
     ORDER BY sent_count > 0 DESC, rank DESC, address LIMIT ?2";

/// Someone the user has mailed with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    /// The name on the last mail that gave one.
    pub name: Option<String>,
    /// The date of the last mail from them; `None` if they never wrote, or it isn't known.
    pub wrote_at: Option<SystemTime>,
}

#[derive(Clone, Copy)]
enum Direction {
    Sent,
    Received,
}

impl Store {
    /// Counts `recipients` of the sent message `message_id` as sent-to at `at`, and suggests
    /// them again if they were forgotten. A message is counted once however often it is recorded
    /// or synced, so the copy that later arrives in Sent does not count again. `message_id` may
    /// be given with or without angle brackets, and matches the synced copy either way.
    pub fn record_sent(&mut self, message_id: &str, recipients: &[Address], at: SystemTime) -> Result<()> {
        let tx = self.write()?;
        for recipient in distinct(recipients) {
            tx.prepare_cached("DELETE FROM forgotten_contacts WHERE address = ?1")?
                .execute([recipient.email.trim().to_lowercase()])?;
        }
        if first_count(&tx, Direction::Sent, Some(message_id), &Envelope::default())? {
            for recipient in distinct(recipients) {
                record(&tx, recipient, Direction::Sent, at, false)?;
            }
        }
        count_once(
            &tx,
            &counted_key(SENT_HERE, Some(message_id), &Envelope::default()),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Up to `limit` known addresses whose address or any word of whose name starts with
    /// `prefix`, ignoring case. Those in the address book come first, then those sent to, then
    /// those only received from; within each, the more often and the more lately seen first
    /// ([`rank`]). Senders seen only in bulk or no-reply mail come up only once sent to.
    pub fn suggest(&self, prefix: &str, limit: usize) -> Result<Vec<Address>> {
        let prefix = prefix.trim().to_lowercase();
        if prefix.is_empty() {
            return Ok(Vec::new());
        }
        let glob = glob_containing_word_start(&prefix);
        let mut found: Vec<Address> = Vec::new();
        for sql in [address_book::SUGGEST, SUGGEST] {
            let mut stmt = self.conn.prepare_cached(sql)?;
            let rows = stmt.query_map(params![glob, limit], |row| {
                Ok(Address {
                    name: row.get(0)?,
                    email: row.get(1)?,
                })
            })?;
            for address in rows {
                let address = address?;
                if found.len() < limit
                    && !found
                        .iter()
                        .any(|had| had.email.eq_ignore_ascii_case(&address.email))
                {
                    found.push(address);
                }
            }
        }
        Ok(found)
    }

    /// Who `email` is, if it is a contact.
    pub fn contact(&self, email: &str) -> Result<Option<Contact>> {
        Ok(self
            .conn
            .prepare_cached("SELECT name, wrote_at FROM contacts WHERE address = ?1")?
            .query_row([email.trim().to_lowercase()], |row| {
                Ok(Contact {
                    name: row.get(0)?,
                    wrote_at: row
                        .get::<_, Option<u64>>(1)?
                        .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
                })
            })
            .optional()?)
    }

    /// Stops suggesting `email`. Mail synced later doesn't bring it back; sending to it does. One the user
    /// removed from those they know stays removed.
    pub fn forget_contact(&mut self, email: &str) -> Result<()> {
        let email = email.trim().to_lowercase();
        let tx = self.write()?;
        let removed = trust::is_removed(&tx, &email)?;
        tx.execute("DELETE FROM contacts WHERE address = ?1", [&email])?;
        if removed {
            trust::mark_removed(&tx, &email)?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO forgotten_contacts (address) VALUES (?1)",
            [&email],
        )?;
        trust::retier(&tx, &email)?;
        tx.commit()?;
        Ok(())
    }

    /// Whether mail from `email` loads its remote content without asking.
    pub fn loads_remote_content(&self, email: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM remote_content_senders WHERE address = ?1")?
            .exists([email.trim().to_lowercase()])?)
    }

    /// Loads remote content in mail from `email` from now on, or with `load` false asks again.
    pub fn set_loads_remote_content(&mut self, email: &str, load: bool) -> Result<()> {
        let sql = if load {
            "INSERT OR IGNORE INTO remote_content_senders (address) VALUES (?1)"
        } else {
            "DELETE FROM remote_content_senders WHERE address = ?1"
        };
        self.conn.execute(sql, [email.trim().to_lowercase()])?;
        Ok(())
    }
}

/// Brings the contacts of a store from before their [`rank`] and bulk mark up to date: moves
/// sightings dated in the future to now, ranks each contact from its counts as if every sighting
/// were its last, then counts every stored message as sync would have, since messages stored
/// before contacts were counted at all never were. A message already counted is not counted
/// again. Stored messages don't say whether they came from a list, so the next mail from a
/// contact only ever received from decides whether it is bulk.
pub(crate) fn backfill(tx: &Transaction) -> Result<()> {
    tx.execute(
        "UPDATE contacts SET last_seen = min(last_seen, ?1)",
        [unix_seconds(SystemTime::now())],
    )?;
    let ranked: Vec<(String, u64, u32, u32)> = tx
        .prepare("SELECT address, last_seen, sent_count, received_count FROM contacts")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (address, last_seen, sent, received) in ranked {
        let sightings = f64::from(sent) * SENT_WEIGHT + f64::from(received);
        let rank = last_seen as f64 / HALF_LIFE_SECS + sightings.max(1.0).log2();
        let automated = is_automated(&Address {
            name: None,
            email: address.clone(),
        });
        tx.execute(
            "UPDATE contacts SET rank = ?2, bulk = ?3 WHERE address = ?1",
            params![address, rank, automated],
        )?;
    }
    let mut stmt = tx.prepare(&format!(
        "SELECT m.sender, m.recipients, m.cc, m.subject, m.date, m.message_id, {PURPOSE}, b.name
         FROM messages m {FIRST_COPY} JOIN mailboxes b ON b.id = c.mailbox_id"
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let envelope = Envelope {
            from: decode_addresses(&row.get::<_, String>(0)?),
            to: decode_addresses(&row.get::<_, String>(1)?),
            cc: decode_addresses(&row.get::<_, String>(2)?),
            subject: row.get(3)?,
            date: row
                .get::<_, Option<u64>>(4)?
                .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
            message_id: row.get(5)?,
            ..Envelope::default()
        };
        let role = row.get::<_, Option<String>>(6)?;
        let name: String = row.get(7)?;
        record_envelope(tx, (&name, role.as_deref().and_then(parse_role)), &envelope)?;
    }
    tx.execute(
        "UPDATE contacts SET bulk = NULL WHERE bulk = 0 AND sent_count = 0",
        [],
    )?;
    Ok(())
}

/// Fills in when each contact last wrote, for a store from before that was kept. For those the user also
/// wrote to it comes from the stored mail, and stays unknown when none of theirs is left.
pub(crate) fn backfill_wrote_at(tx: &Transaction) -> Result<()> {
    tx.execute(
        "UPDATE contacts SET wrote_at = last_seen WHERE sent_count = 0",
        [],
    )?;
    let mut last_mail: HashMap<String, Option<u64>> = tx
        .prepare("SELECT address FROM contacts WHERE sent_count > 0 AND received_count > 0")?
        .query_map([], |row| Ok((row.get(0)?, None)))?
        .collect::<rusqlite::Result<_>>()?;
    if last_mail.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare(&format!(
        "SELECT m.sender, min(coalesce(m.date, 0), ?1), {PURPOSE}, b.name
         FROM messages m {FIRST_COPY} JOIN mailboxes b ON b.id = c.mailbox_id"
    ))?;
    let mut rows = stmt.query([unix_seconds(SystemTime::now())])?;
    while let Some(row) = rows.next()? {
        let role = row.get::<_, Option<String>>(2)?;
        if holds_junk(&row.get::<_, String>(3)?, role.as_deref().and_then(parse_role)) {
            continue;
        }
        let date: u64 = row.get(1)?;
        for sender in decode_addresses(&row.get::<_, String>(0)?) {
            if let Some(last) = last_mail.get_mut(&sender.email.trim().to_lowercase()) {
                *last = (*last).max(Some(date));
            }
        }
    }
    let mut update = tx.prepare("UPDATE contacts SET wrote_at = ?2 WHERE address = ?1")?;
    for (address, last) in last_mail {
        update.execute(params![address, last])?;
    }
    Ok(())
}

fn glob_containing_word_start(prefix: &str) -> String {
    let mut pattern = String::from("* ");
    for c in prefix.chars() {
        match c {
            '*' | '?' | '[' => {
                pattern.push('[');
                pattern.push(c);
                pattern.push(']');
            }
            _ => pattern.push(c),
        }
    }
    pattern.push('*');
    pattern
}

/// Records whom `envelope` is from, or whom the user sent it to, when it comes from the mailbox
/// called `name` with `role`.
pub(crate) fn record_envelope(
    tx: &Transaction,
    (name, role): (&str, Option<MailboxRole>),
    envelope: &Envelope,
) -> Result<()> {
    let at = envelope.date.unwrap_or(UNIX_EPOCH);
    let message_id = envelope.message_id.as_deref();
    match role {
        Some(MailboxRole::Drafts | MailboxRole::Trash) => {}
        _ if holds_junk(name, role) => {}
        _ if role == Some(MailboxRole::Sent) || sent_by_own_identity(tx, envelope)? => {
            if first_count(tx, Direction::Sent, message_id, envelope)? {
                for recipient in distinct(envelope.to.iter().chain(&envelope.cc)) {
                    record(tx, recipient, Direction::Sent, at, false)?;
                }
            }
            // Anyone can write a message that says it is from the user.
            if role == Some(MailboxRole::Sent) {
                trust::answered_before(tx, envelope)?;
            }
        }
        _ => {
            if first_count(tx, Direction::Received, message_id, envelope)? {
                for sender in &envelope.from {
                    let bulk = envelope.marks.sent_in_bulk() || is_automated(sender);
                    record(tx, sender, Direction::Received, at, bulk)?;
                }
            }
        }
    }
    Ok(())
}

fn first_count(
    tx: &Transaction,
    direction: Direction,
    message_id: Option<&str>,
    envelope: &Envelope,
) -> Result<bool> {
    let prefix = match direction {
        Direction::Sent => 'S',
        Direction::Received => 'R',
    };
    count_once(tx, &counted_key(prefix, message_id, envelope))
}

/// Whether [`Store::record_sent`] recorded `message_id`: it was sent from here, not from another app.
pub(crate) fn is_sent_here(tx: &Transaction, message_id: &str) -> Result<bool> {
    let key = counted_key(SENT_HERE, Some(message_id), &Envelope::default());
    Ok(tx
        .prepare_cached("SELECT 1 FROM counted_messages WHERE key = ?1")?
        .exists([key])?)
}

fn count_once(tx: &Transaction, key: &[u8]) -> Result<bool> {
    let added = tx
        .prepare_cached("INSERT OR IGNORE INTO counted_messages (key) VALUES (?1)")?
        .execute([key])?;
    Ok(added > 0)
}

fn counted_key(prefix: char, message_id: Option<&str>, envelope: &Envelope) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update([prefix as u8]);
    match message_id {
        Some(id) => {
            hash.update(b"<");
            hash.update(id.trim().trim_matches(['<', '>']).trim().as_bytes());
        }
        None => {
            hash.update(b"#");
            let secs = envelope
                .date
                .and_then(|d| d.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            hash.update(format!(
                "{secs:?}\n{}",
                envelope.subject.as_deref().unwrap_or("").trim()
            ));
            for list in [&envelope.from, &envelope.to, &envelope.cc] {
                hash.update(b"\n|");
                for address in list {
                    hash.update(address.email.trim().to_lowercase());
                    hash.update(b"\n");
                }
            }
        }
    }
    hash.finalize()[..COUNTED_KEY_LEN].to_vec()
}

fn distinct<'a>(addresses: impl IntoIterator<Item = &'a Address>) -> Vec<&'a Address> {
    let mut seen = HashSet::new();
    addresses
        .into_iter()
        .filter(|a| seen.insert(a.email.trim().to_lowercase()))
        .collect()
}

pub(crate) fn is_own_address(conn: &Connection, email: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM identities WHERE lower(email) = ?1)")?
        .query_row([email], |row| row.get(0))?)
}

pub(crate) fn is_forgotten(tx: &Transaction, email: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM forgotten_contacts WHERE address = ?1)")?
        .query_row([email], |row| row.get(0))?)
}

fn sent_by_own_identity(tx: &Transaction, envelope: &Envelope) -> Result<bool> {
    for sender in &envelope.from {
        if is_own_address(tx, &sender.email.trim().to_lowercase())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A sighting at `at`, which counts no later than now: a Date in the future would otherwise keep
/// a contact on top, and its name in place, for good. `bulk`: seen in mailing-list, bulk or
/// no-reply mail; a contact stays bulk until mail comes from it that isn't, or it is sent to,
/// and one not known to be either becomes what this sighting says.
fn record(
    tx: &Transaction,
    address: &Address,
    direction: Direction,
    at: SystemTime,
    bulk: bool,
) -> Result<()> {
    let email = address.email.trim().to_lowercase();
    if email.is_empty() || is_own_address(tx, &email)? || is_forgotten(tx, &email)? {
        return Ok(());
    }
    let name = address.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let words = format!(" {} {email}", name.map_or_default(str::to_lowercase));
    let at = unix_seconds(at.min(SystemTime::now()));
    let (sent, received, wrote_at, weight) = match direction {
        Direction::Sent => (1, 0, None, SENT_WEIGHT),
        Direction::Received => (0, 1, Some(at), 1.0),
    };
    let sighting = at as f64 / HALF_LIFE_SECS + weight.log2();
    let earlier: Option<f64> = tx
        .prepare_cached("SELECT rank FROM contacts WHERE address = ?1")?
        .query_row([&email], |row| row.get(0))
        .optional()?;
    tx.prepare_cached(
        "INSERT INTO contacts (address, name, words, last_seen, sent_count, received_count, bulk, rank,
             wrote_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (address) DO UPDATE SET
             name = IIF(?2 IS NOT NULL AND (name IS NULL OR ?4 >= last_seen), ?2, name),
             words = IIF(?2 IS NOT NULL AND (name IS NULL OR ?4 >= last_seen), ?3, words),
             last_seen = max(last_seen, ?4),
             sent_count = sent_count + ?5,
             received_count = received_count + ?6,
             bulk = coalesce(min(bulk, ?7), ?7),
             rank = ?8,
             wrote_at = coalesce(max(wrote_at, ?9), wrote_at, ?9)",
    )?
    .execute(params![
        email,
        name,
        words,
        at,
        sent,
        received,
        bulk,
        earlier.map_or(sighting, |earlier| rank(earlier, sighting)),
        wrote_at
    ])?;
    Ok(())
}

/// A contact's rank with one more sighting: the base-2 log of the sum of `2^(t / half-life)`
/// over its sightings at times `t`, each sent-to counting [`SENT_WEIGHT`] times. Ordering by it
/// orders by frequency faded by age, whatever the time now, so the order can be indexed. Kept
/// as a log so it doesn't overflow.
fn rank(earlier: f64, sighting: f64) -> f64 {
    let (high, low) = if earlier > sighting {
        (earlier, sighting)
    } else {
        (sighting, earlier)
    };
    high + (low - high).exp2().ln_1p() / std::f64::consts::LN_2
}

#[cfg(test)]
mod tests {
    use engine::{
        Account, AccountId, Flags, Identities, Identity, Mailbox, MailboxId, MessageSummary, Protocol,
        TlsMode, Uid,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::tests::median;
    use crate::{KeySource, TestKey, query_plan};

    fn store(dir: &TempDir) -> Store {
        Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap()
    }

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn person(name: &str, email: &str) -> Address {
        Address {
            name: (!name.is_empty()).then(|| name.to_owned()),
            email: email.to_owned(),
        }
    }

    #[test]
    fn a_sender_loads_remote_content_once_allowed_whatever_the_case() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let before = store.loads_remote_content("news@example.com").unwrap();
        store.set_loads_remote_content("News@Example.com", true).unwrap();
        assert_eq!(
            (before, store.loads_remote_content(" news@example.COM").unwrap()),
            (false, true)
        );
    }

    #[test]
    fn a_sender_asks_again_once_disallowed() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        store.set_loads_remote_content("news@example.com", true).unwrap();
        store.set_loads_remote_content("news@example.com", false).unwrap();
        assert!(!store.loads_remote_content("news@example.com").unwrap());
    }

    fn emails(found: Vec<Address>) -> Vec<String> {
        found.into_iter().map(|a| a.email).collect()
    }

    fn mailbox(store: &mut Store, name: &str, role: Option<MailboxRole>) -> MailboxId {
        if store.accounts().unwrap().is_empty() {
            let identity = Identity {
                name: None,
                email: "me@example.com".into(),
                reply_to: None,
                signature: String::new(),
            };
            store
                .save_account(&Account {
                    id: AccountId(1),
                    name: None,
                    protocol: Protocol::Imap,
                    host: "localhost".into(),
                    port: 993,
                    tls: TlsMode::Implicit,
                    username: "me".into(),
                    smtp: engine::SmtpServer::named_like("localhost", "me"),
                    identities: Identities::new(identity),
                    oauth: None,
                })
                .unwrap();
        }
        let mailbox = Mailbox {
            name: name.into(),
            delimiter: None,
            role,
            spare_role: None,
            sync: None,
        };
        store.save_mailbox(AccountId(1), &mailbox).unwrap()
    }

    fn message(uid: u32, from: Address, to: Vec<Address>, date: u64) -> MessageSummary {
        MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                from: vec![from],
                to,
                date: Some(at(date)),
                ..Envelope::default()
            },
            modseq: None,
        }
    }

    #[test]
    fn a_repeated_recipient_counts_once_per_message() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let ada = person("Ada", "ada@example.com");
        let ada_again = person("", " ADA@example.com ");
        store
            .record_sent("m1", &[ada.clone(), ada_again.clone()], at(1))
            .unwrap();
        let sent = mailbox(&mut store, "Sent", Some(MailboxRole::Sent));
        let mut msg = message(1, person("", "me@example.com"), vec![ada], 2);
        msg.envelope.cc = vec![ada_again];
        store.add_messages(sent, &[msg]).unwrap();
        let count: i64 = store
            .conn
            .query_row(
                "SELECT sent_count FROM contacts WHERE address = 'ada@example.com'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn matches_prefixes_of_name_words_and_addresses_literally_ignoring_case() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let people = [
            person("Ada Lovelace", "Ada@Example.com"),
            person("[x]", "br@example.com"),
            person("Émile Zola", "emile@example.com"),
            person("Müller, Jürgen", "jm@example.com"),
            person("Ørsted", "hco@example.com"),
            person("李雷", "lilei@example.cn"),
        ];
        store.record_sent("m", &people, at(1)).unwrap();
        for (prefix, found) in [
            ("ada", "ada@example.com"),
            ("ADA", "ada@example.com"),
            ("love", "ada@example.com"),
            ("Lovelace", "ada@example.com"),
            ("ada@ex", "ada@example.com"),
            ("ada lo", "ada@example.com"),
            ("[x", "br@example.com"),
            ("émi", "emile@example.com"),
            ("ÉMI", "emile@example.com"),
            ("jürg", "jm@example.com"),
            ("MÜL", "jm@example.com"),
            ("ørs", "hco@example.com"),
            ("李", "lilei@example.cn"),
        ] {
            assert_eq!(emails(store.suggest(prefix, 5).unwrap()), [found], "{prefix}");
        }
        for prefix in ["vela", "example.com", "", "*", "a?a", "a*", "[a-z]"] {
            assert!(store.suggest(prefix, 5).unwrap().is_empty(), "{prefix}");
        }
    }

    #[test]
    fn a_contact_says_who_they_are_and_when_they_wrote() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let me = person("", "me@example.com");
        let mail = [
            message(1, person("Sam", "Sam@example.com"), vec![me.clone()], 100),
            message(2, person("Sam Old", "sam@example.com"), vec![me], 50),
        ];
        store.add_messages(inbox, &mail).unwrap();
        store
            .record_sent(
                "1",
                &[person("Ada", "ada@example.com"), person("Sam", "sam@example.com")],
                at(900),
            )
            .unwrap();
        let contact = |name: &str, wrote_at| {
            Some(Contact {
                name: Some(name.to_owned()),
                wrote_at,
            })
        };
        assert_eq!(
            ["SAM@example.com", "ada@example.com", "no@example.com"]
                .map(|email| store.contact(email).unwrap()),
            [contact("Sam", Some(at(100))), contact("Ada", None), None]
        );
    }

    #[test]
    fn sent_to_ranks_above_received_from_however_recent() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let sent = mailbox(&mut store, "Sent", Some(MailboxRole::Sent));
        let me = person("", "me@example.com");
        let recent = message(1, person("Sam Recent", "sam@example.com"), vec![me.clone()], 900);
        store.add_messages(inbox, &[recent]).unwrap();
        let old = message(1, me, vec![person("Sal Old", "sal@example.com")], 10);
        store.add_messages(sent, &[old]).unwrap();
        assert_eq!(
            emails(store.suggest("sa", 5).unwrap()),
            ["sal@example.com", "sam@example.com"]
        );
    }

    #[test]
    fn more_sent_ranks_higher_then_recency() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let often = person("", "x-often@example.com");
        store
            .record_sent("1", std::slice::from_ref(&often), at(1))
            .unwrap();
        store.record_sent("2", &[often], at(2)).unwrap();
        store
            .record_sent("3", &[person("", "x-old@example.com")], at(5))
            .unwrap();
        store
            .record_sent("4", &[person("", "x-new@example.com")], at(9))
            .unwrap();
        assert_eq!(
            emails(store.suggest("x", 5).unwrap()),
            ["x-often@example.com", "x-new@example.com", "x-old@example.com"]
        );
    }

    #[test]
    fn received_from_ranks_by_recency() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let me = person("", "me@example.com");
        let messages = [
            message(1, person("", "x-older@example.com"), vec![me.clone()], 10),
            message(2, person("", "x-newer@example.com"), vec![me], 20),
        ];
        store.add_messages(inbox, &messages).unwrap();
        assert_eq!(
            emails(store.suggest("x", 5).unwrap()),
            ["x-newer@example.com", "x-older@example.com"]
        );
    }

    #[test]
    fn latest_name_wins_and_an_unnamed_sighting_keeps_it() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        for (name, secs) in [("Bob", 1), ("Robert Smith", 2), ("", 3), ("Stale", 1)] {
            store
                .record_sent(name, &[person(name, "bob@example.com")], at(secs))
                .unwrap();
        }
        let found = store.suggest("rob", 5).unwrap();
        assert_eq!(found, [person("Robert Smith", "bob@example.com")]);
        assert!(store.suggest("stale", 5).unwrap().is_empty());
    }

    #[test]
    fn drafts_trash_and_junk_are_not_counted_with_a_role_or_without() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let mut mailboxes = [
            ("Drafts", Some(MailboxRole::Drafts)),
            ("Trash", Some(MailboxRole::Trash)),
            ("Spam", Some(MailboxRole::Junk)),
            ("Junk", None),
        ]
        .map(|(name, role)| mailbox(&mut store, name, role))
        .to_vec();
        let second_trash = Mailbox {
            name: "Deleted Items".into(),
            delimiter: None,
            role: None,
            spare_role: Some(MailboxRole::Trash),
            sync: None,
        };
        mailboxes.push(store.save_mailbox(AccountId(1), &second_trash).unwrap());
        for mailbox in mailboxes {
            let from = person("", "spam@example.com");
            let summary = message(1, from, vec![person("", "x@example.com")], 1);
            store.add_messages(mailbox, &[summary]).unwrap();
            let contacts: u32 = store
                .conn
                .query_row("SELECT COUNT(*) FROM contacts", [], |row| row.get(0))
                .unwrap();
            assert_eq!(contacts, 0, "{mailbox:?}");
        }
    }

    #[test]
    fn a_second_copy_of_a_message_is_not_counted_again() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let archive = mailbox(&mut store, "Archive", Some(MailboxRole::Archive));
        let mut summary = message(1, person("", "a@example.com"), vec![], 1);
        summary.envelope.message_id = Some("one@example.com".into());
        store.add_messages(inbox, std::slice::from_ref(&summary)).unwrap();
        store.add_messages(archive, &[summary]).unwrap();
        let count: u32 = store
            .conn
            .query_row("SELECT received_count FROM contacts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    fn count(store: &Store, column: &str, address: &str) -> u32 {
        store
            .conn
            .query_row(
                &format!("SELECT {column} FROM contacts WHERE address = ?1"),
                [address],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn a_new_uid_validity_and_a_resync_do_not_count_again() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let mut with_id = message(1, person("", "a@example.com"), vec![], 1);
        with_id.envelope.message_id = Some("one@example.com".into());
        let without_id = message(2, person("", "b@example.com"), vec![], 2);
        let messages = [with_id, without_id];
        store.add_messages(inbox, &messages).unwrap();
        let reset = Mailbox {
            name: "INBOX".into(),
            delimiter: None,
            role: Some(MailboxRole::Inbox),
            spare_role: None,
            sync: Some(engine::SyncState {
                uid_validity: engine::UidValidity::new(7).unwrap(),
                uid_next: Uid::new(3).unwrap(),
                message_count: 2,
                highest_modseq: None,
            }),
        };
        store.save_mailbox(AccountId(1), &reset).unwrap();
        let reset = Mailbox {
            sync: Some(engine::SyncState {
                uid_validity: engine::UidValidity::new(8).unwrap(),
                ..reset.sync.unwrap()
            }),
            ..reset
        };
        store.save_mailbox(AccountId(1), &reset).unwrap();
        store.add_messages(inbox, &messages).unwrap();
        assert_eq!(count(&store, "received_count", "a@example.com"), 1);
        assert_eq!(count(&store, "received_count", "b@example.com"), 1);
    }

    #[test]
    fn a_sent_message_is_counted_once_across_record_sent_and_its_synced_copy() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let sent = mailbox(&mut store, "Sent", Some(MailboxRole::Sent));
        for (uid, id, copy_id) in [
            (1, "m1@example.com", "m1@example.com"),
            (2, "m2@example.com", "<m2@example.com>"),
        ] {
            let to = person("", &format!("to{uid}@example.com"));
            store.record_sent(id, std::slice::from_ref(&to), at(5)).unwrap();
            let mut copy = message(uid, person("", "me@example.com"), vec![to.clone()], 5);
            copy.envelope.message_id = Some(copy_id.into());
            store.add_messages(sent, &[copy]).unwrap();
            assert_eq!(count(&store, "sent_count", &to.email), 1, "{copy_id}");
        }
    }

    #[test]
    fn a_draft_moved_to_sent_counts_its_recipients() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let drafts = mailbox(&mut store, "Drafts", Some(MailboxRole::Drafts));
        let sent = mailbox(&mut store, "Sent", Some(MailboxRole::Sent));
        let mut draft = message(
            1,
            person("", "me@example.com"),
            vec![person("", "to@example.com")],
            5,
        );
        draft.envelope.message_id = Some("d@example.com".into());
        store.add_messages(drafts, std::slice::from_ref(&draft)).unwrap();
        store.add_messages(sent, &[draft]).unwrap();
        assert_eq!(count(&store, "sent_count", "to@example.com"), 1);
    }

    #[test]
    fn own_addresses_are_never_suggested_and_their_copies_count_recipients_as_sent() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let archive = mailbox(&mut store, "All Mail", Some(MailboxRole::Archive));
        let mut mine = message(
            1,
            person("Me Myself", "Me@Example.com"),
            vec![person("", "to@example.com"), person("", "me@example.com")],
            5,
        );
        mine.envelope.message_id = Some("own@example.com".into());
        store.add_messages(archive, &[mine]).unwrap();
        assert!(store.suggest("me", 5).unwrap().is_empty());
        assert_eq!(count(&store, "sent_count", "to@example.com"), 1);
        assert_eq!(count(&store, "received_count", "to@example.com"), 0);
    }

    #[test]
    fn a_message_without_an_id_is_counted_once_under_a_stable_key() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let summary = message(1, person("", "a@example.com"), vec![], 7);
        store.add_messages(inbox, std::slice::from_ref(&summary)).unwrap();
        let key: Vec<u8> = store
            .conn
            .query_row("SELECT key FROM counted_messages", [], |row| row.get(0))
            .unwrap();
        assert_eq!(key.len(), 16);
        let mut again = summary;
        again.uid = Uid::new(9).unwrap();
        store.add_messages(inbox, &[again]).unwrap();
        assert_eq!(count(&store, "received_count", "a@example.com"), 1);
    }

    #[test]
    fn a_forgotten_contact_stays_forgotten_through_a_resync_until_it_is_sent_to() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let me = person("", "me@example.com");
        let sam = person("Sam", "sam@example.com");
        let first = message(1, sam.clone(), vec![me.clone()], 10);
        store.add_messages(inbox, &[first]).unwrap();
        store
            .record_sent("1", std::slice::from_ref(&sam), at(11))
            .unwrap();
        store.forget_contact(" Sam@Example.com ").unwrap();
        let later = message(2, sam.clone(), vec![me], 20);
        store.add_messages(inbox, &[later]).unwrap();
        assert!(store.suggest("sam", 5).unwrap().is_empty());
        store.record_sent("2", &[sam], at(21)).unwrap();
        assert_eq!(emails(store.suggest("sam", 5).unwrap()), ["sam@example.com"]);
    }

    #[test]
    fn bulk_and_no_reply_senders_are_suggested_only_once_sent_to_or_after_personal_mail() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let me = person("", "me@example.com");
        let bulk = |uid, from| {
            let mut mail = message(uid, person("", from), vec![me.clone()], 10);
            mail.envelope.marks.unsubscribe = true;
            mail
        };
        let messages = [
            bulk(1, "x-list@example.com"),
            message(2, person("X Robot", "no-reply@example.com"), vec![me.clone()], 10),
            message(3, person("", "x-person@example.com"), vec![me.clone()], 10),
            bulk(4, "x-both@example.com"),
        ];
        store.add_messages(inbox, &messages).unwrap();
        assert_eq!(emails(store.suggest("x", 5).unwrap()), ["x-person@example.com"]);
        let personal = message(5, person("", "x-both@example.com"), vec![me.clone()], 20);
        store.add_messages(inbox, &[personal]).unwrap();
        store
            .record_sent("1", &[person("", "x-list@example.com")], at(20))
            .unwrap();
        assert_eq!(
            emails(store.suggest("x", 5).unwrap()),
            ["x-list@example.com", "x-both@example.com", "x-person@example.com"]
        );
    }

    #[test]
    fn written_to_lately_ranks_above_written_to_often_long_ago() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let now = SystemTime::now();
        let years_ago = now - Duration::from_secs(2 * 365 * 24 * 3600);
        let often = person("", "x-often@example.com");
        for i in 0..10 {
            store
                .record_sent(&format!("old{i}"), std::slice::from_ref(&often), years_ago)
                .unwrap();
        }
        let lately = person("", "x-lately@example.com");
        store
            .record_sent("new1", std::slice::from_ref(&lately), now)
            .unwrap();
        store.record_sent("new2", &[lately], now).unwrap();
        assert_eq!(
            emails(store.suggest("x", 5).unwrap()),
            ["x-lately@example.com", "x-often@example.com"]
        );
    }

    #[test]
    fn a_future_date_does_not_keep_its_name_from_later_mail() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", Some(MailboxRole::Inbox));
        let me = person("", "me@example.com");
        let future = unix_seconds(SystemTime::now()) + 10 * 365 * 24 * 3600;
        let spoofed = message(1, person("Spoof", "x-a@example.com"), vec![me.clone()], future);
        store.add_messages(inbox, &[spoofed]).unwrap();
        let now = unix_seconds(SystemTime::now()) + 1;
        let genuine = message(2, person("Real Name", "x-a@example.com"), vec![me.clone()], now);
        let other = message(3, person("", "x-b@example.com"), vec![me], now);
        store.add_messages(inbox, &[genuine, other]).unwrap();
        let found = store.suggest("x", 5).unwrap();
        assert_eq!(found[0], person("Real Name", "x-a@example.com"));
    }

    #[test]
    fn suggesting_reads_the_rank_index_in_order() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir);
        assert_eq!(
            query_plan(&store, SUGGEST, params!["x*", 8]),
            ["SCAN contacts USING COVERING INDEX contacts_rank"]
        );
    }

    #[test]
    fn perf_suggests_among_20000_contacts() {
        let dir = TempDir::new().unwrap();
        let mut store =
            Store::open_with_large_cache(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        let people: Vec<Address> = (0..20_000)
            .map(|i| person(&format!("Person Number{i}"), &format!("user{i}@example.com")))
            .collect();
        store.record_sent("m", &people, at(2)).unwrap();
        store
            .record_sent("last", &[person("Zed Zzyzx", "zed@example.com")], at(1))
            .unwrap();
        for (prefix, expected) in [("number1", 8), ("qqq", 0), ("zzy", 1)] {
            assert_eq!(store.suggest(prefix, 8).unwrap().len(), expected, "{prefix}");
            let took = median(9, || store.suggest(prefix, 8).unwrap());
            eprintln!("{prefix}: median {took:?}");
            assert!(took < Duration::from_millis(20), "{prefix}: median {took:?}");
        }
    }
}
