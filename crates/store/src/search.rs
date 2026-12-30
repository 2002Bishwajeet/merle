use engine::{MailboxId, MessageId, Query, ServerHit, Term};
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use crate::messages::{FIRST_COPY, FLAGGED, MESSAGE_COLUMNS, SEEN, stored_message};
use crate::{Result, Store, StoredMessage};

const IN_INDEX: &str = "m.id IN (SELECT rowid FROM search WHERE search MATCH ?)";

/// [`FIRST_COPY`] in one mailbox.
const COPY_WITHIN: &str = "JOIN mailbox_messages c ON c.rowid = \
    (SELECT min(rowid) FROM mailbox_messages WHERE message_id = m.id AND mailbox_id = ?)";

/// How search results are sorted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Order {
    /// Best match first, or newest first for a query without words.
    #[default]
    Relevance,
    Newest,
}

/// What a search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The first stored copy of each message.
    pub messages: Vec<StoredMessage>,
    /// No message matched every word, so `messages` match any of them ([`Query::any_word`]).
    pub any_word: bool,
    /// Messages that only the server has, from [`Store::widen`].
    pub server: Vec<ServerHit>,
}

/// Which messages a search looks at.
#[derive(Clone, Copy, Default)]
struct Among<'a> {
    only: Option<MessageId>,
    /// Those with a copy in none of these mailboxes.
    hidden: &'a [MailboxId],
    /// Those with a copy in this mailbox, as that copy has them, rather than each one's first copy.
    within: Option<MailboxId>,
}

impl Store {
    /// Up to `limit` messages matching `query`. A word or phrase matches the words starting with
    /// it in the sender, recipients, subject or body, whatever their case and accents; a
    /// one-letter word matches only itself, since as a prefix it would match nearly every
    /// message. When no message matches every word, those matching any word are found instead.
    /// An empty query finds the newest messages.
    pub fn search(&self, query: &Query, order: Order, limit: usize) -> Result<Found> {
        self.search_excluding(query, order, limit, &[])
    }

    /// [`Store::search`] over the messages with no copy in any of the `hidden` mailboxes. They
    /// are left out in the query itself, so they count neither toward `limit` nor toward whether
    /// any message matched every word.
    pub fn search_excluding(
        &self,
        query: &Query,
        order: Order,
        limit: usize,
        hidden: &[MailboxId],
    ) -> Result<Found> {
        let among = Among {
            hidden,
            ..Among::default()
        };
        let (messages, any_word) = every_word_or_any(query, |query| self.select(query, order, limit, among))?;
        Ok(Found {
            messages,
            any_word,
            server: Vec::new(),
        })
    }

    /// The ids of every message [`Store::search`] finds without a limit, and whether they match only
    /// any of the words ([`Found::any_word`]). `within` finds those with a copy in that mailbox, as it
    /// is flagged there.
    pub fn search_ids(
        &self,
        query: &Query,
        order: Order,
        within: Option<MailboxId>,
    ) -> Result<(Vec<MessageId>, bool)> {
        let among = Among {
            within,
            ..Among::default()
        };
        every_word_or_any(query, |query| {
            self.read(select_sql("m.id", query, order, usize::MAX, among), |row| {
                Ok(MessageId(row.get(0)?))
            })
        })
    }

