//! The message rules (#163): what the user keeps, and the mail they run on.

use engine::{
    AccountId, Action, Condition, MailboxRole, Matches, MessageId, Operator, Reverse, Rule, RuleAction,
    RuleBatch, RuleId, RuleMail, RuleNeeds, RuleRefused, RuleScope, RuleStore, StoreMode, TextField, Uid,
    UidRange, Undo, header_fields,
};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::messages::{MAILBOX_COLUMNS, MESSAGE_COLUMNS, inflated_body, stored_mailbox, stored_message};
use crate::outbox::{header_ids, messages_at, queue_in};
use crate::{Result, Store};

const OPERATORS: [(Operator, &str); 5] = [
    (Operator::Contains, "contains"),
    (Operator::ContainsNot, "contains-not"),
    (Operator::Is, "is"),
    (Operator::BeginsWith, "begins"),
    (Operator::EndsWith, "ends"),
];

impl Store {
    /// The rules of `account`, in the order they run.
    pub fn rules(&self, account: AccountId) -> Result<Vec<(RuleId, Rule)>> {
        rules(&self.conn, account)
    }

    /// Keeps `rule` in place of the one called `id`, or as a new one. A new rule, and one that changes
    /// account, runs after the account's others. Mail that arrived before is only gone through when the
    /// user asks.
    pub fn save_rule(&mut self, id: Option<RuleId>, rule: Rule) -> Result<RuleId> {
        let rule = rule.tidied()?;
        let tx = self.write()?;
        let last = "(SELECT coalesce(max(place), -1) + 1 FROM rules WHERE account_id = ?2)";
        let id = tx
            .query_row(
                &match id {
                    Some(_) => format!(
                        "UPDATE rules SET place = iif(account_id = ?2, place, {last}), account_id = ?2, name = ?3,
                         enabled = ?4, match_any = ?5 WHERE id = ?1 RETURNING id"
                    ),
                    None => format!(
                        "INSERT INTO rules (id, account_id, place, name, enabled, match_any)
                         VALUES (?1, ?2, {last}, ?3, ?4, ?5) RETURNING id"
                    ),
                },
                params![
                    id.map(|id| id.0),
                    rule.account.0,
                    rule.name,
                    rule.enabled,
                    rule.matches == Matches::Any
                ],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(RuleRefused::Deleted)?;
        tx.execute("DELETE FROM rule_conditions WHERE rule = ?1", [id])?;
        for condition in &rule.conditions {
            let (field, header, operator, value) = condition_columns(condition);
            tx.execute(
                "INSERT INTO rule_conditions (rule, field, header, operator, value) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, field, header, operator, value],
            )?;
        }
        tx.execute("DELETE FROM rule_actions WHERE rule = ?1", [id])?;
        for action in &rule.actions {
            let (kind, value) = action_columns(action);
            tx.execute(
                "INSERT INTO rule_actions (rule, kind, value) VALUES (?1, ?2, ?3)",
                params![id, kind, value],
            )?;
        }
        tx.commit()?;
        Ok(RuleId(id))
    }

    pub fn enable_rule(&mut self, id: RuleId, enabled: bool) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE rules SET enabled = ?2 WHERE id = ?1",
            params![id.0, enabled],
        )?;
        still_there(changed)
    }

    /// Moves the rule to `place` among those of its account, or to the end.
    pub fn move_rule(&mut self, id: RuleId, place: usize) -> Result<()> {
        let tx = self.write()?;
        let mut order: Vec<u64> = tx
            .prepare(
                "SELECT id FROM rules WHERE account_id = (SELECT account_id FROM rules WHERE id = ?1)
                 ORDER BY place",
            )?
            .query_map([id.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let from = order.iter().position(|&other| other == id.0);
        order.remove(from.ok_or(RuleRefused::Deleted)?);
        order.insert(place.min(order.len()), id.0);
        for (place, id) in order.iter().enumerate() {
            tx.execute("UPDATE rules SET place = ?2 WHERE id = ?1", params![id, place])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_rule(&mut self, id: RuleId) -> Result<()> {
        still_there(self.conn.execute("DELETE FROM rules WHERE id = ?1", [id.0])?)
    }
}

fn still_there(changed: usize) -> Result<()> {
    match changed {
        0 => Err(RuleRefused::Deleted.into()),
        _ => Ok(()),
    }
}

/// Has the rules of `account` that put mail in the folder `from`, or one in it, put it in `to`.
pub(crate) fn follow_rename(tx: &Transaction, account: AccountId, from: &str, to: &str) -> Result<()> {
    tx.execute(
        "UPDATE rule_actions SET value = ?3 || substr(value, length(?2) + 1)
         WHERE kind IN ('move', 'copy') AND rule IN (SELECT id FROM rules WHERE account_id = ?1)
         AND (value = ?2 OR substr(value, 1, length(?2) + 1) = ?2 ||
             (SELECT delimiter FROM mailboxes WHERE account_id = ?1 AND delimiter IS NOT NULL LIMIT 1))",
        params![account.0, from, to],
    )?;
    Ok(())
}

fn rules(conn: &Connection, account: AccountId) -> Result<Vec<(RuleId, Rule)>> {
    let mut rules = conn
        .prepare_cached(
            "SELECT id, name, enabled, match_any FROM rules WHERE account_id = ?1 ORDER BY place",
        )?
        .query_map([account.0], |row| {
            let rule = Rule {
                account,
                name: row.get(1)?,
                enabled: row.get(2)?,
                matches: match row.get(3)? {
                    true => Matches::Any,
                    false => Matches::All,
                },
                conditions: Vec::new(),
                actions: Vec::new(),
            };
            Ok((RuleId(row.get(0)?), rule))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut conditions = conn.prepare_cached(
        "SELECT field, header, operator, value FROM rule_conditions WHERE rule = ?1 ORDER BY id",
    )?;
    let mut actions =
        conn.prepare_cached("SELECT kind, value FROM rule_actions WHERE rule = ?1 ORDER BY id")?;
    for (id, rule) in &mut rules {
        rule.conditions = conditions
            .query_map([id.0], condition)?
            .collect::<rusqlite::Result<_>>()?;
        rule.actions = actions
            .query_map([id.0], action)?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(rules)
}

/// The `field`, `header`, `operator` and `value` of a row of `rule_conditions`.
fn condition_columns(condition: &Condition) -> (&'static str, Option<&str>, Option<&'static str>, String) {
    match condition {
        Condition::Text {
            field,
            operator,
            value,
        } => {
            let (field, header) = match field {
                TextField::From => ("from", None),
                TextField::Recipients => ("recipients", None),
                TextField::Subject => ("subject", None),
                TextField::Header(name) => ("header", Some(name.as_str())),
            };
            let operator = OPERATORS.iter().find(|(known, _)| known == operator);
            (field, header, operator.map(|(_, name)| *name), value.clone())
        }
        Condition::LargerThan(bytes) => ("larger", None, None, bytes.to_string()),
        Condition::SmallerThan(bytes) => ("smaller", None, None, bytes.to_string()),
        Condition::Attachment(wanted) => ("attachment", None, None, u8::from(*wanted).to_string()),
    }
}

fn condition(row: &Row) -> rusqlite::Result<Condition> {
    let (field, value): (String, String) = (row.get(0)?, row.get(3)?);
    let bytes = || value.parse().map_err(|_| unknown(3, &value));
    let field = match field.as_str() {
        "from" => TextField::From,
        "recipients" => TextField::Recipients,
        "subject" => TextField::Subject,
        "header" => TextField::Header(row.get(1)?),
        "larger" => return Ok(Condition::LargerThan(bytes()?)),
        "smaller" => return Ok(Condition::SmallerThan(bytes()?)),
        "attachment" => return Ok(Condition::Attachment(value == "1")),
        _ => return Err(unknown(0, &field)),
    };
    let operator: String = row.get(2)?;
    let known = OPERATORS.iter().find(|(_, name)| *name == operator);
    let operator = known.ok_or_else(|| unknown(2, &operator))?.0;
    Ok(Condition::Text {
        field,
        operator,
        value,
    })
}

/// The `kind` and `value` of a row of `rule_actions`.
fn action_columns(action: &RuleAction) -> (&'static str, &str) {
    match action {
        RuleAction::Move(folder) => ("move", folder),
        RuleAction::Copy(folder) => ("copy", folder),
        RuleAction::MarkRead => ("read", ""),
        RuleAction::Flag => ("flag", ""),
        RuleAction::Tag(tag) => ("tag", tag),
        RuleAction::Delete => ("delete", ""),
        RuleAction::Stop => ("stop", ""),
    }
}

fn action(row: &Row) -> rusqlite::Result<RuleAction> {
    let kind: String = row.get(0)?;
    Ok(match kind.as_str() {
        "move" => RuleAction::Move(row.get(1)?),
        "copy" => RuleAction::Copy(row.get(1)?),
        "read" => RuleAction::MarkRead,
        "flag" => RuleAction::Flag,
        "tag" => RuleAction::Tag(row.get(1)?),
        "delete" => RuleAction::Delete,
        "stop" => RuleAction::Stop,
        _ => return Err(unknown(0, &kind)),
    })
}

fn unknown(column: usize, value: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, format!("unknown {value:?}").into())
}

impl RuleStore for Store {
    fn rules_to_run(&self, account: AccountId) -> engine::Result<Vec<Rule>> {
        let folders: Vec<String> = Store::mailboxes(self, account)?
            .into_iter()
            .map(|(_, mailbox)| mailbox.name)
            .collect();
        let rules = self.rules(account)?.into_iter().map(|(_, rule)| rule);
        Ok(rules
            .filter(|rule| rule.enabled && rule.folders().all(|name| folders.iter().any(|f| f == name)))
            .collect())
    }

    fn mail_to_rule(
        &self,
        account: AccountId,
        scope: RuleScope,
        after: Option<Uid>,
        needs: RuleNeeds,
        limit: usize,
    ) -> engine::Result<Option<RuleBatch>> {
        Ok(next_batch(&self.conn, account, scope, after, needs, limit)?)
    }

    fn apply_rules(
        &mut self,
        account: AccountId,
        scope: RuleScope,
        batch: &RuleBatch,
        actions: &[Action],
    ) -> engine::Result<Option<Vec<Undo>>> {
        Ok(apply(self, account, scope, batch, actions)?)
    }
}

fn next_batch(
    conn: &Connection,
    account: AccountId,
    scope: RuleScope,
    after: Option<Uid>,
    needs: RuleNeeds,
    limit: usize,
) -> Result<Option<RuleBatch>> {
    let found = conn
        .prepare_cached(&format!(
            "SELECT {MAILBOX_COLUMNS}, b.keywords, coalesce(b.ruled_up_to, 0) FROM mailboxes b
             WHERE b.account_id = ?1 AND iif(?2 IS NULL, b.role = 'inbox', b.id = ?2)"
        ))?
        .query_row(
            params![
                account.0,
                match scope {
                    RuleScope::NewMail => None,
                    RuleScope::Mailbox(id) => Some(id.0),
                }
            ],
            |row| Ok((stored_mailbox(row)?, row.get(9)?, row.get(10)?)),
        )
        .optional()?;
    let Some(((id, mailbox), keeps_keywords, ruled_up_to)) = found else {
        return Ok(None);
    };
    let Some(sync) = mailbox.sync else {
        return Ok(None);
    };
    let after = after.map_or(0, Uid::get);
    // Past UIDNEXT sync is still storing mail, the newest first.
    let (after, below) = match scope {
        RuleScope::NewMail => (after.max(ruled_up_to), sync.uid_next.get()),
        RuleScope::Mailbox(_) if mailbox.role == Some(MailboxRole::Inbox) => {
            (after, ruled_up_to.saturating_add(1))
        }
        RuleScope::Mailbox(_) => (after, u32::MAX),
    };
    let copies = conn
        .prepare_cached(&format!(
            "SELECT {MESSAGE_COLUMNS}, m.ruled FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
             WHERE c.mailbox_id = ?1 AND c.uid > ?2 AND c.uid < ?3 ORDER BY c.uid LIMIT ?4"
        ))?
        .query_map(params![id.0, after, below, limit], |row| {
            Ok((stored_message(row)?, row.get::<_, bool>(19)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let uids = || copies.iter().filter_map(|(message, _)| message.uid);
    let Some(span) = uids()
        .min()
        .zip(uids().max())
        .and_then(|(first, last)| UidRange::new(first, last))
    else {
        return Ok(None);
    };
    let mut folders = conn.prepare_cached(
        "SELECT b.name FROM mailbox_messages c JOIN mailboxes b ON b.id = c.mailbox_id WHERE c.message_id = ?1",
    )?;
    let mut mail = Vec::with_capacity(copies.len());
    for (message, ruled) in copies {
        let Some(uid) = message.uid.filter(|_| !ruled || scope != RuleScope::NewMail) else {
            continue;
        };
        let mut due = RuleMail {
            envelope: message.envelope,
            flags: message.flags,
            folders: folders
                .query_map([message.id.0], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?,
            ..RuleMail::default()
        };
        if message.body_fetched && (needs.header || needs.structure) {
            read_body(conn, message.id, &mut due)?;
        }
        mail.push((uid, due));
    }
    Ok(Some(RuleBatch {
        id,
        mailbox,
        uid_validity: sync.uid_validity,
        keeps_keywords,
        span,
        mail,
    }))
}

/// Fills in what the stored body of `message` tells: its header, and when all of it is stored its size
/// and whether it has an attachment. One that can't be read tells nothing.
fn read_body(conn: &Connection, message: MessageId, mail: &mut RuleMail) -> Result<()> {
    let Ok(Some(raw)) = inflated_body(conn, message) else {
        return Ok(());
    };
    mail.header = Some(header_fields(&raw));
    let (complete, attached) = conn
        .prepare_cached(
            "SELECT complete, EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = b.message_id)
             FROM bodies b WHERE b.message_id = ?1",
        )?
        .query_row([message.0], |row| Ok((row.get::<_, bool>(0)?, row.get(1)?)))?;
    if complete {
        mail.size = u64::try_from(raw.len()).ok();
        mail.attachment = Some(attached);
    }
    Ok(())
}

fn apply(
    store: &mut Store,
    account: AccountId,
    scope: RuleScope,
    batch: &RuleBatch,
    actions: &[Action],
) -> Result<Option<Vec<Undo>>> {
    let tx = store.write()?;
    if scope == RuleScope::NewMail {
        let first = tx.execute(
            "UPDATE mailboxes SET ruled_up_to = ?4
             WHERE id = ?1 AND uid_validity = ?2 AND coalesce(ruled_up_to, 0) < ?3",
            params![
                batch.id.0,
                batch.uid_validity.get(),
                batch.span.first().get(),
                batch.span.last().get()
            ],
        )?;
        if first == 0 {
            return Ok(None);
        }
    }
    {
        let mut ruled = tx.prepare_cached(
            "UPDATE messages SET ruled = 1
             WHERE id = (SELECT message_id FROM mailbox_messages WHERE mailbox_id = ?1 AND uid = ?2)",
        )?;
        for (uid, _) in &batch.mail {
            ruled.execute(params![batch.id.0, uid.get()])?;
        }
    }
    let mut undos = Vec::with_capacity(actions.len());
    for (at, action) in actions.iter().enumerate() {
        let mut undo = queue_in(&tx, account, action)?;
        if let Reverse::Queue(Action::Flag {
            messages,
            mode: StoreMode::Remove,
            flags,
        }) = &undo.reverse
            && actions[at + 1..]
                .iter()
                .any(|later| takes_any(later, &messages.uids))
            && let Some(message_ids) = header_ids(&tx, &messages_at(&tx, batch.id, &messages.uids)?)?
        {
            undo.reverse = Reverse::Queue(Action::Unflag {
                messages: messages.clone(),
                message_ids,
                flags: flags.clone(),
            });
        }
        undos.push(undo);
    }
    tx.commit()?;
    Ok(Some(undos))
}

/// Whether `action` takes one of `uids` out of its folder, to come back under another UID.
fn takes_any(action: &Action, uids: &[Uid]) -> bool {
    match action {
        Action::Move { messages, .. } | Action::Trash { messages } => {
            messages.uids.iter().any(|uid| uids.contains(uid))
        }
        _ => false,
    }
}
