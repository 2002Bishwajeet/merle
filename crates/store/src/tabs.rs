//! The tabs over the Inbox (#692): which there are, their order, and the rules of the user's own.

use engine::{Categories, Category, Envelope, MAX_TAB_RULES, MessageId, Tab, TabRefused, TabRule};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::categories::keep_on_server;
use crate::{Result, Store};

/// The key of a row of `category_tabs`, as [`Category::key`].
const KEY: &str = "coalesce(built_in, 'own-' || id)";

/// What filing mail asks of the tabs.
pub(crate) struct Tabs {
    /// In order, each with whether the model learns from what is moved there.
    tabs: Vec<(Category, bool)>,
    /// With the place in `tabs` of the tab it belongs to, from the upper tab to the lower.
    rules: Vec<(usize, TabRule)>,
}

impl Tabs {
    pub(crate) fn of(conn: &Connection) -> Result<Tabs> {
        Self::read(conn, |id| rules_of(conn, id))
    }

    /// The tabs as they would be if `tab` had `rules`, which are [`tidied`](TabRule::tidied).
    pub(crate) fn with_rules(conn: &Connection, tab: Category, rules: &[TabRule]) -> Result<Tabs> {
        Self::read(conn, |id| match Category::Own(id) == tab {
            true => Ok(rules.to_vec()),
            false => rules_of(conn, id),
        })
    }

    fn read(conn: &Connection, rules_of: impl Fn(u32) -> Result<Vec<TabRule>>) -> Result<Tabs> {
        let tabs: Vec<_> = kept(conn)?
            .into_iter()
            .map(|tab| (tab.category, tab.learn))
            .collect();
        let mut rules = Vec::new();
        for (place, &(category, _)) in tabs.iter().enumerate() {
            if let Category::Own(id) = category {
                rules.extend(rules_of(id)?.into_iter().map(|rule| (place, rule)));
            }
        }
        Ok(Tabs { tabs, rules })
    }

    /// The categories the model tells apart.
    pub(crate) fn learned(&self) -> Vec<Category> {
        let learned = self.tabs.iter().filter(|(_, learn)| *learn);
        learned.map(|&(category, _)| category).collect()
    }

    pub(crate) fn have_list_rules(&self) -> bool {
        self.rules
            .iter()
            .any(|(_, rule)| matches!(rule, TabRule::List(_)))
    }

    /// The uppermost tab of the user's own that takes a message: its place, and the rule.
    pub(crate) fn taking(&self, envelope: &Envelope) -> Option<&(usize, TabRule)> {
        self.rules.iter().find(|(_, rule)| rule.takes(envelope))
    }

    pub(crate) fn at(&self, place: usize) -> Category {
        self.tabs[place].0
    }

    /// Whether the tab at `place` comes before `ruled`, what the rules of the built-in tabs give a
    /// message. Primary takes only what no tab does, though it is the first.
    pub(crate) fn comes_before(&self, place: usize, ruled: Option<Category>) -> bool {
        let ruled = ruled.filter(|&category| category != Category::Primary);
        let below = ruled.and_then(|ruled| self.tabs.iter().position(|&(tab, _)| tab == ruled));
        below.is_none_or(|below| place < below)
    }
}

/// A tab [`Store::delete_tab`] deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletedTab {
    id: u32,
    place: u32,
    name: String,
    hidden: bool,
    learn: bool,
    rules: Vec<TabRule>,
    /// The messages filed there, each with its `category_due`.
    mail: Vec<(u64, Option<u8>)>,
    /// The messages the user moved there.
    moved: Vec<u64>,
    /// As `moved`, for those the store lost: the account and the Message-ID.
    lost: Vec<(u64, String)>,
    /// The addresses whose mail always goes there.
    senders: Vec<String>,
}

