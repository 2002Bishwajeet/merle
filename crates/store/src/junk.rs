//! What the junk filter learned (#164), and the mail it has yet to judge.

use std::collections::{HashMap, HashSet};

use engine::{
    AccountId, Action, Envelope, JUNK_ABOVE, JunkStore, Learned, MailKey, MailboxId, MessageId, Messages,
    NOT_JUNK, Uid, UidValidity, header_fields, holds_junk, junk_score, junk_tokens, server_verdict,
};
use mail_mime::ParsedMessage;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::messages::{PURPOSE, flags_from, in_junk, inflated_body, load, non_zero, parse_role};
use crate::outbox::queue_in;
use crate::{Error, Result, Store};

/// Past this many words an account forgets those it saw least: at about 40 bytes each, 2 MB. For the
/// categories, a word counts once in each tab.
const MAX_TOKENS: usize = 50_000;
/// The word that counts messages rather than a word in them.
pub(crate) const MESSAGES: &str = "";

/// What the user marks messages, for a filter to learn from.
pub(crate) struct Lessons {
    /// The table of what each message was `marked`, what was `learned` from it so far, and the
    /// `tokens` counted for that.
    pub(crate) marks: &'static str,
    /// Where the words of messages with a mark are counted.
    pub(crate) counter: fn(&str) -> Option<Counter>,
    /// Whether to learn from messages with a mark, or only to keep the mark.
    pub(crate) learns: fn(&Connection, &str) -> Result<bool>,
    pub(crate) tokens: fn(&Envelope, &str) -> Vec<String>,
    /// How many of the messages last given each mark to remember, all if `None`. Then `marks` numbers
    /// them by `lesson`, which one it forgot or passed over for newer ones keeps, without `tokens`.
    pub(crate) newest: Option<usize>,
}

/// Counts in how many messages each word was seen.
#[derive(Clone, Copy)]
pub(crate) enum Counter {
    /// A column of `junk_tokens`.
    Column(&'static str),
    /// The rows of `category_words` of a tab, by its [id](crate::tabs::id).
    Tab(u32),
}

const JUNK_LESSONS: Lessons = Lessons {
    marks: "junk_marks",
    counter: |mark| Some(Counter::Column(if mark == "1" { "junk" } else { "good" })),
    learns: |_, _| Ok(true),
    tokens: junk_tokens,
    newest: None,
};

impl JunkStore for Store {
    fn junk_wanted(&mut self, account: AccountId) -> engine::Result<Vec<MessageId>> {
        Ok(wanted(self, account)?)
    }

    fn junk_copy(&self, message: MessageId) -> engine::Result<Option<Messages>> {
        Ok(junk_copy(&self.conn, message)?)
    }

    fn judge_junk(&mut self, message: MessageId) -> engine::Result<Vec<MailKey>> {
        Ok(judge(self, message)?)
    }

