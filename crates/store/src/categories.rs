//! The category each message in an Inbox is filed under (#175), and what the user moved where.

use std::iter::{once, repeat};

use engine::{
    AccountId, Category, CategoryStore, Filed, HeaderMarks, Lacking, MessageId, StoreMode, category_by_model,
    category_by_rules, category_model_is_ready, category_tokens, fallback_category, header_fields,
};
use rusqlite::types::Null;
use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, params, params_from_iter};

use crate::junk::{Lessons, MESSAGES, readable, wrote_to_sender};
use crate::messages::{inflated_body, load, mark_bits};
use crate::outbox::keywords;
use crate::settings::CATEGORIES_ON_SERVER;
use crate::snooze::{copies, tell_server};
use crate::{Result, Store};

const LESSONS: Lessons = Lessons {
    marks: "category_marks",
    column: |mark| Category::from_key(mark).map(column),
    tokens: category_tokens,
};

fn column(category: Category) -> &'static str {
    match category {
        Category::Primary => "in_primary",
        Category::Updates => "in_updates",
        Category::Promotions => "in_promotions",
        Category::Social => "in_social",
        Category::Forums => "in_forums",
    }
}

/// Where a message the user moved was, for [`Store::undo_category_move`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormerCategory {
    pub message: MessageId,
    pub category: Category,
    /// The category an earlier move by the user put it in.
    pub moved_to: Option<Category>,
}

/// What a message is to be filed under, or what it lacks for that.
enum Judged {
    Is(Category, Option<HeaderMarks>),
    Lacks(Lacking),
}

impl CategoryStore for Store {
    fn file_due(&mut self, account: AccountId, limit: usize) -> engine::Result<Filed> {
        Ok(file_due(self, account, limit)?)
    }

    fn file(&mut self, message: MessageId, marks: Option<HeaderMarks>) -> engine::Result<()> {
        let judged = judge(&self.conn, message, Some(marks.unwrap_or_default()))?;
        if let Some(Judged::Is(category, marks)) = judged {
            file(self, &[(message, category, marks)])?;
        }
        Ok(())
    }
}

impl Store {
    /// Moves `messages` to `category`, for good, and returns where they were. The model learns
    /// from it when it next files mail.
    pub fn move_to_category(
        &mut self,
        messages: &[MessageId],
        category: Category,
    ) -> Result<Vec<FormerCategory>> {
        let tx = self.write()?;
        let mut former = Vec::with_capacity(messages.len());
        for &message in messages {
            let moved_to: Option<String> = tx
                .prepare_cached("SELECT marked FROM category_marks WHERE message_id = ?1")?
                .query_row([message.0], |row| row.get(0))
                .optional()?
                .flatten();
            if let Some(was) = category_of(&tx, message)? {
                former.push(FormerCategory {
                    message,
                    category: was,
                    moved_to: moved_to.as_deref().and_then(Category::from_key),
                });
                put(&tx, message, category, Some(category))?;
            }
        }
        let moved: Vec<_> = former
            .iter()
            .map(|former| (former.message, former.category, category))
            .collect();
        keep_on_server(&tx, &moved)?;
        tx.commit()?;
        Ok(former)
    }

    /// Takes back the move that returned `former`, and what the model learned from it.
    pub fn undo_category_move(&mut self, former: &[FormerCategory]) -> Result<()> {
        let tx = self.write()?;
        let mut moved = Vec::with_capacity(former.len());
        for former in former {
            if let Some(from) = category_of(&tx, former.message)? {
                put(&tx, former.message, former.category, former.moved_to)?;
                moved.push((former.message, from, former.category));
            }
        }
        keep_on_server(&tx, &moved)?;
        tx.commit()?;
        Ok(())
    }

    /// Files the mail that comes from `email` from now on under `category`, or with `None` by
    /// the rules and the model again. Returns what it was set to before.
    pub fn always_file(&mut self, email: &str, category: Option<Category>) -> Result<Option<Category>> {
        let email = email.trim().to_lowercase();
        let tx = self.write()?;
        let before = always(&tx, &email)?;
        match category {
            Some(category) => tx.execute(
                "INSERT INTO category_senders (address, category) VALUES (?1, ?2)
                 ON CONFLICT (address) DO UPDATE SET category = ?2",
                params![email, category.key()],
            )?,
            None => tx.execute("DELETE FROM category_senders WHERE address = ?1", [&email])?,
        };
        tx.commit()?;
        Ok(before)
    }

    /// The category `message` is filed under; Primary until it is.
    pub fn category(&self, message: MessageId) -> Result<Option<Category>> {
        category_of(&self.conn, message)
    }
}

fn category_of(conn: &Connection, message: MessageId) -> Result<Option<Category>> {
    let category: Option<String> = conn
        .prepare_cached("SELECT category FROM messages WHERE id = ?1")?
        .query_row([message.0], |row| row.get(0))
        .optional()?;
    Ok(category.map(|key| Category::from_key(&key).unwrap_or_default()))
}

