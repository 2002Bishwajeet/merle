//! What a tab would hold with rules that aren't kept yet (#695).

use std::cmp::Reverse;
use std::collections::HashMap;

use engine::{AccountId, Category, Envelope, MailboxId, MessageId, TabRule, ThreadId};
use rusqlite::params;

use crate::categories::Foresight;
use crate::listing::{DatedThread, SNOOZED, sent};
use crate::messages::{decode_addresses, marks_from};
use crate::tabs::Tabs;
use crate::{Result, Store};

/// The threads a tab would hold, and those its rules take that go to a tab above it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabPreview {
    /// Newest first.
    pub threads: Vec<DatedThread>,
    /// What takes a thread's newest message, for those a rule of the tab does.
    pub caught: HashMap<(MailboxId, ThreadId), TakenBy>,
}

/// The first tab that takes a message: the previewed one, or one above it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakenBy {
    pub tab: Category,
    /// `None` for a built-in tab, which goes by the header.
    pub rule: Option<TabRule>,
}

impl TabPreview {
    /// How many of the threads go to a tab above `tab`.
    pub fn above(&self, tab: Category) -> usize {
        self.caught.values().filter(|taken| taken.tab != tab).count()
    }
}

/// Every thread of a mailbox by its newest message there. That is mostly the one with the highest id too.
fn newest_messages() -> String {
    format!(
        "SELECT t.thread_id, t.newest_date, t.newest_id, t.category, m.id, m.sender, m.subject, m.list_id,
         m.header_marks, m.account_id
         FROM mailbox_threads t CROSS JOIN messages m
         ON m.id = coalesce(
             (SELECT id FROM messages WHERE id = t.newest_id AND coalesce(date, -1) = t.newest_date),
             (SELECT n.id FROM messages n CROSS JOIN mailbox_messages c
              WHERE n.thread_id = t.thread_id AND c.message_id = n.id AND c.mailbox_id = t.mailbox_id
              AND NOT {SNOOZED} ORDER BY coalesce(n.date, -1) DESC, n.id DESC LIMIT 1))
         WHERE t.mailbox_id = ?1"
    )
}

impl Store {
    /// The threads of `mailboxes` that `tab`, one of the user's own, would hold if `rules` were its
    /// rules, each by its newest message there. Those its rules take that go to a tab above are among
    /// them. A rule no message can be found by is left out, and a list only finds mail whose List-Id is
    /// kept, as it is once the rule is. `None` once `wanted` says no. Reads every thread: call it off
    /// the UI thread.
    pub fn preview_tab(
        &self,
        tab: Category,
        rules: &[TabRule],
        mailboxes: &[MailboxId],
        wanted: impl Fn() -> bool,
    ) -> Result<Option<TabPreview>> {
        let rules: Vec<_> = rules
            .iter()
            .filter_map(|rule| rule.clone().tidied().ok())
            .collect();
        let tabs = Tabs::with_rules(&self.conn, tab, &rules)?;
        let mut foresight = Foresight::new(&self.conn, tabs);
        let filed_here = tab.key();
        let mut held = Vec::new();
        let mut newest = self.conn.prepare_cached(&newest_messages())?;
        for &mailbox in mailboxes {
            let mut rows = newest.query([mailbox.0])?;
            while let Some(row) = rows.next()? {
                if !wanted() {
                    return Ok(None);
                }
                let envelope = Envelope {
                    from: decode_addresses(&row.get::<_, String>(5)?),
                    subject: row.get(6)?,
                    list_id: row.get(7)?,
                    marks: row.get::<_, Option<u8>>(8)?.map_or_default(marks_from),
                    ..Envelope::default()
                };
                let matches = rules.iter().any(|rule| rule.takes(&envelope));
                let filed: String = row.get(3)?;
                if !matches && filed != filed_here {
                    continue;
                }
                let filed = Category::from_key(&filed).unwrap_or_default();
                let message = MessageId(row.get(4)?);
                let account = AccountId(row.get(9)?);
                let foreseen = foresight.of(message, account, &envelope, filed)?;
                let taken = (matches && !foreseen.by_user).then_some(TakenBy {
                    tab: foreseen.category,
                    rule: foreseen.rule,
                });
                if foreseen.category != tab && taken.is_none() {
                    continue;
                }
                let order: (i64, u64, u64) = (row.get(1)?, row.get(2)?, mailbox.0);
                held.push((order, (mailbox, ThreadId(row.get(0)?)), taken));
            }
        }
        held.sort_unstable_by_key(|&(order, ..)| Reverse(order));
        let mut preview = TabPreview::default();
        for ((date, ..), thread, taken) in held {
            preview.threads.push((thread, sent(date)));
            preview.caught.extend(taken.map(|taken| (thread, taken)));
        }
        Ok(Some(preview))
    }

    /// How many threads of `mailboxes` are listed under each category that has any.
    pub fn filed_counts(&self, mailboxes: &[MailboxId]) -> Result<HashMap<Category, usize>> {
        let mut counts = HashMap::new();
        let mut filed = self.conn.prepare_cached(
            "SELECT category, count(*) FROM mailbox_threads WHERE mailbox_id = ?1 GROUP BY category",
        )?;
        for mailbox in mailboxes {
            let mut rows = filed.query(params![mailbox.0])?;
            while let Some(row) = rows.next()? {
                let category = Category::from_key(&row.get::<_, String>(0)?).unwrap_or_default();
                *counts.entry(category).or_default() += row.get::<_, usize>(1)?;
            }
        }
        Ok(counts)
    }
}