    fn keep_in_inbox(&mut self, message: MessageId) -> engine::Result<()> {
        self.conn
            .execute("UPDATE messages SET junk_due = 0 WHERE id = ?1", [message.0])
            .map_err(Error::from)?;
        Ok(())
    }
}

/// How an account tells junk.
struct Judge {
    filters: bool,
    trusts_server: bool,
}

impl Judge {
    /// `filters` only once the filter has learned enough to judge by.
    fn of(conn: &Connection, account: AccountId) -> Result<Judge> {
        let (filter, trusts_server) = conn
            .query_row(
                "SELECT filter, trust_server FROM junk_accounts WHERE account_id = ?1",
                [account.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or((true, false));
        Ok(Judge {
            filters: filter && learned(conn, account, MESSAGES)?.is_enough(),
            trusts_server,
        })
    }
}

fn wanted(store: &mut Store, account: AccountId) -> Result<Vec<MessageId>> {
    store.learn_junk_marks(account)?;
    let tx = store.write()?;
    let judge = Judge::of(&tx, account)?;
    tx.execute(
        "UPDATE messages SET junk_due = 0 WHERE account_id = ?1 AND junk_due AND NOT (?2 AND EXISTS (
             SELECT 1 FROM mailbox_messages c JOIN mailboxes b ON b.id = c.mailbox_id
             WHERE c.message_id = messages.id AND c.uid IS NOT NULL AND b.role = 'inbox'))",
        params![account.0, judge.filters || judge.trusts_server],
    )?;
    let due = tx
        .prepare_cached("SELECT id FROM messages WHERE account_id = ?1 AND junk_due ORDER BY id")?
        .query_map([account.0], |row| Ok(MessageId(row.get(0)?)))?
        .collect::<rusqlite::Result<_>>()?;
    tx.commit()?;
    Ok(due)
}

/// Reads and scores the message before it takes the write lock, which the UI thread waits for.
fn judge(store: &mut Store, message: MessageId) -> Result<Vec<MailKey>> {
    let conn = &store.conn;
    let due: Option<(AccountId, u32)> = conn
        .query_row(
            "SELECT account_id, junk_due FROM messages WHERE id = ?1 AND junk_due",
            [message.0],
            |row| Ok((AccountId(row.get(0)?), row.get(1)?)),
        )
        .optional()?;
    let Some((account, from)) = due else {
        return Ok(Vec::new());
    };
    let junk = new_copies(conn, message, from)?.is_some() && is_junk(conn, account, message)?;
    let tx = store.write()?;
    let still_due = tx.execute(
        "UPDATE messages SET junk_due = 0 WHERE id = ?1 AND junk_due = ?2",
        params![message.0, from],
    )?;
    let copies = match still_due > 0 && junk {
        true => new_copies(&tx, message, from)?,
        false => None,
    };
    let mut moved = Vec::new();
    if let Some((mailbox, messages)) = copies {
        moved.extend(messages.uids.iter().map(|&uid| MailKey {
            account,
            mailbox,
            uid,
        }));
        queue_in(&tx, account, &Action::Junk { messages, junk: true })?;
    }
    tx.commit()?;
    Ok(moved)
}

/// The copies of `message` in the Inbox at the UID `from` or past it. `None` when there are none,
/// or the user has read one or called the message not junk.
fn new_copies(conn: &Connection, message: MessageId, from: u32) -> Result<Option<(MailboxId, Messages)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT b.id, b.name, b.uid_validity, c.uid, c.flags, c.keywords FROM mailbox_messages c
         JOIN mailboxes b ON b.id = c.mailbox_id
         WHERE c.message_id = ?1 AND b.role = 'inbox' AND c.uid >= ?2 AND b.uid_validity IS NOT NULL
         AND NOT EXISTS (SELECT 1 FROM junk_marks WHERE message_id = ?1 AND marked = 0)
         ORDER BY c.uid",
    )?;
    let mut rows = stmt.query(params![message.0, from])?;
    let mut copies: Option<(MailboxId, Messages)> = None;
    while let Some(row) = rows.next()? {
        let flags = flags_from(row.get(4)?, &row.get::<_, String>(5)?);
        if flags.seen || flags.keywords.iter().any(|k| k.eq_ignore_ascii_case(NOT_JUNK)) {
            return Ok(None);
        }
        let uid = non_zero(Uid::new(row.get(3)?))?;
        match &mut copies {
            Some((_, messages)) => messages.uids.push(uid),
            None => {
                let messages = Messages {
                    mailbox: row.get(1)?,
                    uid_validity: non_zero(UidValidity::new(row.get(2)?))?,
                    uids: vec![uid],
                };
                copies = Some((MailboxId(row.get(0)?), messages));
            }
        }
    }
    Ok(copies)
}

fn is_junk(conn: &Connection, account: AccountId, message: MessageId) -> Result<bool> {
    let Some(stored) = load(conn, message)? else {
        return Ok(false);
    };
    if wrote_to_sender(conn, &stored.envelope)? {
        return Ok(false);
    }
    if in_junk(conn, message.0)? {
        return Ok(true);
    }
    let Some(raw) = inflated_body(conn, message)? else {
        return Ok(false);
    };
    let judge = Judge::of(conn, account)?;
    if judge.trusts_server
        && let Some(junk) = server_verdict(&header_fields(&raw))
    {
        return Ok(junk);
    }
    if !judge.filters {
        return Ok(false);
    }
    let words: Vec<Learned> = junk_tokens(&stored.envelope, &readable(&mail_mime::parse(&raw)))
        .iter()
        .map(|token| learned(conn, account, token))
        .collect::<Result<_>>()?;
    Ok(junk_score(learned(conn, account, MESSAGES)?, &words) > JUNK_ABOVE)
}