/// Puts `message` in `category`, as moved there by the user or, with `moved_to` `None`, not.
fn put(tx: &Transaction, message: MessageId, category: Category, moved_to: Option<Category>) -> Result<()> {
    tx.prepare_cached("UPDATE messages SET category = ?2, category_due = 0 WHERE id = ?1")?
        .execute(params![message.0, category.key()])?;
    LESSONS.note(tx, message.0, moved_to.map(Category::key))
}

fn file_due(store: &mut Store, account: AccountId, limit: usize) -> Result<Filed> {
    LESSONS.learn(store, account)?;
    let due: Vec<MessageId> = store
        .conn
        .prepare_cached(
            "SELECT id FROM messages WHERE account_id = ?1 AND category_due ORDER BY id DESC LIMIT ?2",
        )?
        .query_map(params![account.0, limit], |row| Ok(MessageId(row.get(0)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let (mut found, mut lacking) = (Vec::new(), Vec::new());
    for message in due {
        match judge(&store.conn, message, None)? {
            Some(Judged::Is(category, marks)) => found.push((message, category, marks)),
            Some(Judged::Lacks(what)) => lacking.push(what),
            None => {}
        }
    }
    file(store, &found)?;
    Ok(Filed {
        filed: found.len(),
        lacking,
    })
}

/// Files each message that is still due. Judging it held no lock, so the user may have moved it.
fn file(store: &mut Store, found: &[(MessageId, Category, Option<HeaderMarks>)]) -> Result<()> {
    if found.is_empty() {
        return Ok(());
    }
    let tx = store.write()?;
    let mut filed = Vec::with_capacity(found.len());
    for &(message, category, marks) in found {
        let changed = tx
            .prepare_cached(
                "UPDATE messages SET category = ?2, category_due = 0,
                 header_marks = coalesce(header_marks, ?3) WHERE id = ?1 AND category_due",
            )?
            .execute(params![message.0, category.key(), marks.map(mark_bits)])?;
        if changed > 0 {
            filed.push((message, Category::Primary, category));
        }
    }
    keep_on_server(&tx, &filed)?;
    tx.commit()?;
    Ok(())
}

/// The category of `message` by what is stored of it. `last` is what a fetch of its header found:
/// with it the message is filed whatever it still lacks.
fn judge(conn: &Connection, message: MessageId, last: Option<HeaderMarks>) -> Result<Option<Judged>> {
    let Some(mut stored) = load(conn, message)? else {
        return Ok(None);
    };
    let envelope = &mut stored.envelope;
    for sender in &envelope.from {
        if let Some(category) = always(conn, &sender.email.trim().to_lowercase())? {
            return Ok(Some(Judged::Is(category, None)));
        }
    }
    let (account, unmarked, is_new): (AccountId, bool, bool) = conn
        .prepare_cached(
            "SELECT account_id, header_marks IS NULL, junk_due IS NOT NULL FROM messages WHERE id = ?1",
        )?
        .query_row([message.0], |row| {
            Ok((AccountId(row.get(0)?), row.get(1)?, row.get(2)?))
        })?;
    let mut raw = None;
    let mut found = None;
    if unmarked {
        raw = inflated_body(conn, message)?;
        found = raw
            .as_deref()
            .map(|raw| HeaderMarks::of(&header_fields(raw)))
            .or(last);
        let Some(marks) = found else {
            return Ok(Some(Judged::Lacks(Lacking::Header(message))));
        };
        envelope.marks = marks;
    }
    let known = wrote_to_sender(conn, envelope)?;
    let by_header = category_by_rules(envelope, known, None);
    if let Some(category) = by_header.filter(|&category| category != Category::Promotions) {
        return Ok(Some(Judged::Is(category, found)));
    }
    if raw.is_none() {
        raw = inflated_body(conn, message)?;
    }
    if raw.is_none() && is_new && last.is_none() {
        return Ok(Some(Judged::Lacks(Lacking::Body(message))));
    }
    let parsed = raw.map_or_default(|raw| mail_mime::parse(&raw));
    let html = parsed.html.as_deref().filter(|_| !parsed.is_encrypted());
    let category = match category_by_rules(envelope, known, html) {
        Some(category) => Some(category),
        None => by_model(conn, account, || category_tokens(envelope, &readable(&parsed)))?,
    };
    let category = category.unwrap_or_else(|| fallback_category(envelope.marks));
    Ok(Some(Judged::Is(category, found)))
}

fn by_model(
    conn: &Connection,
    account: AccountId,
    tokens: impl FnOnce() -> Vec<String>,
) -> Result<Option<Category>> {
    let messages = learned(conn, account, &[MESSAGES.to_owned()])?;
    let messages = messages.first().copied().unwrap_or_default();
    if !category_model_is_ready(messages) {
        return Ok(None);
    }
    let learned = learned(conn, account, &tokens())?;
    Ok(category_by_model(messages, &learned))
}

/// How often each of `tokens` that was learned was seen in each category, in no order.
fn learned(conn: &Connection, account: AccountId, tokens: &[String]) -> Result<Vec<[u32; 5]>> {
    const AT_ONCE: usize = 100;
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT in_primary, in_updates, in_promotions, in_social, in_forums FROM junk_tokens
         WHERE account_id = ? AND token IN ({})",
        ["?"; AT_ONCE].join(", ")
    ))?;
    let mut learned = Vec::with_capacity(tokens.len());
    for tokens in tokens.chunks(AT_ONCE) {
        let tokens = tokens.iter().map(|token| token as &dyn ToSql);
        let filled = tokens.chain(repeat(&Null as &dyn ToSql)).take(AT_ONCE);
        let rows = stmt.query_map(
            params_from_iter(once(&account.0 as &dyn ToSql).chain(filled)),
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?]),
        )?;
        for row in rows {
            learned.push(row?);
        }
    }
    Ok(learned)
}

