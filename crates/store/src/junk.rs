//! What the junk filter learned (#164), and the mail it has yet to judge.

use engine::{
    AccountId, Action, Envelope, JUNK_ABOVE, JunkStore, Learned, MailKey, MailboxId, MessageId, Messages,
    NOT_JUNK, Uid, UidValidity, header_fields, junk_score, junk_tokens, server_verdict,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::messages::{MESSAGE_COLUMNS, inflated_body, non_zero, stored_message};
use crate::outbox::queue_in;
use crate::{Result, Store};

/// Past this many words an account forgets those it saw least: at about 40 bytes each, 2 MB.
const MAX_TOKENS: usize = 50_000;
/// The word that counts messages rather than a word in them.
const MESSAGES: &str = "";

impl JunkStore for Store {
    fn junk_wanted(&mut self, account: AccountId) -> engine::Result<Vec<MessageId>> {
        Ok(wanted(self, account)?)
    }

    fn judge_junk(&mut self, message: MessageId) -> engine::Result<Option<MailKey>> {
        Ok(judge(self, message)?)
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

fn judge(store: &mut Store, message: MessageId) -> Result<Option<MailKey>> {
    let tx = store.write()?;
    let due: Option<AccountId> = tx
        .query_row(
            "UPDATE messages SET junk_due = 0 WHERE id = ?1 AND junk_due RETURNING account_id",
            [message.0],
            |row| Ok(AccountId(row.get(0)?)),
        )
        .optional()?;
    let moved = match due {
        Some(account) if is_junk(&tx, account, message)? => move_to_junk(&tx, account, message)?,
        _ => None,
    };
    tx.commit()?;
    Ok(moved)
}

fn is_junk(tx: &Transaction, account: AccountId, message: MessageId) -> Result<bool> {
    let stored = tx
        .query_row(
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages m JOIN mailbox_messages c ON c.message_id = m.id
                 JOIN mailboxes b ON b.id = c.mailbox_id AND b.role = 'inbox' WHERE m.id = ?1 LIMIT 1"
            ),
            [message.0],
            stored_message,
        )
        .optional()?;
    let Some(stored) = stored else {
        return Ok(false);
    };
    let kept = stored.flags.seen
        || stored
            .flags
            .keywords
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(NOT_JUNK));
    if kept || wrote_to_sender(tx, &stored.envelope)? {
        return Ok(false);
    }
    let Some(raw) = inflated_body(tx, message)? else {
        return Ok(false);
    };
    let judge = Judge::of(tx, account)?;
    if judge.trusts_server
        && let Some(junk) = server_verdict(&header_fields(&raw))
    {
        return Ok(junk);
    }
    if !judge.filters {
        return Ok(false);
    }
    let words: Vec<Learned> = junk_tokens(&stored.envelope, &readable(&raw))
        .iter()
        .map(|token| learned(tx, account, token))
        .collect::<Result<_>>()?;
    Ok(junk_score(learned(tx, account, MESSAGES)?, &words) > JUNK_ABOVE)
}

/// Whether the user ever wrote to the sender. Being in the contacts isn't enough: whoever writes
/// to the user is.
fn wrote_to_sender(conn: &Connection, envelope: &Envelope) -> Result<bool> {
    let mut written_to =
        conn.prepare_cached("SELECT 1 FROM contacts WHERE address = ?1 AND sent_count > 0")?;
    for sender in &envelope.from {
        if written_to.exists([sender.email.trim().to_lowercase()])? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn move_to_junk(tx: &Transaction, account: AccountId, message: MessageId) -> Result<Option<MailKey>> {
    let copy: Option<(MailboxId, Messages)> = tx
        .query_row(
            "SELECT b.id, b.name, b.uid_validity, c.uid FROM mailbox_messages c
             JOIN mailboxes b ON b.id = c.mailbox_id
             WHERE c.message_id = ?1 AND b.role = 'inbox' AND c.uid IS NOT NULL
             AND b.uid_validity IS NOT NULL",
            [message.0],
            |row| {
                let messages = Messages {
                    mailbox: row.get(1)?,
                    uid_validity: non_zero(UidValidity::new(row.get(2)?))?,
                    uids: vec![non_zero(Uid::new(row.get(3)?))?],
                };
                Ok((MailboxId(row.get(0)?), messages))
            },
        )
        .optional()?;
    let Some((mailbox, messages)) = copy else {
        return Ok(None);
    };
    let uid = messages.uids[0];
    queue_in(tx, account, &Action::Junk { messages, junk: true })?;
    Ok(Some(MailKey {
        account,
        mailbox,
        uid,
    }))
}

/// Notes that the user marked `message` junk or good, or with `None` took the mark back, for
/// [`Store::learn_junk_marks`] to learn from.
pub(crate) fn note_mark(tx: &Transaction, message: u64, junk: Option<bool>) -> Result<()> {
    if junk.is_some() {
        tx.prepare_cached(
            "INSERT INTO junk_marks (message_id, marked) VALUES (?1, ?2)
             ON CONFLICT (message_id) DO UPDATE SET marked = ?2",
        )?
        .execute(params![message, junk])?;
    } else {
        tx.execute(
            "DELETE FROM junk_marks WHERE message_id = ?1 AND learned IS NULL",
            [message],
        )?;
        tx.execute(
            "UPDATE junk_marks SET marked = NULL WHERE message_id = ?1",
            [message],
        )?;
    }
    Ok(())
}

impl Store {
    /// Has the junk filter of `account` learn from the messages marked, or whose mark was taken
    /// back, since it last did. Reads their bodies, so call it off the UI thread; judging new mail
    /// does it too.
    pub fn learn_junk_marks(&mut self, account: AccountId) -> Result<()> {
        let pending: Vec<u64> = self
            .conn
            .prepare_cached(
                "SELECT k.message_id FROM junk_marks k JOIN messages m ON m.id = k.message_id
                 WHERE k.marked IS NOT k.learned AND m.account_id = ?1",
            )?
            .query_map([account.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for message in pending {
            let tx = self.write()?;
            learn(&tx, account, message)?;
            forget_rare(&tx, account, MAX_TOKENS)?;
            tx.commit()?;
        }
        Ok(())
    }
}

fn learn(tx: &Transaction, account: AccountId, message: u64) -> Result<()> {
    let mark: Option<(Option<bool>, Option<bool>, String)> = tx
        .query_row(
            "SELECT marked, learned, tokens FROM junk_marks WHERE message_id = ?1",
            [message],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((marked, learned, tokens)) = mark.filter(|(marked, learned, _)| marked != learned) else {
        return Ok(());
    };
    if let Some(junk) = learned {
        uncount(tx, account, junk, tokens.lines())?;
    }
    let Some(junk) = marked else {
        tx.execute("DELETE FROM junk_marks WHERE message_id = ?1", [message])?;
        return Ok(());
    };
    let envelope = tx
        .query_row(
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages m JOIN mailbox_messages c ON c.message_id = m.id
                 WHERE m.id = ?1 LIMIT 1"
            ),
            [message],
            stored_message,
        )?
        .envelope;
    let text = inflated_body(tx, MessageId(message))?.map_or_default(|raw| readable(&raw));
    let tokens = junk_tokens(&envelope, &text);
    count(tx, account, junk, tokens.iter().map(String::as_str))?;
    tx.execute(
        "UPDATE junk_marks SET learned = marked, tokens = ?2 WHERE message_id = ?1",
        params![message, tokens.join("\n")],
    )?;
    Ok(())
}

fn uncount<'a>(
    tx: &Transaction,
    account: AccountId,
    junk: bool,
    tokens: impl Iterator<Item = &'a str>,
) -> Result<()> {
    let column = column(junk);
    let mut uncount = tx.prepare_cached(&format!(
        "UPDATE junk_tokens SET {column} = {column} - 1 WHERE account_id = ?1 AND token = ?2 AND {column} > 0"
    ))?;
    for token in tokens.chain([MESSAGES]) {
        uncount.execute(params![account.0, token])?;
    }
    Ok(())
}

fn count<'a>(
    tx: &Transaction,
    account: AccountId,
    junk: bool,
    tokens: impl Iterator<Item = &'a str>,
) -> Result<()> {
    let column = column(junk);
    let mut count = tx.prepare_cached(&format!(
        "INSERT INTO junk_tokens (account_id, token, {column}) VALUES (?1, ?2, 1)
         ON CONFLICT (account_id, token) DO UPDATE SET {column} = {column} + 1"
    ))?;
    for token in tokens.chain([MESSAGES]) {
        count.execute(params![account.0, token])?;
    }
    Ok(())
}

fn column(junk: bool) -> &'static str {
    if junk { "junk" } else { "good" }
}

/// Once an account knows over `limit` words, forgets those it saw least until half are left.
fn forget_rare(tx: &Transaction, account: AccountId, limit: usize) -> Result<()> {
    let known = || -> Result<usize> {
        Ok(tx
            .prepare_cached("SELECT count(*) FROM junk_tokens WHERE account_id = ?1")?
            .query_row([account.0], |row| row.get(0))?)
    };
    if known()? <= limit {
        return Ok(());
    }
    let mut seen = 1;
    while known()? > limit / 2 {
        tx.execute(
            "DELETE FROM junk_tokens WHERE account_id = ?1 AND token != ?2 AND junk + good <= ?3",
            params![account.0, MESSAGES, seen],
        )?;
        seen += 1;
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
fn readable(raw: &[u8]) -> String {
    let parsed = mail_mime::parse(raw);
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

    #[test]
    fn past_the_limit_the_words_seen_least_are_forgotten_and_the_message_count_kept() {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        let account = AccountId(1);
        store
            .conn
            .execute_batch(
                "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 1, 'plain', 'u')",
            )
            .unwrap();
        let tx = store.write().unwrap();
        for word in ["often", "often", "often", "once", "never again", "just now"] {
            count(&tx, account, true, [word].into_iter()).unwrap();
        }
        forget_rare(&tx, account, 4).unwrap();
        assert_eq!(
            ["often", "once", MESSAGES].map(|word| learned(&tx, account, word).unwrap().junk),
            [3, 0, 6]
        );
    }
}
