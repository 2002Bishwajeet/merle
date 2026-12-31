//! The tabs over the Inbox: which there are, and what each takes. After a change here the app wakes the
//! syncs, which file the Inboxes again.

use std::sync::Arc;

use engine::{Categories, Category, MailboxId, MailboxRole, TabRefused, TabRule};
use mail_store::Store;

use crate::actions::Change;
use crate::{MailError, MailStore, Undoable, count};

/// What sends an email to a tab. Any one of a tab's rules is enough.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MailRule {
    /// Its sender's address, or the domain of it. `name` is who that is, for the app to show.
    From { address: String, name: Option<String> },
    /// These words in a row in its subject.
    Subject { words: String },
    /// The mailing list it was posted to.
    List { list: String },
}

/// A tab as the user can change it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TabSettings {
    pub id: String,
    pub name: String,
    /// Its mail is listed in Primary.
    pub hidden: bool,
    /// Whether mail like what the user moves there follows.
    pub learns: bool,
    /// One the user made, which has rules and can be deleted.
    pub own: bool,
    pub rules: Vec<MailRule>,
    /// How many conversations it lists.
    pub conversations: u64,
}

#[uniffi::export]
impl MailStore {
    /// Every tab from top to bottom, also those hidden. Primary is always the first.
    pub fn tab_settings(&self) -> Result<Vec<TabSettings>, MailError> {
        let store = self.lock();
        let counts = store.filed_counts(&inboxes(&store)?)?;
        let categories = store.settings()?.categories;
        let mut settings = Vec::with_capacity(categories.tabs.len());
        for tab in &categories.tabs {
            let listed = categories.listed_in(tab.category).into_iter();
            let conversations = listed.filter_map(|category| counts.get(&category)).sum();
            let rules = store.tab_rules(tab.category)?.into_iter();
            settings.push(TabSettings {
                id: tab.category.key().into_owned(),
                name: tab.name.clone(),
                hidden: tab.hidden,
                learns: tab.learn,
                own: matches!(tab.category, Category::Own(_)),
                rules: rules.map(|rule| shown(&store, rule)).collect::<Result<_, _>>()?,
                conversations: count(conversations),
            });
        }
        Ok(settings)
    }

    /// Makes a tab called `name`, right under Primary, and returns its id.
    pub fn add_tab(&self, name: &str) -> Result<String, MailError> {
        Ok(self.lock().add_tab(name)?.key().into_owned())
    }

    pub fn rename_tab(&self, tab: &str, name: &str) -> Result<(), MailError> {
        self.change_tab(tab, |categories, tab| categories.rename(tab, name))
    }

    /// Takes `tab` off the row of tabs and lists its mail in Primary, or shows it again.
    pub fn hide_tab(&self, tab: &str, hidden: bool) -> Result<(), MailError> {
        self.change_tab(tab, |categories, tab| {
            categories.turn_on(tab, !hidden);
            Ok(())
        })
    }

    pub fn set_tab_learns(&self, tab: &str, learns: bool) -> Result<(), MailError> {
        self.change_tab(tab, |categories, tab| {
            categories.learn(tab, learns);
            Ok(())
        })
    }

    /// Moves `tab` to `place` among all tabs, counted from Primary's 0.
    pub fn move_tab(&self, tab: &str, place: u32) -> Result<(), MailError> {
        let place = usize::try_from(place).unwrap_or(usize::MAX);
        Ok(self.lock().move_tab(category(tab)?, place)?)
    }

    /// Replaces the rules of `tab`, one of the user's own.
    pub fn set_tab_rules(&self, tab: &str, rules: Vec<MailRule>) -> Result<(), MailError> {
        Ok(self.lock().set_tab_rules(category(tab)?, &kept(rules))?)
    }

    /// How many conversations of the Inboxes `tab` would list with `rules`.
    pub fn tab_would_hold(&self, tab: &str, rules: Vec<MailRule>) -> Result<u64, MailError> {
        let store = self.lock();
        let tab = category(tab)?;
        let preview = store.preview_tab(tab, &kept(rules), &inboxes(&store)?, || true)?;
        // A tab above takes some of the mail the rules are for.
        Ok(preview.map_or(0, |preview| count(preview.threads.len() - preview.above(tab))))
    }

    /// Deletes `tab`, one of the user's own. Its mail goes to the tabs that take it now.
    pub fn delete_tab(&self, tab: &str) -> Result<Arc<Undoable>, MailError> {
        let deleted = self.lock().delete_tab(category(tab)?)?;
        Ok(Arc::new(Undoable(vec![Change::TabDeleted(deleted)])))
    }

    /// The tab that lists the conversation `thread` of the Inbox `folder`.
    pub fn tab_of(&self, folder: u64, thread: u64) -> Result<String, MailError> {
        let store = self.lock();
        let filed = store.thread_category(MailboxId(folder), engine::ThreadId(thread))?;
        let shown = store.settings()?.categories.is_on(filed);
        let tab = if shown { filed } else { Category::Primary };
        Ok(tab.key().into_owned())
    }
}

impl MailStore {
    fn change_tab(
        &self,
        tab: &str,
        change: impl FnOnce(&mut Categories, Category) -> Result<(), TabRefused>,
    ) -> Result<(), MailError> {
        let tab = category(tab)?;
        let mut changed = Ok(());
        self.lock().change_settings(|settings| {
            let there = settings.categories.tabs.iter().any(|other| other.category == tab);
            changed = match there {
                true => change(&mut settings.categories, tab),
                false => Err(TabRefused::Deleted),
            };
        })?;
        Ok(changed.map_err(mail_store::Error::from)?)
    }
}

/// The tab the app knows as `id`.
pub(crate) fn category(id: &str) -> Result<Category, MailError> {
    let deleted = || mail_store::Error::from(TabRefused::Deleted);
    Ok(Category::from_key(id).ok_or_else(deleted)?)
}

/// The Inbox of every account.
pub(crate) fn inboxes(store: &Store) -> Result<Vec<MailboxId>, MailError> {
    let mut inboxes = Vec::new();
    for account in store.accounts()? {
        let mailboxes = store.mailboxes(account.id)?.into_iter();
        let inbox = mailboxes.filter(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox));
        inboxes.extend(inbox.map(|(id, _)| id));
    }
    Ok(inboxes)
}

fn shown(store: &Store, rule: TabRule) -> Result<MailRule, MailError> {
    Ok(match rule {
        TabRule::From(address) => MailRule::From {
            name: store.contact(&address)?.and_then(|contact| contact.name),
            address,
        },
        TabRule::Subject(words) => MailRule::Subject { words },
        TabRule::List(list) => MailRule::List { list },
    })
}

fn kept(rules: Vec<MailRule>) -> Vec<TabRule> {
    let kept = |rule| match rule {
        MailRule::From { address, .. } => TabRule::From(address),
        MailRule::Subject { words } => TabRule::Subject(words),
        MailRule::List { list } => TabRule::List(list),
    };
    rules.into_iter().map(kept).collect()
}