    /// The message `hit` is, when the store holds it under the same UIDVALIDITY.
    pub fn stored_hit(&self, hit: &ServerHit) -> Result<Option<StoredMessage>> {
        let mut stored = self.conn.prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
             JOIN mailboxes b ON b.id = c.mailbox_id
             WHERE b.account_id = ?1 AND b.name = ?2 AND b.uid_validity = ?3 AND c.uid = ?4"
        ))?;
        let place = params![
            hit.account.0,
            hit.mailbox,
            hit.uid_validity.get(),
            hit.summary.uid.get()
        ];
        Ok(stored.query_row(place, stored_message).optional()?)
    }

    /// Adds the server's `hits` for `query` that `found` lacks: as the stored message when the
    /// store holds it under the same UIDVALIDITY and it could match `query`, else as they are. A
    /// stored message whose body is fetched is added only if it matches; one whose body is not
    /// only if what the store knows of it doesn't rule it out. What was found stays, so a server
    /// search only widens the results.
    pub fn widen(&self, query: &Query, found: &mut Found, hits: Vec<ServerHit>) -> Result<()> {
        let unfetched = unfetched_body(query, true);
        for hit in hits {
            match self.stored_hit(&hit)? {
                Some(message) if !found.messages.iter().any(|m| m.id == message.id) => {
                    let possible = match message.body_fetched {
                        true => query,
                        false => &unfetched,
                    };
                    if self.could_match(possible, message.id)? {
                        found.messages.push(message);
                    }
                }
                None if !found.server.contains(&hit) => found.server.push(hit),
                _ => {}
            }
        }
        Ok(())
    }

    fn could_match(&self, query: &Query, id: MessageId) -> Result<bool> {
        let among = Among {
            only: Some(id),
            ..Among::default()
        };
        Ok(!self.select(query, Order::Newest, 1, among)?.is_empty())
    }

    fn select(&self, query: &Query, order: Order, limit: usize, among: Among) -> Result<Vec<StoredMessage>> {
        self.read(
            select_sql(MESSAGE_COLUMNS, query, order, limit, among),
            stored_message,
        )
    }

    fn read<T>(
        &self,
        (sql, params): (String, Vec<Value>),
        row: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// What `find` finds for `query`, or when that is nothing, for any of its words, which the second value
/// says.
fn every_word_or_any<T>(query: &Query, find: impl Fn(&Query) -> Result<Vec<T>>) -> Result<(Vec<T>, bool)> {
    let found = find(query)?;
    if let (true, Some(any_word)) = (found.is_empty(), query.any_word()) {
        let found = find(&any_word)?;
        let any_word = !found.is_empty();
        return Ok((found, any_word));
    }
    Ok((found, false))
}

/// The statement and its parameters that read `columns` of what a search finds.
fn select_sql(
    columns: &str,
    query: &Query,
    order: Order,
    limit: usize,
    among: Among,
) -> (String, Vec<Value>) {
    let parts = match query {
        Query::And(parts) => parts.as_slice(),
        query => std::slice::from_ref(query),
    };
    let (ranked, filters): (Vec<&Query>, Vec<&Query>) = parts.iter().partition(|part| fts(part).is_some());
    let mut params = Vec::new();
    let copy = match among.within {
        None => FIRST_COPY,
        Some(mailbox) => {
            params.push(id(mailbox.0));
            COPY_WITHIN
        }
    };
    let mut conditions = Vec::new();
    let source = match ranked.is_empty() {
        true => "messages m",
        false => {
            let expressions: Vec<String> = ranked.iter().filter_map(|part| fts(part)).collect();
            params.push(Value::Text(expressions.join(" AND ")));
            conditions.push("search MATCH ?".to_owned());
            "search JOIN messages m ON m.id = search.rowid"
        }
    };
    conditions.extend(filters.iter().map(|filter| condition(filter, &mut params)));
    if let Some(message) = among.only {
        params.push(id(message.0));
        conditions.push("m.id = ?".to_owned());
    }
    if !among.hidden.is_empty() {
        let marks = vec!["?"; among.hidden.len()].join(", ");
        params.extend(among.hidden.iter().map(|mailbox| id(mailbox.0)));
        conditions.push(format!(
            "NOT EXISTS (SELECT 1 FROM mailbox_messages x \
                 WHERE x.message_id = m.id AND x.mailbox_id IN ({marks}))"
        ));
    }
    conditions.push("1".to_owned());
    let sort = match (order, ranked.is_empty()) {
        (Order::Relevance, false) => "search.rank",
        _ => "m.date DESC, m.id DESC",
    };
    params.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
    let sql = format!(
        "SELECT {columns} FROM {source} {copy} WHERE {} ORDER BY {sort} LIMIT ?",
        conditions.join(" AND ")
    );
    (sql, params)
}

fn id(id: u64) -> Value {
    Value::Integer(i64::try_from(id).unwrap_or(i64::MAX))
}

/// What `query` asks of a message whose body is not fetched: words that must match may be in the
/// body and an attachment may be there, so they are taken to match; negated, they must still be
/// absent from what is stored.
fn unfetched_body(query: &Query, positive: bool) -> Query {
    match query {
        Query::And(parts) => Query::And(parts.iter().map(|p| unfetched_body(p, positive)).collect()),
        Query::Or(parts) => Query::Or(parts.iter().map(|p| unfetched_body(p, positive)).collect()),
        Query::Not(inner) => Query::Not(Box::new(unfetched_body(inner, !positive))),
        Query::Term(Term::Text(_) | Term::Body(_) | Term::HasAttachment) if positive => {
            Query::And(Vec::new())
        }
        Query::Term(_) => query.clone(),
    }
}

/// The FTS5 expression for a query made only of words and phrases, `AND` and `OR`.
fn fts(query: &Query) -> Option<String> {
    let (parts, joiner) = match query {
        Query::Term(term) => return phrase(term),
        Query::And(parts) => (parts, " AND "),
        Query::Or(parts) => (parts, " OR "),
        Query::Not(_) => return None,
    };
    let expressions = parts.iter().map(fts).collect::<Option<Vec<_>>>()?;
    (!expressions.is_empty()).then(|| format!("({})", expressions.join(joiner)))
}

/// A word or phrase as a quoted FTS5 phrase, so user input never parses as FTS5 syntax, in its
/// column, its last word a prefix unless it is a single letter.
fn phrase(term: &Term) -> Option<String> {
    let (column, text) = match term {
        Term::Text(text) => ("", text),
        Term::From(text) => ("sender : ", text),
        Term::To(text) => ("recipients : ", text),
        Term::Subject(text) => ("subject : ", text),
        Term::Body(text) => ("body : ", text),
        _ => return None,
    };
    let last_word = text
        .split(|c: char| !c.is_alphanumeric())
        .rfind(|w| !w.is_empty());
    let prefix = match last_word?.chars().nth(1) {
        Some(_) => "*",
        None => "",
    };
    Some(format!("{column}\"{}\"{prefix}", text.replace('"', "\"\"")))
}

/// The SQL condition for `query` over `m`, a message, and `c`, its first copy.
fn condition(query: &Query, params: &mut Vec<Value>) -> String {
    let (parts, joiner, empty) = match query {
        Query::Term(term) => return term_condition(term, params),
        Query::Not(inner) => return format!("NOT ({})", condition(inner, params)),
        Query::And(parts) => (parts, " AND ", "1"),
        Query::Or(parts) => (parts, " OR ", "0"),
    };
    if let Some(expression) = fts(query) {
        params.push(Value::Text(expression));
        return IN_INDEX.to_owned();
    }
    if parts.is_empty() {
        return empty.to_owned();
    }
    let conditions: Vec<String> = parts.iter().map(|part| condition(part, params)).collect();
    format!("({})", conditions.join(joiner))
}

fn term_condition(term: &Term, params: &mut Vec<Value>) -> String {
    let (sql, param) = match term {
        Term::HasAttachment => (
            "EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = m.id)".to_owned(),
            None,
        ),
        Term::Unread => (format!("(c.flags & {SEEN} = 0)"), None),
        Term::Read => (format!("(c.flags & {SEEN} != 0)"), None),
        Term::Starred => (format!("(c.flags & {FLAGGED} != 0)"), None),
        Term::Before(day) => (
            "IFNULL(m.date < ?, 0)".to_owned(),
            Some(Value::Integer(day.unix_seconds())),
        ),
        Term::After(day) => (
            "IFNULL(m.date >= ?, 0)".to_owned(),
            Some(Value::Integer(day.unix_seconds())),
        ),
        text => match phrase(text) {
            Some(expression) => (IN_INDEX.to_owned(), Some(Value::Text(expression))),
            None => ("0".to_owned(), None),
        },
    };
    params.extend(param);
    sql
}

#[cfg(test)]
mod tests {
    use engine::Query;
    use tempfile::TempDir;

    use super::*;
    use crate::key::{KeySource, TestKey};
    use crate::query_plan;

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        (dir, store)
    }

    fn plan(store: &Store, query: &str, order: Order) -> Vec<String> {
        let (sql, params) = select_sql(MESSAGE_COLUMNS, &Query::parse(query), order, 50, Among::default());
        query_plan(store, &sql, params)
    }

    /// What follows the driving table: each hit's first copy and whether its body is complete,
    /// by key.
    const EACH_HIT: [&str; 5] = [
        "SEARCH c USING INTEGER PRIMARY KEY (rowid=?)",
        "CORRELATED SCALAR SUBQUERY 2",
        "SEARCH mailbox_messages USING COVERING INDEX mailbox_messages_by_message (message_id=?)",
        "CORRELATED SCALAR SUBQUERY 1",
        "SEARCH bodies USING INTEGER PRIMARY KEY (rowid=?)",
    ];
    const SORT: &str = "USE TEMP B-TREE FOR ORDER BY";

    #[test]
    fn searching_reads_the_search_index_without_scanning_messages() {
        let (_dir, store) = store();
        for query in [
            "w1ord",
            "sender42",
            "w10ord w20ord w30ord",
            "from:sender42 (w2a OR w3) -is:starred",
        ] {
            // FTS5 hands hits out by rank itself (plan 32); by date they are sorted.
            for (order, index, sort) in [
                (Order::Relevance, "32:M4", None),
                (Order::Newest, "0:M4", Some(SORT)),
            ] {
                let mut expected = vec![
                    format!("SCAN search VIRTUAL TABLE INDEX {index}"),
                    "SEARCH m USING INTEGER PRIMARY KEY (rowid=?)".to_owned(),
                ];
                expected.extend(EACH_HIT.into_iter().chain(sort).map(str::to_owned));
                assert_eq!(plan(&store, query, order), expected, "{query} {order:?}");
            }
        }
    }

    #[test]
    fn a_search_within_a_mailbox_finds_each_hits_copy_by_its_message() {
        let (_dir, store) = store();
        let among = Among {
            within: Some(MailboxId(1)),
            ..Among::default()
        };
        let (sql, params) = select_sql("m.id", &Query::parse("w1ord"), Order::Relevance, 50, among);
        assert_eq!(
            query_plan(&store, &sql, params),
            [
                "SCAN search VIRTUAL TABLE INDEX 32:M4",
                "SEARCH m USING INTEGER PRIMARY KEY (rowid=?)",
                "SEARCH c USING INTEGER PRIMARY KEY (rowid=?)",
                "CORRELATED SCALAR SUBQUERY 1",
                "SEARCH mailbox_messages USING INDEX mailbox_messages_by_message (message_id=?)",
            ]
        );
    }

    #[test]
    fn a_search_of_filters_alone_walks_messages_once() {
        let (_dir, store) = store();
        for (query, negated) in [
            ("is:unread", &[][..]),
            (
                "-w1ord",
                &[
                    "LIST SUBQUERY 3",
                    "SCAN search VIRTUAL TABLE INDEX 0:M4",
                    "CREATE BLOOM FILTER",
                ][..],
            ),
        ] {
            let mut expected = vec!["SCAN m USING INDEX messages_by_thread"];
            expected.extend(negated.iter().chain(&EACH_HIT));
            expected.push(SORT);
            assert_eq!(plan(&store, query, Order::Relevance), expected, "{query}");
        }
    }
}