fn always(conn: &Connection, email: &str) -> Result<Option<Category>> {
    let category: Option<String> = conn
        .prepare_cached("SELECT category FROM category_senders WHERE address = ?1")?
        .query_row([email], |row| row.get(0))
        .optional()?;
    Ok(category.as_deref().and_then(Category::from_key))
}

/// Once the user opted in, changes the keyword on the Inbox copies of each message `moved` from
/// one category to another.
fn keep_on_server(tx: &Transaction, moved: &[(MessageId, Category, Category)]) -> Result<()> {
    let opted_in = tx
        .prepare_cached("SELECT 1 FROM settings WHERE name = ?1 AND value = '1'")?
        .exists([CATEGORIES_ON_SERVER])?;
    if !opted_in {
        return Ok(());
    }
    for &category in Category::ALL {
        let Some(keyword) = category.keyword().map(|keyword| keywords(&keyword)) else {
            continue;
        };
        let (mut left, mut joined) = (Vec::new(), Vec::new());
        for &(message, from, to) in moved.iter().filter(|(_, from, to)| from != to) {
            let of = || copies(tx, "m.id = ?1 AND b.role = 'inbox'", [message.0]);
            if from == category {
                left.extend(of()?);
            } else if to == category {
                joined.extend(of()?);
            }
        }
        tell_server(tx, &left, StoreMode::Remove, &keyword)?;
        tell_server(tx, &joined, StoreMode::Add, &keyword)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use engine::testing::FakeServer;
    use engine::{
        Account, Identities, Identity, ImapSession as _, Protocol, SmtpServer, TlsMode, file_lacking,
        sync_account,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, TestKey};

    const ACCOUNT: AccountId = AccountId(1);

    /// A store as an upgrade leaves it: two messages of a list, with nothing kept of their headers.
    async fn upgraded() -> (TempDir, Store, FakeServer) {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        store
            .save_account(&Account {
                id: ACCOUNT,
                name: None,
                protocol: Protocol::Imap,
                host: "h".into(),
                port: 993,
                tls: TlsMode::Implicit,
                username: "ada".into(),
                smtp: SmtpServer::named_like("h", "ada"),
                identities: Identities::new(Identity {
                    name: None,
                    email: "ada@example.org".into(),
                    reply_to: None,
                    signature: String::new(),
                }),
                oauth: None,
            })
            .unwrap();
        let server = FakeServer::new("ada", "secret");
        for id in ["one", "two"] {
            let raw = format!(
                "List-Id: <users.lists.example>\r\nFrom: <ann@lists.example>\r\nMessage-ID: <{id}@lists.example>\r\n\r\nHi"
            );
            server.deliver("INBOX", raw.as_bytes()).unwrap();
        }
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        sync_account(&mut imap, &mut store, ACCOUNT, |_| {})
            .await
            .unwrap();
        store
            .conn
            .execute("UPDATE messages SET header_marks = NULL", [])
            .unwrap();
        (dir, store, server)
    }

    /// Files the mail of an [`upgraded`] store: how many headers it fetched, and the categories.
    async fn filed(mut store: Store, server: &FakeServer) -> (usize, Vec<Option<Category>>) {
        let round = store.file_due(ACCOUNT, 10).unwrap();
        let messages: Vec<MessageId> = round
            .lacking
            .iter()
            .filter_map(|lacking| match lacking {
                Lacking::Header(message) => Some(*message),
                Lacking::Body(_) => None,
            })
            .collect();
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        file_lacking(&mut imap, &mut store, round.lacking).await.unwrap();
        assert_eq!(store.file_due(ACCOUNT, 10).unwrap(), Filed::default());
        let categories = messages.iter().map(|&message| store.category(message).unwrap());
        (messages.len(), categories.collect())
    }

    #[tokio::test]
    async fn mail_from_before_categories_is_filed_by_the_header_on_the_server() {
        let (_dir, store, server) = upgraded().await;
        assert_eq!(filed(store, &server).await, (2, vec![Some(Category::Forums); 2]));
    }

    #[tokio::test]
    async fn mail_whose_uids_the_server_no_longer_keeps_is_filed_by_what_is_stored() {
        let (_dir, store, server) = upgraded().await;
        store
            .conn
            .execute("UPDATE mailboxes SET uid_validity = uid_validity + 1", [])
            .unwrap();
        assert_eq!(filed(store, &server).await, (2, vec![Some(Category::Primary); 2]));
    }
}