fn junk_copy(conn: &Connection, message: MessageId) -> Result<Option<Messages>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT b.name, {PURPOSE}, b.uid_validity, c.uid FROM mailbox_messages c
         JOIN mailboxes b ON b.id = c.mailbox_id
         WHERE c.message_id = ?1 AND c.uid IS NOT NULL AND b.uid_validity IS NOT NULL"
    ))?;
    let mut rows = stmt.query([message.0])?;
    while let Some(row) = rows.next()? {
        let (mailbox, role): (String, Option<String>) = (row.get(0)?, row.get(1)?);
        if holds_junk(&mailbox, role.as_deref().and_then(parse_role)) {
            return Ok(Some(Messages {
                mailbox,
                uid_validity: non_zero(UidValidity::new(row.get(2)?))?,
                uids: vec![non_zero(Uid::new(row.get(3)?))?],
            }));
        }
    }
    Ok(None)
}

/// Whether the user ever wrote to the sender.
pub(crate) fn wrote_to_sender(conn: &Connection, envelope: &Envelope) -> Result<bool> {
    for sender in &envelope.from {
        if wrote_to(conn, &sender.email.trim().to_lowercase())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the user ever wrote to `address`, in lower case. Being in the contacts isn't enough:
/// whoever writes to the user is.
pub(crate) fn wrote_to(conn: &Connection, address: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM contacts WHERE address = ?1 AND sent_count > 0")?
        .exists([address])?)
}

/// Notes that the user marked `message` junk or good, for [`Store::learn_junk_marks`] to learn
/// from.
pub(crate) fn note_mark(tx: &Transaction, message: u64, junk: bool) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO junk_marks (message_id, marked) VALUES (?1, ?2)
         ON CONFLICT (message_id) DO UPDATE SET previous = marked, marked = ?2, swapped = 0",
    )?
    .execute(params![message, junk])?;
    Ok(())
}

/// Notes that the last mark of `message` took the opposite keyword off it.
pub(crate) fn note_swapped(tx: &Transaction, message: u64) -> Result<()> {
    tx.prepare_cached("UPDATE junk_marks SET swapped = 1 WHERE message_id = ?1")?
        .execute([message])?;
    Ok(())
}

/// Puts back how `message` was marked before its last mark, for the filter to learn, and returns
/// whether that mark had taken the opposite keyword off it.
pub(crate) fn take_back_mark(tx: &Transaction, message: u64) -> Result<bool> {
    let swapped = tx
        .prepare_cached("SELECT swapped FROM junk_marks WHERE message_id = ?1")?
        .query_row([message], |row| row.get(0))
        .optional()?;
    tx.prepare_cached(
        "UPDATE junk_marks SET marked = previous, previous = NULL, swapped = 0 WHERE message_id = ?1",
    )?
    .execute([message])?;
    tx.prepare_cached("DELETE FROM junk_marks WHERE message_id = ?1 AND marked IS NULL AND learned IS NULL")?
        .execute([message])?;
    Ok(swapped.unwrap_or(false))
}

impl Store {
    /// Has the junk filter of `account` learn from the messages marked, or whose mark was taken
    /// back, since it last did. Reads their bodies, so call it off the UI thread; judging new mail
    /// does it too.
    pub fn learn_junk_marks(&mut self, account: AccountId) -> Result<()> {
        JUNK_LESSONS.learn(self, account)
    }
}

impl Lessons {
    pub(crate) fn note(&self, tx: &Transaction, message: u64, mark: Option<&str>) -> Result<()> {
        let marks = self.marks;
        if mark.is_some() {
            tx.prepare_cached(&format!(
                "INSERT INTO {marks} (message_id, marked) VALUES (?1, ?2)
                 ON CONFLICT (message_id) DO UPDATE SET marked = ?2"
            ))?
            .execute(params![message, mark])?;
        } else {
            tx.execute(
                &format!("DELETE FROM {marks} WHERE message_id = ?1 AND learned IS NULL"),
                [message],
            )?;
            tx.execute(
                &format!("UPDATE {marks} SET marked = NULL WHERE message_id = ?1"),
                [message],
            )?;
        }
        Ok(())
    }

