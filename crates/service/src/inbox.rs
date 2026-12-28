//! What happens to mail once sync has stored it in an Inbox: the junk filter and the categories.

use std::path::Path;
use std::time::Duration;

use engine::{
    AccountId, CategoryStore as _, Filed, ImapSession, InboxChange, JunkStore as _, file_lacking,
    filter_junk, filter_stored_junk,
};
use mail_store::{Key, Store};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::fetch::answer_within;
use crate::worker::{BATCH_PAUSE, IDLE_STORE, Login, Report, next_or_let_go, opened};

/// The longest new mail waits for the junk filter before it is announced unjudged.
const FILTER_TIMEOUT: Duration = Duration::from_secs(30);
/// How many messages [`file_inbox`] files between its writes to the store, [`BATCH_PAUSE`]
/// apart.
const FILED_PER_BATCH: usize = 50;

/// Passes on what sync changed in the Inbox, once the junk filter has judged the mail that
/// arrived and moved the junk among it, which is left out: junk raises no notification. Mail that
/// can't be judged now, as when offline, is passed on and judged when more arrives. What an
/// earlier run of the app left is judged before any change. `connect` is `None` for a POP3
/// account, whose mail is stored whole.
pub(crate) async fn filter_inbox<S: ImapSession, C: Future<Output = engine::Result<S>>>(
    account: AccountId,
    connect: Option<impl Fn() -> C>,
    (database, key): (&Path, &Key),
    mut changes: UnboundedReceiver<InboxChange>,
    wake: &Notify,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    let mut change = None;
    loop {
        let mut moved = Vec::new();
        if !matches!(change, Some(InboxChange::Gone(_))) {
            let judging = async {
                let store = opened(&mut store, database, key)?;
                if store.junk_wanted(account)?.is_empty() {
                    return Ok(());
                }
                match &connect {
                    Some(connect) => filter_junk(&mut connect().await?, store, account, &mut moved).await,
                    None => filter_stored_junk(store, account, &mut moved),
                }
            };
            if let Err(error) = answer_within(FILTER_TIMEOUT, judging).await {
                log::warn!("new mail wasn't checked for junk: {}", error.kind());
            }
        }
        if !moved.is_empty() {
            wake.notify_one();
            drop(reports.send(Report::Filtered));
        }
        if let Some(change) = change.and_then(|change| still_in_inbox(change, store.as_ref())) {
            drop(reports.send(Report::Inbox(change)));
        }
        change = next_or_let_go(&mut store, IDLE_STORE, changes.recv()).await;
        if change.is_none() {
            return;
        }
    }
}

/// `change` without the arrivals `store` no longer has where they arrived; `None` when nothing is
/// left of it. The filter may have moved one while an earlier change was judged.
fn still_in_inbox(change: InboxChange, store: Option<&Store>) -> Option<InboxChange> {
    match change {
        InboxChange::Arrived(mut mail) => {
            if let Some(store) = store {
                mail.retain(|mail| !matches!(store.message_at(mail.key.mailbox, mail.key.uid), Ok(None)));
            }
            (!mail.is_empty()).then_some(InboxChange::Arrived(mail))
        }
        gone @ InboxChange::Gone(_) => Some(gone),
    }
}

/// Files the mail in the Inbox under categories whenever sync says some may be `due`, the mail
/// stored before there were any too. Mail that can't be filed now, as when offline, stays due, and
/// what was filed before that is reported all the same. A round that files nothing wakes nobody:
/// a sync woken while offline fails, says mail may be due and would start the next round at once.
pub(crate) async fn file_inbox(
    account: AccountId,
    login: &Login,
    (database, key): (&Path, &Key),
    due: &Notify,
    wake: &Notify,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    loop {
        let filing = async {
            file_due(
                account,
                || login.connect(),
                opened(&mut store, database, key)?,
                wake,
                reports,
            )
            .await
        };
        if let Err(error) = filing.await {
            log::warn!("mail wasn't filed under a category yet: {}", error.kind());
        }
        next_or_let_go(&mut store, IDLE_STORE, due.notified()).await;
    }
}

pub(crate) async fn file_due<S: ImapSession, C: Future<Output = engine::Result<S>>>(
    account: AccountId,
    connect: impl Fn() -> C,
    store: &mut Store,
    wake: &Notify,
    reports: &UnboundedSender<Report>,
) -> engine::Result<()> {
    let mut session = None;
    loop {
        let batch = store.file_due(account, FILED_PER_BATCH)?;
        if batch == Filed::default() {
            return Ok(());
        }
        let mut filed = batch.filed;
        let mut fetched = Ok(());
        if !batch.lacking.is_empty() {
            let fetching = async {
                let imap = match &mut session {
                    Some(imap) => imap,
                    None => session.insert(connect().await?),
                };
                file_lacking(imap, store, batch.lacking, &mut filed).await
            };
            fetched = answer_within(FILTER_TIMEOUT, fetching).await;
        }
        if filed > 0 || fetched.is_ok() {
            if store.next_action(account)?.is_some() {
                wake.notify_one();
            }
            drop(reports.send(Report::Filtered));
        }
        fetched?;
        tokio::time::sleep(BATCH_PAUSE).await;
    }
}
