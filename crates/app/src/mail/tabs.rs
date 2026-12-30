//! What the tab editor asks of the store (docs/DESIGN.md, "Inbox tabs").

use std::collections::HashMap;

use engine::{AccountId, Categories, Category, MailboxId, MailboxRole, TabRefused, TabRule};
use gpui_kit::{App, AppContext as _, Context, Task};
use mail_store::{DeletedTab, Error, TabPreview};

use super::{Mail, MailEvent};
use crate::reasons::said;

/// How many threads of the Inbox each tab holds, and what one of them would hold.
#[derive(Default)]
pub(crate) struct TabsHold {
    counts: HashMap<Category, usize>,
    pub(crate) preview: Option<TabPreview>,
}

impl TabsHold {
    /// How many threads the tab `category` lists: Primary has those of the hidden tabs too.
    pub(crate) fn count(&self, categories: &Categories, category: Category) -> usize {
        let listed = categories.listed_in(category).into_iter();
        listed.filter_map(|category| self.counts.get(&category)).sum()
    }
}

impl Mail {
    /// The Inbox of every account, whose mail the tabs sort.
    fn inboxes(&self) -> Vec<MailboxId> {
        let accounts = self.accounts.iter().map(|state| state.account.id);
        accounts
            .flat_map(|account| self.store.mailboxes(account).unwrap_or_default())
            .filter(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .map(|(id, _)| id)
            .collect()
    }

    /// Makes a tab called `name`, right under Primary.
    pub(crate) fn add_tab(&mut self, name: &str, cx: &mut Context<Self>) -> Result<Category, String> {
        let tab = self.store.add_tab(name).map_err(said)?;
        self.tabs_changed(cx)?;
        Ok(tab)
    }

    pub(crate) fn move_tab(
        &mut self,
        tab: Category,
        place: usize,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.store.move_tab(tab, place).map_err(said)?;
        self.tabs_changed(cx)
    }

    pub(crate) fn set_tab_rules(
        &mut self,
        tab: Category,
        rules: &[TabRule],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.store.set_tab_rules(tab, rules).map_err(said)?;
        self.tabs_changed(cx)
    }

    /// Deletes `tab`, off the UI thread as it writes to each of its messages, and returns what
    /// [`Mail::restore_tab`] brings back.
    pub(crate) fn delete_tab(
        &self,
        tab: Category,
        cx: &mut Context<Self>,
    ) -> Task<Result<DeletedTab, String>> {
        let bodies = self.bodies();
        let deleting = cx.background_spawn(async move {
            let deleted = bodies.with_store(|store| store.delete_tab(tab));
            deleted.map_err(said)
        });
        cx.spawn(async move |this, cx| {
            let deleted = deleting.await?;
            this.update(cx, Self::tabs_changed).ok();
            Ok(deleted)
        })
    }

    /// Deletes a new tab that was left without a name and rules.
    pub(crate) fn discard_tab(&mut self, tab: Category, cx: &mut Context<Self>) {
        self.discarding.push(tab);
        let deleting = self.delete_tab(tab, cx);
        cx.spawn(async move |this, cx| {
            let deleted = deleting.await;
            this.update(cx, |mail, _| mail.discarding.retain(|&other| other != tab))
                .ok();
            if let Err(error) = deleted {
                log::warn!("a tab without a name wasn't deleted: {error}");
            }
        })
        .detach();
    }

    /// Deletes the tabs of [`Mail::discard_tab`] the background hasn't got to yet, as nothing waits for
    /// it on quitting. Blocks, as [`Mail::send_held_now`] does.
    pub(crate) fn finish_discarding(&mut self) -> impl Future<Output = ()> + use<> {
        let (bodies, discarding) = (self.bodies(), std::mem::take(&mut self.discarding));
        async move {
            for tab in discarding {
                match bodies.with_store(|store| store.delete_tab(tab)) {
                    Ok(_) | Err(Error::Tab(TabRefused::Deleted)) => {}
                    Err(error) => log::warn!("quit with a tab without a name left: {error}"),
                }
            }
        }
    }

    /// Brings back a tab with its rules and its mail.
    pub(crate) fn restore_tab(
        &self,
        deleted: DeletedTab,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let bodies = self.bodies();
        let restoring = cx.background_spawn(async move {
            let restored = bodies.with_store(|store| store.restore_tab(&deleted));
            restored.map_err(said)
        });
        cx.spawn(async move |this, cx| {
            restoring.await?;
            this.update(cx, Self::tabs_changed).unwrap_or(Ok(()))
        })
    }

    /// Reads the tabs again and has every account's worker file its Inbox by them.
    fn tabs_changed(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.change_settings(|_| {}, cx).map_err(said)?;
        let accounts: Vec<AccountId> = self.accounts.iter().map(|state| state.account.id).collect();
        for worker in accounts.into_iter().filter_map(|account| self.worker(account)) {
            worker.wake();
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
        Ok(())
    }

    /// Counts the mail of every tab, and with `open` finds what that tab would hold with those rules,
    /// off the UI thread. `None` once `wanted` says no.
    pub(crate) fn tabs_hold(
        &self,
        open: Option<(Category, Vec<TabRule>)>,
        wanted: impl Fn() -> bool + Send + 'static,
        cx: &App,
    ) -> Task<Result<Option<TabsHold>, String>> {
        let (bodies, inboxes) = (self.bodies(), self.inboxes());
        let categories = self.settings.categories.clone();
        cx.background_spawn(async move {
            let held = bodies.with_store(|store| {
                let preview = match open {
                    Some((tab @ Category::Own(_), rules)) => {
                        match store.preview_tab(tab, &rules, &inboxes, wanted)? {
                            Some(preview) => Some(preview),
                            None => return Ok(None),
                        }
                    }
                    Some((tab, _)) => Some(TabPreview {
                        threads: store.threads_filed(&inboxes, &categories.listed_in(tab))?,
                        ..TabPreview::default()
                    }),
                    None => None,
                };
                let counts = store.filed_counts(&inboxes)?;
                Ok(Some(TabsHold { counts, preview }))
            });
            held.map_err(said)
        })
    }
}