    /// Learns from the marks on messages of `account` noted since it last did.
    pub(crate) fn learn(&self, store: &mut Store, account: AccountId) -> Result<()> {
        // CROSS JOIN keeps the marks outermost, so this costs those pending and not the account's mail.
        let pending: Vec<(u64, Option<String>, Option<String>)> = store
            .conn
            .prepare_cached(&format!(
                "SELECT k.message_id, CAST(k.marked AS TEXT), CAST(k.learned AS TEXT) FROM {} k
                 CROSS JOIN messages m ON m.id = k.message_id
                 WHERE k.marked IS NOT k.learned AND m.account_id = ?1 ORDER BY k.message_id DESC",
                self.marks
            ))?
            .query_map([account.0], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut marked_so: HashMap<String, usize> = HashMap::new();
        let mut unmarked: HashSet<String> = HashSet::new();
        for (message, mark, was) in pending {
            unmarked.extend(was);
            let teaches = mark.is_some_and(|mark| {
                let as_many = marked_so.entry(mark).or_default();
                *as_many += 1;
                self.newest.is_none_or(|newest| *as_many <= newest)
            });
            let words = teaches
                .then(|| self.words_of(&store.conn, MessageId(message)))
                .transpose()?;
            let tx = store.write()?;
            self.learn_from(&tx, account, message, words.as_deref())?;
            if teaches {
                self.forget_older(&tx, account, message)?;
                forget_rare(&tx, account, MAX_TOKENS)?;
            }
            tx.commit()?;
        }
        for mark in unmarked {
            self.learn_again(store, account, &mark)?;
        }
        Ok(())
    }

    /// Fills the room that lessons taken back left in `mark`, from the last messages forgotten that
    /// still have it.
    fn learn_again(&self, store: &mut Store, account: AccountId, mark: &str) -> Result<()> {
        let (Some(newest), Some(counter)) = (self.newest, (self.counter)(mark)) else {
            return Ok(());
        };
        let marks = self.marks;
        let of_mark = format!(
            "FROM {marks} k CROSS JOIN messages m ON m.id = k.message_id WHERE k.learned = ?1 AND m.account_id = ?2"
        );
        let forgotten: Vec<u64> = store
            .conn
            .prepare_cached(&format!(
                "SELECT k.message_id {of_mark} AND k.marked = ?1 AND k.tokens = '' AND k.lesson IS NOT NULL
                 ORDER BY k.lesson DESC, k.message_id DESC
                 LIMIT max(0, ?3 - (SELECT count(*) {of_mark} AND k.tokens != ''))"
            ))?
            .query_map(params![mark, account.0, newest], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for message in forgotten {
            if !(self.learns)(&store.conn, mark)? {
                break;
            }
            let words = self.words_of(&store.conn, MessageId(message))?;
            let tx = store.write()?;
            let still_forgotten = tx.execute(
                &format!(
                    "UPDATE {marks} SET tokens = ?3
                     WHERE message_id = ?1 AND marked = ?2 AND learned = ?2 AND tokens = '' AND ?3 != ''"
                ),
                params![message, mark, words.join("\n")],
            )?;
            if still_forgotten > 0 {
                count(&tx, account, counter, words.iter().map(String::as_str))?;
                forget_rare(&tx, account, MAX_TOKENS)?;
            }
            tx.commit()?;
        }
        Ok(())
    }

    /// Makes `message` the last lesson of its mark, and takes back those before the `newest`.
    fn forget_older(&self, tx: &Transaction, account: AccountId, message: u64) -> Result<()> {
        let Some(newest) = self.newest else {
            return Ok(());
        };
        let marks = self.marks;
        let learned: Option<String> = tx
            .prepare_cached(&format!(
                "UPDATE {marks} SET lesson = 1 + coalesce(
                     (SELECT max(lesson) FROM {marks} k WHERE k.learned = {marks}.learned AND k.tokens != ''), 0)
                 WHERE message_id = ?1 AND tokens != '' RETURNING learned"
            ))?
            .query_row([message], |row| row.get(0))
            .optional()?;
        let Some((mark, counter)) = learned.and_then(|mark| (self.counter)(&mark).map(|to| (mark, to)))
        else {
            return Ok(());
        };
        let older: Vec<(u64, Option<String>, String, i64)> = tx
            .prepare_cached(&format!(
                "SELECT k.message_id, k.marked, k.tokens, coalesce(k.lesson, 0)
                 FROM {marks} k CROSS JOIN messages m ON m.id = k.message_id
                 WHERE k.learned = ?1 AND k.tokens != '' AND m.account_id = ?2
                 ORDER BY k.lesson DESC LIMIT -1 OFFSET ?3"
            ))?
            .query_map(params![mark, account.0, newest], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (message, marked, tokens, lesson) in older {
            uncount(tx, account, counter, tokens.lines())?;
            // An UPDATE to a shorter row never merges pages, so the file would keep the room of the words.
            tx.prepare_cached(&format!("DELETE FROM {marks} WHERE message_id = ?1"))?
                .execute([message])?;
            tx.prepare_cached(&format!(
                "INSERT INTO {marks} (message_id, marked, learned, lesson) VALUES (?1, ?2, ?3, ?4)"
            ))?
            .execute(params![message, marked, mark, lesson])?;
        }
        Ok(())
    }

    /// Counts the `words` of `message`, if it is to teach any, as it is marked now, and no longer as it
    /// was learned before.
    fn learn_from(
        &self,
        tx: &Transaction,
        account: AccountId,
        message: u64,
        words: Option<&[String]>,
    ) -> Result<()> {
        let marks = self.marks;
        let mark: Option<(Option<String>, Option<String>, String)> = tx
            .query_row(
                &format!(
                    "SELECT CAST(marked AS TEXT), CAST(learned AS TEXT), tokens FROM {marks}
                     WHERE message_id = ?1 AND marked IS NOT learned"
                ),
                [message],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((marked, learned, tokens)) = mark else {
            return Ok(());
        };
        let counter = |mark: &String| (self.counter)(mark);
        // A message deleted here and fetched again comes back without its words, so its lesson stays.
        if let Some(counter) = learned.as_ref().and_then(counter).filter(|_| !tokens.is_empty()) {
            uncount(tx, account, counter, tokens.lines())?;
        }
        let Some(marked) = marked else {
            tx.execute(&format!("DELETE FROM {marks} WHERE message_id = ?1"), [message])?;
            return Ok(());
        };
        let learns = (self.learns)(tx, &marked)?;
        let words = match (counter(&marked), words) {
            (Some(counter), Some(words)) if learns => {
                count(tx, account, counter, words.iter().map(String::as_str))?;
                words
            }
            _ => &[],
        };
        let lesson = match (self.newest, learns) {
            (None, _) => "",
            (Some(_), true) => ", lesson = 0",
            (Some(_), false) => ", lesson = NULL",
        };
        tx.execute(
            &format!("UPDATE {marks} SET learned = marked, tokens = ?2{lesson} WHERE message_id = ?1"),
            params![message, words.join("\n")],
        )?;
        Ok(())
    }

    /// The words learned of `message`: read before the write lock is taken, which the UI thread
    /// waits for.
    fn words_of(&self, conn: &Connection, message: MessageId) -> Result<Vec<String>> {
        let Some(stored) = load(conn, message)? else {
            return Ok(Vec::new());
        };
        let raw = inflated_body(conn, message)?;
        let text = raw.map_or_default(|raw| readable(&mail_mime::parse(&raw)));
        Ok((self.tokens)(&stored.envelope, &text))
    }
}

fn uncount<'a>(
    tx: &Transaction,
    account: AccountId,
    counter: Counter,
    tokens: impl Iterator<Item = &'a str>,
) -> Result<()> {
    let mut uncount = tx.prepare_cached(&match counter {
        Counter::Column(column) => format!(
            "UPDATE junk_tokens SET {column} = {column} - 1
             WHERE account_id = ?1 AND token = ?2 AND {column} > 0"
        ),
        Counter::Tab(tab) => format!(
            "UPDATE category_words SET seen = seen - 1
             WHERE account_id = ?1 AND token = ?2 AND tab = {tab} AND seen > 0"
        ),
    })?;
    for token in tokens.chain([MESSAGES]) {
        uncount.execute(params![account.0, token])?;
    }
    Ok(())
}

fn count<'a>(
    tx: &Transaction,
    account: AccountId,
    counter: Counter,
    tokens: impl Iterator<Item = &'a str>,
) -> Result<()> {
    let mut count = tx.prepare_cached(&match counter {
        Counter::Column(column) => format!(
            "INSERT INTO junk_tokens (account_id, token, {column}) VALUES (?1, ?2, 1)
             ON CONFLICT (account_id, token) DO UPDATE SET {column} = {column} + 1"
        ),
        Counter::Tab(tab) => format!(
            "INSERT INTO category_words (account_id, token, tab, seen) VALUES (?1, ?2, {tab}, 1)
             ON CONFLICT (account_id, token, tab) DO UPDATE SET seen = seen + 1"
        ),
    })?;
    for token in tokens.chain([MESSAGES]) {
        count.execute(params![account.0, token])?;
    }
    Ok(())
}

/// Once an account knows over `limit` words, forgets those it saw least until half are left. The
/// words of junk and of the categories count apart.
fn forget_rare(tx: &Transaction, account: AccountId, limit: usize) -> Result<()> {
    let counts = [("junk_tokens", "junk + good"), ("category_words", "seen")];
    for (table, count) in counts {
        let known = || -> Result<usize> {
            Ok(tx
                .prepare_cached(&format!("SELECT count(*) FROM {table} WHERE account_id = ?1"))?
                .query_row([account.0], |row| row.get(0))?)
        };
        if known()? <= limit {
            continue;
        }
        let mut seen = 1;
        while known()? > limit / 2 {
            tx.execute(
                &format!("DELETE FROM {table} WHERE account_id = ?1 AND token != ?2 AND {count} <= ?3"),
                params![account.0, MESSAGES, seen],
            )?;
            seen += 1;
        }
    }
    Ok(())
}

fn learned(conn: &Connection, account: AccountId, token: &str) -> Result<Learned> {
    Ok(conn
        .prepare_cached("SELECT junk, good FROM junk_tokens WHERE account_id = ?1 AND token = ?2")?
        .query_row(params![account.0, token], |row| {
            Ok(Learned {
                junk: row.get(0)?,
                good: row.get(1)?,
            })
        })
        .optional()?
        .unwrap_or_default())
}

/// The text the filter reads of a message: none of an encrypted one, whose cipher says nothing.
pub(crate) fn readable(parsed: &ParsedMessage) -> String {
    if parsed.is_encrypted() {
        return String::new();
    }
    parsed.agent_text().text
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, TestKey};

