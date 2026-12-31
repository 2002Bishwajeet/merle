//! The category each message in an Inbox is filed under (#175), and what the user moved where.

use std::collections::HashMap;
use std::iter::{once, repeat};

use engine::{
    AccountId, Category, CategoryStore, Envelope, Filed, HeaderMarks, Lacking, MessageId, StoreMode, TabRule,
    category_by_model, category_by_rules, category_model_is_ready, category_tokens, fallback_category,
    header_fields, list_id,
};
use mail_mime::ParsedMessage;
use rusqlite::types::Null;
use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, params, params_from_iter};

use crate::junk::{Counter, Lessons, MESSAGES, readable, wrote_to_sender};
use crate::messages::{inflated_body, load, mark_bits};
use crate::outbox::keywords;
use crate::settings::CATEGORIES_ON_SERVER;
use crate::snooze::{copies, tell_server};
use crate::tabs::{self, Tabs};
use crate::{Result, Store};

const LESSONS: Lessons = Lessons {
    marks: "category_marks",
    counter: |mark| Category::from_key(mark).map(|category| Counter::Tab(tabs::id(category))),
    learns: |conn, mark| Ok(tabs::learns(conn, mark)?.unwrap_or(false)),
    tokens: category_tokens,
    newest: Some(50),
};

/// Holds for the messages `m` the user moved to a category.
const MOVED: &str =
    "EXISTS (SELECT 1 FROM category_marks k WHERE k.message_id = m.id AND k.marked IS NOT NULL)";

/// Where a message the user moved was, for [`Store::undo_category_move`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormerCategory {
    pub message: MessageId,
    pub category: Category,
    /// The category an earlier move by the user put it in.
    pub moved_to: Option<Category>,
    /// Whether it had yet to be filed; `None` if it never was in an Inbox.
    pub due: Option<bool>,
}

/// What the header of a message says that filing it asks for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Header {
    marks: HeaderMarks,
    list_id: Option<String>,
}

impl Header {
    fn of(raw: &[u8]) -> Header {
        let fields = header_fields(raw);
        Header {
            marks: HeaderMarks::of(&fields),
            list_id: list_id(&fields),
        }
    }
}

impl From<Envelope> for Header {
    fn from(envelope: Envelope) -> Header {
        Header {
            marks: envelope.marks,
            list_id: envelope.list_id,
        }
    }
}

/// What a message is to be filed under, or what it lacks for that.
enum Judged {
    Is(Verdict),
    Lacks(Lacking),
}

struct Verdict {
    message: MessageId,
    category: Category,
    /// What its header says, when the store had yet to keep that.
    header: Option<Header>,
    /// The rule of a tab of the user's own that took it.
    rule: Option<TabRule>,
}

impl CategoryStore for Store {
    fn file_due(&mut self, account: AccountId, limit: usize) -> engine::Result<Filed> {
        Ok(file_due(self, account, limit)?)
    }