impl DeletedTab {
    fn read(tx: &Transaction, id: u32) -> Result<DeletedTab> {
        fn all<T>(
            tx: &Transaction,
            sql: &str,
            key: &str,
            read: impl FnMut(&Row) -> rusqlite::Result<T>,
        ) -> Result<Vec<T>> {
            let mut statement = tx.prepare(sql)?;
            let rows = statement.query_map([key], read)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }
        let key = Category::Own(id).key();
        let (place, name, hidden, learn): (_, Option<String>, _, _) = tx.query_row(
            "SELECT place, name, hidden, learn FROM category_tabs WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        Ok(DeletedTab {
            id,
            place,
            name: name.unwrap_or_else(|| Category::Own(id).label().to_owned()),
            hidden,
            learn,
            rules: rules_of(tx, id)?,
            mail: all(
                tx,
                "SELECT id, category_due FROM messages WHERE category GLOB 'own-*' AND category = ?1",
                &key,
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?,
            moved: all(
                tx,
                "SELECT message_id FROM category_marks WHERE marked = ?1",
                &key,
                |row| row.get(0),
            )?,
            lost: all(
                tx,
                "SELECT account_id, message_id FROM category_moves WHERE marked = ?1",
                &key,
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?,
            senders: all(
                tx,
                "SELECT address FROM category_senders WHERE category = ?1",
                &key,
                |row| row.get(0),
            )?,
        })
    }

    pub fn tab(&self) -> Category {
        Category::Own(self.id)
    }
}

/// Every tab, in order.
pub(crate) fn kept(conn: &Connection) -> Result<Vec<Tab>> {
    let mut tabs = conn.prepare_cached(&format!(
        "SELECT {KEY}, name, hidden, learn FROM category_tabs ORDER BY place"
    ))?;
    let rows = tabs.query_map([], |row| {
        let category = Category::from_key(&row.get::<_, String>(0)?);
        let (name, hidden, learn): (Option<String>, _, _) = (row.get(1)?, row.get(2)?, row.get(3)?);
        Ok(category.map(|category| Tab {
            category,
            name: name.unwrap_or_else(|| category.label().to_owned()),
            hidden,
            learn,
        }))
    })?;
    Ok(rows
        .filter_map(rusqlite::Result::transpose)
        .collect::<rusqlite::Result<_>>()?)
}

/// A built-in tab nobody renamed shows its name in the app's language, not the one kept here.
fn is_shown_translated(tab: &Tab) -> bool {
    !matches!(tab.category, Category::Own(_)) && tab.name == tab.category.label()
}

/// Keeps the name and the switches of each of `tabs` that is still there.
pub(crate) fn keep(conn: &Connection, tabs: &[Tab]) -> Result<()> {
    let mut update = conn.prepare_cached(&format!(
        "UPDATE category_tabs SET name = ?2, hidden = ?3, learn = ?4 WHERE {KEY} = ?1"
    ))?;
    for tab in tabs {
        let named = (tab.name != tab.category.label()).then_some(&tab.name);
        update.execute(params![tab.category.key(), named, tab.hidden, tab.learn])?;
    }
    Ok(())
}

/// Whether the model learns from what is moved to the tab `key`; `None` without such a tab.
pub(crate) fn learns(conn: &Connection, key: &str) -> Result<Option<bool>> {
    Ok(conn
        .prepare_cached(&format!("SELECT learn FROM category_tabs WHERE {KEY} = ?1"))?
        .query_row([key], |row| row.get(0))
        .optional()?)
}

/// The id of the row of `category` in `category_tabs`, whose first five are the built-in ones.
pub(crate) fn id(category: Category) -> u32 {
    match category {
        Category::Primary => 1,
        Category::Updates => 2,
        Category::Promotions => 3,
        Category::Social => 4,
        Category::Forums => 5,
        Category::Own(id) => id,
    }
}

pub(crate) fn exists(conn: &Connection, category: Category) -> Result<bool> {
    Ok(learns(conn, &category.key())?.is_some())
}

pub(crate) fn check_exists(conn: &Connection, category: Category) -> Result<()> {
    match exists(conn, category)? {
        true => Ok(()),
        false => Err(TabRefused::Deleted.into()),
    }
}

/// The id of a tab of the user's own that is still there.
fn own(conn: &Connection, tab: Category) -> Result<u32> {
    let Category::Own(id) = tab else {
        return Err(TabRefused::BuiltIn.into());
    };
    check_exists(conn, tab)?;
    Ok(id)
}

fn add_rules(tx: &Transaction, tab: u32, rules: &[TabRule]) -> Result<()> {
    for rule in rules {
        let (kind, value) = match rule {
            TabRule::From(value) => ("from", value),
            TabRule::Subject(value) => ("subject", value),
            TabRule::List(value) => ("list", value),
        };
        tx.execute(
            "INSERT INTO category_rules (tab, kind, value) VALUES (?1, ?2, ?3)",
            params![tab, kind, value],
        )?;
    }
    Ok(())
}

fn rules_of(conn: &Connection, tab: u32) -> Result<Vec<TabRule>> {
    let mut rules =
        conn.prepare_cached("SELECT kind, value FROM category_rules WHERE tab = ?1 ORDER BY id")?;
    let rows = rules.query_map([tab], |row| {
        let value = row.get(1)?;
        Ok(match row.get::<_, String>(0)?.as_str() {
            "from" => Some(TabRule::From(value)),
            "subject" => Some(TabRule::Subject(value)),
            "list" => Some(TabRule::List(value)),
            _ => None,
        })
    })?;
    Ok(rows
        .filter_map(rusqlite::Result::transpose)
        .collect::<rusqlite::Result<_>>()?)
}

/// Has [`file_due`](engine::CategoryStore::file_due) go through every Inbox again, from its newest
/// message.
fn file_again(tx: &Transaction) -> Result<()> {
    tx.execute(
        "INSERT INTO category_refiling (account_id, round, below) SELECT id, 1, ?1 FROM accounts WHERE true
         ON CONFLICT (account_id) DO UPDATE SET round = round + 1, below = ?1",
        [i64::MAX],
    )?;
    Ok(())
}

/// Makes a step of filing again that judged its messages before this change judge them once more.
fn redo_steps_under_way(tx: &Transaction) -> Result<()> {
    tx.execute("UPDATE category_refiling SET round = round + 1", [])?;
    Ok(())
}

impl Store {
    /// Makes a tab called `name`, right under Primary and without rules.
    pub fn add_tab(&mut self, name: &str) -> Result<Category> {
        let tx = self.write()?;
        let categories = Categories {
            tabs: kept(&tx)?,
            ..Categories::default()
        };
        let name = categories.free_name(None, name)?;
        tx.execute("UPDATE category_tabs SET place = place + 1 WHERE place > 0", [])?;
        let id = tx.query_row(
            "INSERT INTO category_tabs (place, name) VALUES (1, ?1) RETURNING id",
            [name],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(Category::Own(id))
    }

    /// Moves `tab` to `place` among all tabs, or to the end. This only notes that every Inbox is to be
    /// filed again by the new order: the accounts' workers do that in steps, once woken.
    pub fn move_tab(&mut self, tab: Category, place: usize) -> Result<()> {
        if tab == Category::Primary || place == 0 {
            return Err(TabRefused::PrimaryIsFirst.into());
        }
        let tx = self.write()?;
        let mut order: Vec<Category> = kept(&tx)?.into_iter().map(|tab| tab.category).collect();
        let from = order.iter().position(|&other| other == tab);
        let from = from.ok_or(TabRefused::Deleted)?;
        let place = place.min(order.len() - 1);
        if from == place {
            return Ok(());
        }
        order.remove(from);
        order.insert(place, tab);
        for (place, tab) in order.iter().enumerate() {
            tx.execute(
                &format!("UPDATE category_tabs SET place = ?2 WHERE {KEY} = ?1"),
                params![tab.key(), place],
            )?;
        }
        file_again(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// The rules of `tab`, in the order they were given; none for a built-in one.
    pub fn tab_rules(&self, tab: Category) -> Result<Vec<TabRule>> {
        match tab {
            Category::Own(id) => rules_of(&self.conn, id),
            _ => Ok(Vec::new()),
        }
    }

    /// Replaces the rules of `tab`, one of the user's own. Every Inbox is filed again as after
    /// [`Store::move_tab`].
    pub fn set_tab_rules(&mut self, tab: Category, rules: &[TabRule]) -> Result<()> {
        let mut seen = Vec::with_capacity(rules.len());
        for rule in rules {
            let rule = rule.clone().tidied()?;
            if !seen.contains(&rule) {
                seen.push(rule);
            }
        }
        let tx = self.write()?;
        let id = own(&tx, tab)?;
        if rules_of(&tx, id)? == seen {
            return Ok(());
        }
        let others: usize = tx.query_row(
            "SELECT count(*) FROM category_rules WHERE tab != ?1",
            [id],
            |row| row.get(0),
        )?;
        if others + seen.len() > MAX_TAB_RULES {
            return Err(TabRefused::TooManyRules.into());
        }
        tx.execute("DELETE FROM category_rules WHERE tab = ?1", [id])?;
        add_rules(&tx, id, &seen)?;
        file_again(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes `tab`, one of the user's own, with its rules, what it learned and what the user moved or
    /// always files there. Its mail goes to Primary until it is filed again. Writes to each of those
    /// messages, so call it off the UI thread. Returns what [`Store::restore_tab`] brings back.
    pub fn delete_tab(&mut self, tab: Category) -> Result<DeletedTab> {
        let tx = self.write()?;
        let id = own(&tx, tab)?;
        let key = tab.key();
        let deleted = DeletedTab::read(&tx, id)?;
        for sql in [
            "UPDATE category_marks SET learned = NULL, tokens = '' WHERE learned = ?1",
            "UPDATE category_marks SET marked = NULL WHERE marked = ?1",
            "UPDATE category_moves SET learned = NULL WHERE learned = ?1",
            "DELETE FROM category_moves WHERE marked = ?1",
            "DELETE FROM category_senders WHERE category = ?1",
            "UPDATE messages SET category = 'primary', category_due = 2
             WHERE category GLOB 'own-*' AND category = ?1",
        ] {
            tx.execute(sql, [&key])?;
        }
        tx.execute(
            "DELETE FROM category_marks WHERE marked IS NULL AND learned IS NULL",
            [],
        )?;
        tx.execute("DELETE FROM category_words WHERE tab = ?1", [id])?;
        tx.execute("DELETE FROM category_tabs WHERE id = ?1", [id])?;
        redo_steps_under_way(&tx)?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Brings back a tab with its rules, its place, its mail and what the user moved or always files
    /// there, but leaves mail the user moved since where it is. What the tab learned it learns again from
    /// the moved mail. Refused once another tab has its name. As [`Store::delete_tab`], call it off the UI
    /// thread.
    pub fn restore_tab(&mut self, deleted: &DeletedTab) -> Result<()> {
        let tx = self.write()?;
        let mut categories = Categories {
            tabs: kept(&tx)?,
            ..Categories::default()
        };
        categories.tabs.retain(|tab| !is_shown_translated(tab));
        let name = categories.free_name(None, &deleted.name)?;
        tx.execute(
            "UPDATE category_tabs SET place = place + 1 WHERE place >= ?1",
            [deleted.place],
        )?;
        tx.execute(
            "INSERT INTO category_tabs (id, place, name, hidden, learn) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![deleted.id, deleted.place, name, deleted.hidden, deleted.learn],
        )?;
        add_rules(&tx, deleted.id, &deleted.rules)?;
        let tab = Category::Own(deleted.id);
        let key = tab.key();
        let mut mail = tx.prepare_cached(
            "UPDATE messages SET category = ?2, category_due = ?3 WHERE id = ?1 AND NOT EXISTS
                 (SELECT 1 FROM category_marks WHERE message_id = ?1 AND marked IS NOT NULL)",
        )?;
        let mut filed = Vec::with_capacity(deleted.mail.len());
        for &(message, due) in &deleted.mail {
            if mail.execute(params![message, key, due])? > 0 {
                filed.push((MessageId(message), tab));
            }
        }
        let mut moved = tx.prepare_cached(
            "INSERT INTO category_marks (message_id, marked) SELECT id, ?2 FROM messages WHERE id = ?1
             ON CONFLICT (message_id) DO UPDATE SET marked = ?2 WHERE marked IS NULL",
        )?;
        for message in &deleted.moved {
            moved.execute(params![message, key])?;
        }
        let mut lost = tx.prepare_cached(
            "INSERT OR IGNORE INTO category_moves (account_id, message_id, marked)
             SELECT id, ?2, ?3 FROM accounts WHERE id = ?1",
        )?;
        for (account, message_id) in &deleted.lost {
            lost.execute(params![account, message_id, key])?;
        }
        let mut senders =
            tx.prepare_cached("INSERT OR IGNORE INTO category_senders (address, category) VALUES (?1, ?2)")?;
        for address in &deleted.senders {
            senders.execute(params![address, key])?;
        }
        drop((mail, moved, lost, senders));
        keep_on_server(&tx, &filed)?;
        file_again(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use engine::testing::FakeServer;
    use engine::{AccountId, CategoryStore as _, ImapSession as _, MailboxId, file_lacking};
    use tempfile::TempDir;

    use super::*;
    use crate::tests::{migrations_before, old_profile};
    use crate::{KeySource, TestKey};

    const ACCOUNT: AccountId = AccountId(1);

    /// A store from before own tabs with a filed Inbox: a list's message, a campaign, one the user
    /// moved to Social and one that has yet to be filed. `more` is what else was in it.
    fn upgraded(more: &str) -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("CREATE TABLE category_tabs"));
        conn.execute_batch(&format!(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u');
             INSERT INTO mailboxes (id, account_id, name, role, uid_validity, uid_next, message_count)
                 VALUES (1, 1, 'INBOX', 'inbox', 1, 5, 4);
             INSERT INTO messages (id, account_id, sender, recipients, cc, refs, thread_id, header_marks) VALUES
                 (1, 1, '\u{1f}ann@lists.example', '', '', '', 1, 1),
                 (2, 1, '\u{1f}news@shop.example', '', '', '', 2, 6),
                 (3, 1, '\u{1f}zoe@example.org', '', '', '', 3, 0),
                 (4, 1, '\u{1f}theo@example.org', '', '', '', 4, 0);
             INSERT INTO mailbox_messages (message_id, mailbox_id, uid, flags, keywords) VALUES
                 (1, 1, 1, 0, ''), (2, 1, 2, 0, ''), (3, 1, 3, 0, ''), (4, 1, 4, 0, '');
             UPDATE messages SET category_due = 0, category = CASE id WHEN 1 THEN 'forums'
                 WHEN 2 THEN 'promotions' ELSE 'social' END WHERE id < 4;
             INSERT INTO category_marks (message_id, marked) VALUES (3, 'social');
             {more}"
        ))
        .unwrap();
        drop(conn);
        let store = Store::open(&path, &TestKey.key().unwrap()).unwrap();
        (dir, store)
    }

    fn filed(store: &Store) -> Vec<Category> {
        (1..=4)
            .map(|id| store.category(MessageId(id)).unwrap().unwrap())
            .collect()
    }

    #[test]
    fn a_store_from_before_own_tabs_keeps_what_the_user_chose() {
        let (_dir, mut store) = upgraded(
            "INSERT INTO settings (name, value) VALUES
                 ('category_off_social', '1'), ('category_off_forums', '0'), ('category_name_social', ''),
                 ('category_name_forums', 'Lists'), ('categories_on_server', '1'), ('appearance', 'dark');
             INSERT INTO category_senders (address, category) VALUES ('theo@example.org', 'updates');",
        );
        let categories = store.settings().unwrap().categories;
        let tabs: Vec<_> = categories
            .tabs
            .iter()
            .map(|tab| (tab.category, tab.name.as_str(), tab.hidden, tab.learn))
            .collect();
        assert_eq!(
            tabs,
            [
                (Category::Primary, "Primary", false, true),
                (Category::Updates, "Updates", false, true),
                (Category::Promotions, "Promotions", false, true),
                (Category::Social, "Social", true, true),
                (Category::Forums, "Lists", false, true),
            ]
        );
        assert!(categories.on_server);

        let mut seen = vec![filed(&store)];
        while store.file_due(ACCOUNT, 1).unwrap().filed > 0 {
            seen.push(filed(&store));
        }
        let before = [Category::Forums, Category::Promotions, Category::Social];
        assert_eq!(
            seen,
            [
                [&before[..], &[Category::Primary]].concat(),
                [&before[..], &[Category::Updates]].concat()
            ]
        );
        assert_eq!(store.listed(Category::Social), 1);
    }

    impl Store {
        fn listed(&self, category: Category) -> usize {
            self.threads_filed(&[MailboxId(1)], &[category]).unwrap().len()
        }
    }

    /// Only mail that a list may have sent is asked for its header, and only once.
    #[tokio::test]
    async fn a_list_rule_finds_mail_from_before_the_list_was_kept() {
        let (_dir, mut store) = upgraded("");
        store.file(MessageId(4), None).unwrap();
        let server = FakeServer::new("ada", "secret");
        for from in ["ann@lists.example", "news@shop.example", "zoe@example.org"] {
            let raw = format!("List-Id: <users.lists.example>\r\nFrom: <{from}>\r\n\r\nHi");
            server.deliver("INBOX", raw.as_bytes()).unwrap();
        }
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        let validity = imap.select("INBOX").await.unwrap().uid_validity;
        store
            .conn
            .execute("UPDATE mailboxes SET uid_validity = ?1", [validity.get()])
            .unwrap();
        let users = store.add_tab("Users").unwrap();
        let rules = [TabRule::List("users.lists.example".into())];
        store.set_tab_rules(users, &rules).unwrap();
        let step = store.file_due(ACCOUNT, 10).unwrap();
        let waiting = filed(&store);
        file_lacking(&mut imap, &mut store, step.lacking.clone(), &mut 0)
            .await
            .unwrap();
        let fetched = filed(&store);
        store.set_tab_rules(users, &[]).unwrap();
        store.set_tab_rules(users, &rules).unwrap();
        let again = store.file_due(ACCOUNT, 10).unwrap();
        assert_eq!(step.lacking, [engine::Lacking::Header(MessageId(1))]);
        assert_eq!((waiting[0], fetched[0]), (Category::Forums, users));
        assert_eq!(again.lacking, []);
    }
}