    /// A store with one new, unread Inbox message with a body, marked junk, and a second handle on
    /// it. While that one holds the write lock, a write by the first fails at once.
    fn with_one_marked(dir: &TempDir) -> (Store, Store) {
        let path = dir.path().join("mail.db");
        let mut store = Store::open_new(&path, &TestKey.key().unwrap()).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 1, 'plain', 'u');
                 INSERT INTO mailboxes (id, account_id, name, role, uid_validity) VALUES (1, 1, 'INBOX', 'inbox', 1);
                 INSERT INTO messages (id, account_id, sender, recipients, cc, refs, junk_due) VALUES (1, 1, '', '', '', '', 1);
                 INSERT INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords) VALUES (1, 1, 1, 0, '');
                 INSERT INTO junk_marks (message_id, marked) VALUES (1, 1);",
            )
            .unwrap();
        store
            .save_body(MessageId(1), b"Subject: Won\r\n\r\nClaim it")
            .unwrap();
        store.conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        let other = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        (store, other)
    }

    #[test]
    fn judging_and_learning_read_the_body_before_they_take_the_write_lock() {
        let dir = TempDir::new().unwrap();
        let (mut store, mut other) = with_one_marked(&dir);
        let _writing = other.write().unwrap();
        let before = crate::bodies_loaded();
        assert!(judge(&mut store, MessageId(1)).is_err());
        assert_eq!(crate::bodies_loaded() - before, 1, "judging");
        assert!(store.learn_junk_marks(AccountId(1)).is_err());
        assert_eq!(crate::bodies_loaded() - before, 2, "learning");
    }

    #[test]
    fn past_the_limit_the_words_seen_least_are_forgotten_and_the_message_count_kept() {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        let account = AccountId(1);
        store
            .conn
            .execute_batch(
                "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 1, 'plain', 'u')",
            )
            .unwrap();
        let tx = store.write().unwrap();
        for word in ["often", "often", "often", "once", "never again", "just now"] {
            count(&tx, account, Counter::Column("junk"), [word].into_iter()).unwrap();
        }
        forget_rare(&tx, account, 4).unwrap();
        assert_eq!(
            ["often", "once", MESSAGES].map(|word| learned(&tx, account, word).unwrap().junk),
            [3, 0, 6]
        );

        for (word, tab) in [
            ("often", 6),
            ("often", 6),
            ("once", 6),
            ("never again", 6),
            ("once", 7),
            ("just now", 7),
        ] {
            count(&tx, account, Counter::Tab(tab), [word].into_iter()).unwrap();
        }
        forget_rare(&tx, account, 6).unwrap();
        let left: Vec<(String, u32, u32)> = tx
            .prepare("SELECT token, tab, seen FROM category_words ORDER BY token, tab")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let messages = String::from(MESSAGES);
        assert_eq!(
            left,
            [(messages.clone(), 6, 4), (messages, 7, 2), ("often".into(), 6, 2)]
        );
    }
}