    fn file(&mut self, message: MessageId, header: Option<Envelope>) -> engine::Result<()> {
        let header = header.map_or_default(Header::from);
        let judged = Tabs::of(&self.conn).and_then(|tabs| judge(&self.conn, &tabs, message, Some(header)))?;
        if let Some(Judged::Is(verdict)) = judged {
            file(self, &[verdict])?;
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
        tabs::check_exists(&tx, category)?;
        let mut former = Vec::with_capacity(messages.len());
        for &message in messages {
            let moved_to = moved_to(&tx, message)?;
            if let Some(was) = category_of(&tx, message)? {
                former.push(FormerCategory {
                    message,
                    category: was,
                    moved_to,
                    due: due(&tx, message)?,
                });
                put(&tx, message, category, Some(category), Some(false))?;
            }
        }
        let moved: Vec<_> = former.iter().map(|former| (former.message, category)).collect();
        keep_on_server(&tx, &moved)?;
        tx.commit()?;
        Ok(former)
    }

    /// Takes back the move that returned `former`, and what the model learned from it. Mail that had
    /// yet to be filed is due again, and so is mail whose tab was deleted since.
    pub fn undo_category_move(&mut self, former: &[FormerCategory]) -> Result<()> {
        let tx = self.write()?;
        let mut moved = Vec::with_capacity(former.len());
        for former in former {
            if category_of(&tx, former.message)?.is_some() {
                let (category, moved_to, due) = match tabs::exists(&tx, former.category)? {
                    true => (former.category, former.moved_to, former.due),
                    false => (Category::Primary, None, Some(true)),
                };
                put(&tx, former.message, category, moved_to, due)?;
                moved.push((former.message, category));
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
            Some(category) => {
                tabs::check_exists(&tx, category)?;
                tx.execute(
                    "INSERT INTO category_senders (address, category) VALUES (?1, ?2)
                     ON CONFLICT (address) DO UPDATE SET category = ?2",
                    params![email, category.key()],
                )?
            }
            None => tx.execute("DELETE FROM category_senders WHERE address = ?1", [&email])?,
        };
        tx.commit()?;
        Ok(before)
    }

    /// The category `message` is filed under; Primary until it is.
    pub fn category(&self, message: MessageId) -> Result<Option<Category>> {
        category_of(&self.conn, message)
    }

    /// The category `message` was filed under, or `None` while it has yet to be.
    pub fn filed_under(&self, message: MessageId) -> Result<Option<Category>> {
        match due(&self.conn, message)? {
            Some(false) => self.category(message),
            _ => Ok(None),
        }
    }

    /// The tab of the user's own that takes `message` by its rules, as they are now, and the first
    /// rule that does. `None` when the user moved the message, always files its sender's mail
    /// somewhere, or an upper tab takes it.
    pub fn caught_by(&self, message: MessageId) -> Result<Option<(Category, TabRule)>> {
        let tabs = Tabs::of(&self.conn)?;
        let judged = judge(&self.conn, &tabs, message, Some(Header::default()))?;
        Ok(match judged {
            Some(Judged::Is(verdict)) => verdict.rule.map(|rule| (verdict.category, rule)),
            _ => None,
        })
    }
}

fn category_of(conn: &Connection, message: MessageId) -> Result<Option<Category>> {
    let category: Option<String> = conn
        .prepare_cached("SELECT category FROM messages WHERE id = ?1")?
        .query_row([message.0], |row| row.get(0))
        .optional()?;
    Ok(category.map(|key| Category::from_key(&key).unwrap_or_default()))
}

/// The category the user moved `message` to.
fn moved_to(conn: &Connection, message: MessageId) -> Result<Option<Category>> {
    let marked: Option<String> = conn
        .prepare_cached("SELECT marked FROM category_marks WHERE message_id = ?1")?
        .query_row([message.0], |row| row.get(0))
        .optional()?
        .flatten();
    Ok(marked.as_deref().and_then(Category::from_key))
}

/// As [`FormerCategory::due`].
fn due(conn: &Connection, message: MessageId) -> Result<Option<bool>> {
    let due = conn
        .prepare_cached("SELECT category_due FROM messages WHERE id = ?1")?
        .query_row([message.0], |row| row.get(0))
        .optional()?;
    Ok(due.flatten())
}

/// Puts `message` in `category`, as moved there by the user or, with `moved_to` `None`, not.
fn put(
    tx: &Transaction,
    message: MessageId,
    category: Category,
    moved_to: Option<Category>,
    due: Option<bool>,
) -> Result<()> {
    tx.prepare_cached("UPDATE messages SET category = ?2, category_due = ?3 WHERE id = ?1")?
        .execute(params![message.0, category.key(), due])?;
    LESSONS.note(tx, message.0, moved_to.map(Category::key).as_deref())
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
    if due.is_empty() {
        return file_again(store, account, limit);
    }
    let tabs = Tabs::of(&store.conn)?;
    let (verdicts, lacking) = judge_each(&store.conn, &tabs, &due)?;
    file(store, &verdicts)?;
    Ok(Filed {
        filed: verdicts.len(),
        lacking,
    })
}

fn judge_each(
    conn: &Connection,
    tabs: &Tabs,
    messages: &[MessageId],
) -> Result<(Vec<Verdict>, Vec<Lacking>)> {
    let (mut verdicts, mut lacking) = (Vec::new(), Vec::new());
    for &message in messages {
        match judge(conn, tabs, message, None)? {
            Some(Judged::Is(verdict)) => verdicts.push(verdict),
            Some(Judged::Lacks(what)) => lacking.push(what),
            None => {}
        }
    }
    Ok((verdicts, lacking))
}

/// Files each message that is still due. Judging it held no lock, so the user may have moved it, or
/// deleted the tab it was to go to.
fn file(store: &mut Store, verdicts: &[Verdict]) -> Result<()> {
    if verdicts.is_empty() {
        return Ok(());
    }
    let tx = store.write()?;
    let mut filed = Vec::with_capacity(verdicts.len());
    for verdict in verdicts {
        keep_header(&tx, verdict.message, verdict.header.as_ref())?;
        if !tabs::exists(&tx, verdict.category)? {
            continue;
        }
        let changed = tx
            .prepare_cached(
                "UPDATE messages SET category = ?2, category_due = 0 WHERE id = ?1 AND category_due",
            )?
            .execute(params![verdict.message.0, verdict.category.key()])?;
        if changed > 0 {
            filed.push((verdict.message, verdict.category));
        }
    }
    keep_on_server(&tx, &filed)?;
    tx.commit()?;
    Ok(())
}

/// What the stored header of `message` says, unless that is kept already.
pub(crate) fn header_to_keep(conn: &Connection, message: MessageId) -> Result<Option<Header>> {
    let is_lacking = conn
        .prepare_cached("SELECT 1 FROM messages WHERE id = ?1 AND (header_marks IS NULL OR list_id IS NULL)")?
        .exists([message.0])?;
    if !is_lacking {
        return Ok(None);
    }
    Ok(inflated_body(conn, message)?.as_deref().map(Header::of))
}

pub(crate) fn keep_header(tx: &Transaction, message: MessageId, header: Option<&Header>) -> Result<()> {
    if let Some(header) = header {
        tx.prepare_cached(
            "UPDATE messages SET header_marks = coalesce(header_marks, ?2), list_id = coalesce(list_id, ?3)
             WHERE id = ?1",
        )?
        .execute(params![
            message.0,
            mark_bits(header.marks),
            header.list_id.as_deref().unwrap_or_default()
        ])?;
    }
    Ok(())
}

/// Files the next `limit` messages of the Inbox of `account` again, if the tabs changed since they
/// were filed. Those the user moved stay, and one whose header has to be fetched first becomes due.
fn file_again(store: &mut Store, account: AccountId, limit: usize) -> Result<Filed> {
    loop {
        let left: Option<(i64, i64)> = store
            .conn
            .prepare_cached("SELECT round, below FROM category_refiling WHERE account_id = ?1")?
            .query_row([account.0], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((round, below)) = left else {
            return Ok(Filed::default());
        };
        let tabs = Tabs::of(&store.conn)?;
        let step = next_to_file_again(&store.conn, account, below, limit)?;
        let (verdicts, lacking) = judge_each(&store.conn, &tabs, &step)?;

        let tx = store.write()?;
        let still_wanted = match step.last() {
            Some(last) => tx.execute(
                "UPDATE category_refiling SET below = ?3 WHERE account_id = ?1 AND round = ?2",
                params![account.0, round, last.0],
            )?,
            None => tx.execute(
                "DELETE FROM category_refiling WHERE account_id = ?1 AND round = ?2",
                params![account.0, round],
            )?,
        };
        if still_wanted == 0 {
            continue;
        }
        let mut filed = Vec::new();
        for verdict in &verdicts {
            keep_header(&tx, verdict.message, verdict.header.as_ref())?;
            let changed = tx
                .prepare_cached(&format!(
                    "UPDATE messages AS m SET category = ?2
                     WHERE id = ?1 AND category_due = 0 AND category != ?2 AND NOT {MOVED}"
                ))?
                .execute(params![verdict.message.0, verdict.category.key()])?;
            if changed > 0 {
                filed.push((verdict.message, verdict.category));
            }
        }
        for lacking in &lacking {
            let (Lacking::Header(message) | Lacking::Body(message)) = lacking;
            tx.prepare_cached("UPDATE messages SET category_due = 2 WHERE id = ?1 AND category_due = 0")?
                .execute([message.0])?;
        }
        keep_on_server(&tx, &filed)?;
        tx.commit()?;
        if !verdicts.is_empty() || !lacking.is_empty() {
            return Ok(Filed {
                filed: verdicts.len(),
                lacking,
            });
        }
    }
}

/// Goes by the id alone, so that all steps together read each message once.
fn next_ids() -> String {
    format!(
        "SELECT m.id FROM messages m NOT INDEXED
         WHERE m.id < ?2 AND m.account_id = ?1 AND m.category_due = 0 AND NOT {MOVED}
         AND EXISTS (SELECT 1 FROM mailbox_messages c JOIN mailboxes b ON b.id = c.mailbox_id
             WHERE c.message_id = m.id AND b.role = 'inbox')
         ORDER BY m.id DESC LIMIT ?3"
    )
}

/// The next `limit` filed messages in the Inbox of `account` with an id under `below` that the user
/// didn't move, newest first.
fn next_to_file_again(
    conn: &Connection,
    account: AccountId,
    below: i64,
    limit: usize,
) -> Result<Vec<MessageId>> {
    let mut next = conn.prepare_cached(&next_ids())?;
    let rows = next.query_map(params![account.0, below, limit], |row| Ok(MessageId(row.get(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The category of `message` by what is stored of it. `last` is what a fetch of its header found:
/// with it the message is filed whatever it still lacks.
fn judge(conn: &Connection, tabs: &Tabs, message: MessageId, last: Option<Header>) -> Result<Option<Judged>> {
    let Some(mut stored) = load(conn, message)? else {
        return Ok(None);
    };
    let is = |category, header, rule| {
        Ok(Some(Judged::Is(Verdict {
            message,
            category,
            header,
            rule,
        })))
    };
    if let Some(category) = moved_to(conn, message)? {
        return is(category, None, None);
    }
    let envelope = &mut stored.envelope;
    if let Some(category) = always_from(conn, envelope)? {
        return is(category, None, None);
    }
    let (account, unmarked, unlisted, is_new): (AccountId, bool, bool, bool) = conn
        .prepare_cached(
            "SELECT account_id, header_marks IS NULL, list_id IS NULL,
             junk_due IS NOT NULL AND category_due IS 1 FROM messages WHERE id = ?1",
        )?
        .query_row([message.0], |row| {
            Ok((AccountId(row.get(0)?), row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
    let is_last = last.is_some();
    let mut raw = None;
    let mut found = None;
    if unmarked || (unlisted && tabs.have_list_rules() && envelope.marks.may_name_a_list()) {
        raw = inflated_body(conn, message)?;
        found = raw.as_deref().map(Header::of).or(last);
        let Some(header) = &found else {
            return Ok(Some(Judged::Lacks(Lacking::Header(message))));
        };
        if unmarked {
            envelope.marks = header.marks;
        }
        envelope.list_id.clone_from(&header.list_id);
    }
    let known = wrote_to_sender(conn, envelope)?;
    let went = by_rules_and_model(conn, tabs, account, envelope, known, None, || {
        let raw = match raw.take() {
            Some(raw) => Some(raw),
            None => inflated_body(conn, message)?,
        };
        let is_lacking = raw.is_none() && is_new && !is_last;
        Ok((!is_lacking).then(|| raw.map_or_default(|raw| mail_mime::parse(&raw))))
    })?;
    match went {
        Some((category, rule)) => is(category, found, rule),
        None => Ok(Some(Judged::Lacks(Lacking::Body(message)))),
    }
}

/// Where the rules of the tabs and the model put a message of `account`, and the rule of a tab of the
/// user's own that took it. `known`: the user wrote to its sender. `body` is asked for the message where
/// its header doesn't settle that, and `None` from it is the answer then. `filed` is what the message
/// was filed under before, with its body at hand: it spares reading that again to see whether it marks a
/// transaction.
fn by_rules_and_model(
    conn: &Connection,
    tabs: &Tabs,
    account: AccountId,
    envelope: &Envelope,
    known: bool,
    filed: Option<Category>,
    mut body: impl FnMut() -> Result<Option<ParsedMessage>>,
) -> Result<Option<(Category, Option<TabRule>)>> {
    let taking = tabs.taking(envelope);
    let own = |ruled| {
        let taking = taking.filter(|&&(place, _)| tabs.comes_before(place, ruled));
        taking.map(|(place, rule)| (tabs.at(*place), Some(rule.clone())))
    };
    let by_header = category_by_rules(envelope, known, None);
    let by_header_alone = by_header.filter(|&category| category != Category::Promotions);
    let transaction = own(Some(Category::Updates));
    let whatever_the_body = by_header_alone.is_some() || transaction.is_some();
    if whatever_the_body && let Some(taken) = own(by_header) {
        return Ok(Some(taken));
    }
    if let Some(category) = by_header_alone {
        return Ok(Some((category, None)));
    }
    let transactions_go_to = transaction.map_or(Category::Updates, |(tab, _)| tab);
    let is_no_transaction =
        filed.is_some_and(|filed| ![Category::Updates, transactions_go_to].contains(&filed));
    let (ruled, parsed) = match is_no_transaction {
        true => (by_header, None),
        false => {
            let Some(parsed) = body()? else {
                return Ok(None);
            };
            let html = parsed.html.as_deref().filter(|_| !parsed.is_encrypted());
            (category_by_rules(envelope, known, html), Some(parsed))
        }
    };
    if let Some(taken) = own(ruled) {
        return Ok(Some(taken));
    }
    let category = match ruled {
        Some(category) => Some(category),
        None => by_model(conn, account, tabs, || {
            let parsed = match parsed {
                Some(parsed) => parsed,
                None => body()?.unwrap_or_default(),
            };
            Ok(category_tokens(envelope, &readable(&parsed)))
        })?,
    };
    let category = category.unwrap_or_else(|| fallback_category(envelope.marks));
    Ok(Some((category, None)))
}

/// Where filed messages would go by other tabs.
pub(crate) struct Foresight<'a> {
    conn: &'a Connection,
    tabs: Tabs,
    /// By the address: where the user always files its mail, and whether they wrote to it.
    senders: HashMap<String, (Option<Category>, bool)>,
}

/// Where a message would go.
pub(crate) struct Foreseen {
    pub(crate) category: Category,
    /// Whether the user moved it there, or always files its sender's mail there.
    pub(crate) by_user: bool,
    /// The rule of a tab of the user's own that would take it.
    pub(crate) rule: Option<TabRule>,
}

impl<'a> Foresight<'a> {
    pub(crate) fn new(conn: &'a Connection, tabs: Tabs) -> Self {
        Self {
            conn,
            tabs,
            senders: HashMap::new(),
        }
    }

    /// Where `message` of `account`, now `filed`, would go by what is kept of its header, and by its body
    /// where only that tells.
    pub(crate) fn of(
        &mut self,
        message: MessageId,
        account: AccountId,
        envelope: &Envelope,
        filed: Category,
    ) -> Result<Foreseen> {
        let by_user = |category| Foreseen {
            category,
            by_user: true,
            rule: None,
        };
        if let Some(category) = moved_to(self.conn, message)? {
            return Ok(by_user(category));
        }
        let mut known = false;
        for sender in &envelope.from {
            let (always, wrote) = match self.senders.get(&sender.email) {
                Some(&sender) => sender,
                None => {
                    let alone = Envelope {
                        from: vec![sender.clone()],
                        ..Envelope::default()
                    };
                    let told = (
                        always_from(self.conn, &alone)?,
                        wrote_to_sender(self.conn, &alone)?,
                    );
                    self.senders.insert(sender.email.clone(), told);
                    told
                }
            };
            if let Some(category) = always {
                return Ok(by_user(category));
            }
            known |= wrote;
        }
        let (conn, tabs) = (self.conn, &self.tabs);
        let went = by_rules_and_model(conn, tabs, account, envelope, known, Some(filed), || {
            let raw = inflated_body(conn, message)?;
            Ok(Some(raw.map_or_default(|raw| mail_mime::parse(&raw))))
        })?;
        let (category, rule) = went.unwrap_or((filed, None));
        Ok(Foreseen {
            category,
            by_user: false,
            rule,
        })
    }
}

fn by_model(
    conn: &Connection,
    account: AccountId,
    tabs: &Tabs,
    tokens: impl FnOnce() -> Result<Vec<String>>,
) -> Result<Option<Category>> {
    let categories = tabs.learned();
    let Some(messages) = learned(conn, account, &categories, &[MESSAGES.to_owned()])?.pop() else {
        return Ok(None);
    };
    let messages: Vec<(Category, u32)> = categories.iter().copied().zip(messages).collect();
    if !category_model_is_ready(&messages) {
        return Ok(None);
    }
    let learned = learned(conn, account, &categories, &tokens()?)?;
    Ok(category_by_model(&messages, &learned))
}

/// How often each of `tokens` that was learned was seen in each of `categories`, in no order of the
/// tokens.
fn learned(
    conn: &Connection,
    account: AccountId,
    categories: &[Category],
    tokens: &[String],
) -> Result<Vec<Vec<u32>>> {
    const AT_ONCE: usize = 100;
    let tabs: Vec<u32> = categories.iter().map(|&category| tabs::id(category)).collect();
    let some = ["?"; AT_ONCE].join(", ");
    let mut words = conn.prepare_cached(&format!(
        "SELECT token, tab, seen FROM category_words WHERE account_id = ? AND token IN ({some}) ORDER BY token"
    ))?;
    let mut learned: Vec<Vec<u32>> = Vec::with_capacity(tokens.len());
    for tokens in tokens.chunks(AT_ONCE) {
        let tokens = tokens.iter().map(|token| token as &dyn ToSql);
        let filled = tokens.chain(repeat(&Null as &dyn ToSql)).take(AT_ONCE);
        let asked = once(&account.0 as &dyn ToSql).chain(filled);
        let mut rows = words.query(params_from_iter(asked))?;
        let mut last = None;
        while let Some(row) = rows.next()? {
            let tab: u32 = row.get(1)?;
            let Some(at) = tabs.iter().position(|&wanted| wanted == tab) else {
                continue;
            };
            let token = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
            if last.as_deref() != Some(token) {
                last = Some(token.to_owned());
                learned.push(vec![0; tabs.len()]);
            }
            if let Some(seen) = learned.last_mut() {
                seen[at] = row.get(2)?;
            }
        }
    }
    Ok(learned)
}

/// Where the user always files the mail of a sender of `envelope`.
fn always_from(conn: &Connection, envelope: &Envelope) -> Result<Option<Category>> {
    for sender in &envelope.from {
        if let Some(category) = always(conn, &sender.email.trim().to_lowercase())? {
            return Ok(Some(category));
        }
    }
    Ok(None)
}

fn always(conn: &Connection, email: &str) -> Result<Option<Category>> {
    let category: Option<String> = conn
        .prepare_cached("SELECT category FROM category_senders WHERE address = ?1")?
        .query_row([email], |row| row.get(0))
        .optional()?;
    Ok(category.as_deref().and_then(Category::from_key))
}

/// Once the user opted in, leaves the Inbox copies of each message in `filed` with the keyword of
/// its category and no other category's, whoever put those there.
pub(crate) fn keep_on_server(tx: &Transaction, filed: &[(MessageId, Category)]) -> Result<()> {
    let opted_in = tx
        .prepare_cached("SELECT 1 FROM settings WHERE name = ?1 AND value = '1'")?
        .exists([CATEGORIES_ON_SERVER])?;
    if !opted_in {
        return Ok(());
    }
    for category in Category::BUILT_IN {
        let Some(keyword) = category.keyword() else {
            continue;
        };
        let (mut wrong, mut lacking) = (Vec::new(), Vec::new());
        for &(message, filed_under) in filed {
            let belongs = filed_under == category;
            let copies = copies(
                tx,
                "m.id = ?1 AND b.role = 'inbox'
                 AND (instr(' ' || lower(c.keywords) || ' ', ' ' || lower(?2) || ' ') > 0) != ?3",
                params![message.0, keyword, belongs],
            )?;
            if belongs { &mut lacking } else { &mut wrong }.extend(copies);
        }
        let keyword = keywords(&keyword);
        tell_server(tx, &wrong, StoreMode::Remove, &keyword)?;
        tell_server(tx, &lacking, StoreMode::Add, &keyword)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use engine::testing::FakeServer;
    use engine::{
        Account, Identities, Identity, ImapSession as _, Protocol, SmtpServer, TlsMode, file_lacking,
        sync_account,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::tests::{median, migrations_before, old_profile};
    use crate::{KeySource, TestKey};

    const ACCOUNT: AccountId = AccountId(1);

    /// A store as an upgrade leaves it: two messages of a list, with nothing kept of their headers.
    async fn upgraded() -> (TempDir, Store, FakeServer) {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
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
        file_lacking(&mut imap, &mut store, round.lacking, &mut 0)
            .await
            .unwrap();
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

    /// In how many messages the model saw `word` moved to Updates and to Social.
    fn lessons(store: &Store, word: &str) -> Vec<(u32, u32)> {
        let categories = [Category::Updates, Category::Social];
        learned(&store.conn, ACCOUNT, &categories, &[word.to_owned()])
            .unwrap()
            .into_iter()
            .map(|seen| (seen[0], seen[1]))
            .collect()
    }

    #[tokio::test]
    async fn moved_mail_fetched_again_is_not_learned_from_twice() {
        let (_dir, mut store, server) = upgraded().await;
        let inbox = store.mailboxes(ACCOUNT).unwrap()[0].0;
        let first = |store: &Store| {
            let uid = store.uids(inbox).unwrap()[0];
            store.message_at(inbox, uid).unwrap().unwrap().id
        };
        store
            .move_to_category(&[first(&store)], Category::Social)
            .unwrap();
        store.file_due(ACCOUNT, 10).unwrap();
        server.change_uid_validity("INBOX").unwrap();
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        sync_account(&mut imap, &mut store, ACCOUNT, |_| {})
            .await
            .unwrap();
        store.file_due(ACCOUNT, 10).unwrap();
        let returned = lessons(&store, MESSAGES);
        store
            .move_to_category(&[first(&store)], Category::Updates)
            .unwrap();
        store.file_due(ACCOUNT, 10).unwrap();
        assert_eq!(
            (
                returned,
                lessons(&store, MESSAGES),
                lessons(&store, "from:ann@lists.example")
            ),
            (vec![(0, 1)], vec![(1, 1)], vec![(1, 1)])
        );
    }

    #[tokio::test]
    async fn removing_an_account_forgets_what_was_moved_in_it() {
        let (_dir, mut store, _server) = upgraded().await;
        let inbox = store.mailboxes(ACCOUNT).unwrap()[0].0;
        let uids = store.uids(inbox).unwrap();
        for &uid in &uids {
            let message = store.message_at(inbox, uid).unwrap().unwrap().id;
            store.move_to_category(&[message], Category::Social).unwrap();
        }
        let kept = |store: &Store| -> u32 {
            store
                .conn
                .query_row("SELECT count(*) FROM category_moves", [], |row| row.get(0))
                .unwrap()
        };
        store.remove_messages(inbox, &uids[..1]).unwrap();
        let before = kept(&store);
        store.remove_account(ACCOUNT).unwrap();
        assert_eq!((before, kept(&store)), (1, 0));
    }

    #[tokio::test]
    async fn filing_the_inbox_again_goes_on_from_the_last_id_without_sorting() {
        let (_dir, store, _server) = upgraded().await;
        let plan = crate::query_plan(&store, &next_ids(), [1, 9, 50]);
        assert_eq!(
            plan[0], "SEARCH m USING INTEGER PRIMARY KEY (rowid<?)",
            "{plan:?}"
        );
        assert!(plan.iter().all(|step| !step.contains("TEMP B-TREE")), "{plan:?}");
    }

    #[tokio::test]
    async fn no_mail_goes_to_a_tab_deleted_while_it_was_judged() {
        let (_dir, mut store, _server) = upgraded().await;
        let choir = store.add_tab("Choir").unwrap();
        store
            .set_tab_rules(choir, &[TabRule::From("lists.example".into())])
            .unwrap();
        let round = |store: &Store| -> i64 {
            store
                .conn
                .query_row("SELECT round FROM category_refiling", [], |row| row.get(0))
                .unwrap()
        };
        let before = round(&store);
        let message = MessageId(1);
        let tabs = Tabs::of(&store.conn).unwrap();
        let judged = judge(&store.conn, &tabs, message, Some(Header::default())).unwrap();
        store.delete_tab(choir).unwrap();
        let Some(Judged::Is(verdict)) = judged else {
            panic!("the rule takes it");
        };
        let was = verdict.category;
        file(&mut store, &[verdict]).unwrap();
        assert_eq!(
            (
                was,
                store.category(message).unwrap(),
                store.filed_under(message).unwrap()
            ),
            (choir, Some(Category::Primary), None)
        );
        assert!(
            round(&store) > before,
            "a step of the Inbox filed again starts over"
        );
    }

    /// As [`learned`] was when each of the five had a column (#175).
    fn learned_by_column(conn: &Connection, account: AccountId, tokens: &[String]) -> Vec<Vec<u32>> {
        let some = ["?"; 100].join(", ");
        let mut words = conn
            .prepare_cached(&format!(
                "SELECT token, in_primary, in_updates, in_promotions, in_social, in_forums FROM by_column
                 WHERE account_id = ? AND token IN ({some})"
            ))
            .unwrap();
        let mut learned: HashMap<String, Vec<u32>> = HashMap::new();
        for tokens in tokens.chunks(100) {
            let tokens = tokens.iter().map(|token| token as &dyn ToSql);
            let filled = tokens.chain(repeat(&Null as &dyn ToSql)).take(100);
            let asked = once(&account.0 as &dyn ToSql).chain(filled);
            let mut rows = words.query(params_from_iter(asked)).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for at in 0..5 {
                    let seen = learned.entry(row.get(0).unwrap()).or_insert_with(|| vec![0; 5]);
                    seen[at] = row.get(at + 1).unwrap();
                }
            }
        }
        learned.into_values().collect()
    }

    /// Only the lookup of a message's words changed, so its cost is held against that of all of filing.
    #[tokio::test]
    async fn perf_filing_by_a_row_per_tab_takes_a_tenth_longer_than_by_a_column_at_most() {
        let (_dir, mut store, _server) = upgraded().await;
        let words: Vec<String> = (0..300).map(|n| format!("word{n}")).collect();
        let raw = format!("From: <bob@example.com>\r\n\r\n{}", words.join(" "));
        store.save_body(MessageId(1), raw.as_bytes()).unwrap();
        store
            .conn
            .execute_batch(
                "UPDATE messages SET header_marks = 0;
                 WITH RECURSIVE n (n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM n LIMIT 5000)
                 INSERT INTO category_words (account_id, token, tab, seen)
                     SELECT 1, 'word' || n, id, 1 + (n + id) % 7 FROM n JOIN category_tabs
                     UNION ALL SELECT 1, '', id, 20 FROM category_tabs;
                 CREATE TABLE by_column (account_id, token, junk, good, in_primary, in_updates, in_promotions,
                     in_social, in_forums, PRIMARY KEY (account_id, token)) WITHOUT ROWID;
                 INSERT INTO by_column SELECT account_id, token, 0, 0, max(seen) FILTER (WHERE tab = 1),
                     max(seen) FILTER (WHERE tab = 2), max(seen) FILTER (WHERE tab = 3),
                     max(seen) FILTER (WHERE tab = 4), max(seen) FILTER (WHERE tab = 5)
                     FROM category_words GROUP BY token;",
            )
            .unwrap();
        let tabs = Tabs::of(&store.conn).unwrap();
        let (conn, five) = (&store.conn, &Category::BUILT_IN);
        let filing = median(51, || judge(conn, &tabs, MessageId(1), None).unwrap());
        let by_tab = median(51, || learned(conn, ACCOUNT, five, &words).unwrap());
        let by_column = median(51, || learned_by_column(conn, ACCOUNT, &words));
        println!("filing {filing:?}, of that the words {by_tab:?}, by column {by_column:?}");
        assert!(
            by_tab < by_column + filing / 10,
            "{by_tab:?}, {by_column:?} of {filing:?}"
        );
    }

    #[test]
    fn the_words_of_each_built_in_tab_are_counted_under_its_row() {
        let dir = TempDir::new().unwrap();
        let store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        for category in Category::BUILT_IN {
            let sql = "SELECT id FROM category_tabs WHERE built_in = ?1";
            let id: u32 = store
                .conn
                .query_row(sql, [category.key()], |row| row.get(0))
                .unwrap();
            assert_eq!(tabs::id(category), id, "{category:?}");
        }
    }

    #[test]
    fn a_store_from_before_words_were_kept_per_tab_keeps_what_the_model_and_the_junk_filter_learned() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let old = old_profile(&path, migrations_before("own_tab_words"));
        old.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
             INSERT INTO category_tabs (id, place, name) VALUES (6, 1, 'Choir');
             INSERT INTO category_words (account_id, token, tab, seen) VALUES (1, '', 6, 4), (1, 'sale', 6, 1);
             INSERT INTO junk_tokens
                 (account_id, token, junk, good, in_primary, in_updates, in_promotions, in_social, in_forums)
             VALUES (1, '', 9, 8, 1, 2, 3, 4, 5), (1, 'sale', 7, 0, 0, 0, 3, 0, 0), (1, 'patch', 0, 0, 0, 0, 0, 0, 5);",
        )
        .unwrap();
        drop(old);
        let store = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        let categories = [&Category::BUILT_IN[..], &[Category::Own(6)]].concat();
        let words = [MESSAGES, "sale", "patch"];
        let of_tabs = words.map(|word| {
            learned(&store.conn, ACCOUNT, &categories, &[word.to_owned()])
                .unwrap()
                .concat()
        });
        let junk: Vec<(String, u32, u32)> = store
            .conn
            .prepare("SELECT token, junk, good FROM junk_tokens ORDER BY token")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            of_tabs,
            [[1, 2, 3, 4, 5, 4], [0, 0, 3, 0, 0, 1], [0, 0, 0, 0, 5, 0]]
        );
        assert_eq!(junk, [(String::new(), 9, 8), ("sale".into(), 7, 0)]);
    }
}
