//! Mail that keeps coming while the app is open.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use engine::{Account, AccountId, Error, SyncEvent, Wake};
use mail_service::{Report, Sending, Status, Worker};
use mail_store::{Key, Store};
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

use crate::compose::save_to_server;
use crate::notices::{Heard, Herald};
use crate::shared::Shared;
use crate::sync::{Busy, explain};
use crate::{MailError, MailNotice, MailStore};

/// What a running sync has to say.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SyncNews {
    /// The Inbox holds `stored` of the `total` messages the server has there, newest first, and more are coming.
    Inbox { stored: u64, total: u64 },
    /// The mail on the phone changed: a list on screen reads it again.
    Changed,
    /// Notifications of new mail to show, and those whose mail was read or has gone, by their ids. None are
    /// shown while the app is in front ([`MailStore::set_in_front`]).
    Notices {
        raise: Vec<MailNotice>,
        withdraw: Vec<u64>,
    },
    /// The whole Inbox is here, and new mail comes as it arrives.
    InStep,
    /// Something to tell once: the server didn't take a change, or a mailbox couldn't be read.
    Problem { words: String },
    /// A message that was handed over is on its way to who it is for.
    Sent { draft: u64 },
    /// A message that is due waits for the server, and goes as soon as it can be reached.
    Queued { draft: u64 },
    /// A message wasn't sent, or may not have been. It is being written again, and `words` say why.
    NotSent { draft: u64, words: String },
    /// The server can't be reached or trusted. The sync tries again by itself.
    Waiting { reason: String },
    /// The server refused the password, which ended the sync.
    Refused { reason: String },
    /// The sync ended by itself, and stays so until it is started again.
    Ended { reason: String },
}

/// Hears a sync out, on a thread of the sync's own: it hands the news on and returns at once.
#[uniffi::export(with_foreign)]
pub trait SyncWatcher: Send + Sync {
    fn heard(&self, news: SyncNews);
}

/// A running sync. It ends when it is stopped or let go of; one started later goes on where it was.
#[derive(uniffi::Object)]
pub struct Syncing {
    running: Mutex<Option<Running>>,
}

struct Running {
    worker: Worker,
    runtime: Runtime,
    /// Tells the app what is heard of the sync.
    hearing: JoinHandle<()>,
    _busy: Busy,
}

#[uniffi::export]
impl MailStore {
    /// Keeps `account` in step with its server until the answer is stopped: what was done on the phone goes
    /// there, and mail comes here. Returns at once; `watcher` hears how it goes. `password`
    /// is what the app has kept, if it still does.
    pub fn start_sync(
        &self,
        account: u64,
        password: Option<String>,
        watcher: Arc<dyn SyncWatcher>,
    ) -> Result<Arc<Syncing>, MailError> {
        let busy = Busy::with(&self.shared.syncing, AccountId(account));
        let (account, login) = self.login(AccountId(account), password)?;
        self.wake_snoozed()?;
        {
            let mut store = self.lock();
            let owed = store.drafts_owed()?;
            save_owed(&mut store, &account, &owed);
        }
        let (runtime, worker, mut reports) = self.work(&account, login);
        let (wake, place, shared) = (worker.waker(), self.place.clone(), self.shared.clone());
        let mut herald = Herald::new(shared.clone(), account.id, self.place.clone());
        let mut telling = Some(Busy::with(&shared.telling, account.id));
        let hearing = runtime.spawn(async move {
            let mut failed = HashSet::new();
            let mut follow = |report| {
                if let Report::Sending(_, drafts) = report {
                    let news = after_sending(drafts, &account, &place, &shared);
                    wake();
                    return news;
                }
                // Every round tries it again, and fails the same way.
                if let Report::Sync(_, SyncEvent::Failed { mailbox, .. }) = &report
                    && !failed.insert(mailbox.clone())
                {
                    return Vec::new();
                }
                // An undo may have come after the server had moved the draft: it can be saved once its copy is back.
                if let Report::Sync(_, SyncEvent::Watching) = &report
                    && let Ok(mut store) = Store::open(&place.0, &place.1)
                    && let Ok(true) = save_back_from_trash(&mut store)
                {
                    wake();
                }
                news(report, &account.host, account.port).into_iter().collect()
            };
            while let Some(heard) = herald.next(&mut reports).await {
                // Those that couldn't be written down aren't told, as they could be told again.
                let told = herald.tell(&heard).unwrap_or_default();
                // What comes from now on is for a check to tell of.
                if let Heard::Report(Report::Stopped(..)) = heard {
                    telling.take();
                }
                if let Heard::Report(report) = heard {
                    let news = follow(report);
                    news.into_iter().for_each(|news| watcher.heard(news));
                }
                if !told.raise.is_empty() || !told.withdraw.is_empty() {
                    watcher.heard(SyncNews::Notices {
                        raise: told.raise,
                        withdraw: told.withdraw,
                    });
                }
            }
        });
        Ok(Arc::new(Syncing {
            running: Mutex::new(Some(Running {
                worker,
                runtime,
                hearing,
                _busy: busy,
            })),
        }))
    }

    /// Takes the account and its mail off this phone; the server keeps its own. Its sync is stopped first.
    /// With the last account, the recent searches go too. Gives the ids of the notices of its mail, for the app to
    /// take away.
    pub fn remove_account(&self, account: u64) -> Result<Vec<u64>, MailError> {
        let mut store = self.lock();
        store.remove_account(AccountId(account))?;
        if store.accounts()?.is_empty() {
            store.forget_searches()?;
        }
        // The account is gone whatever becomes of its notices, whose mail nothing finds any more.
        Ok(self.shared.notices.forget(AccountId(account)).unwrap_or_default())
    }
}

#[uniffi::export]
impl Syncing {
    /// Sends what was done and written on the phone now, or connects again now rather than after a pause.
    pub fn wake(&self) {
        self.ask(Wake::Replay);
        if let Some(Running { worker, .. }) = &*self.running.lock().unwrap_or_else(PoisonError::into_inner) {
            worker.send_due();
        }
    }

    /// Checks every folder for new mail now.
    pub fn refresh(&self) {
        self.ask(Wake::Everything);
    }

    /// Ends the sync, and returns once it writes nothing to the store any more.
    pub fn stop(&self) {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(Running {
            worker,
            runtime,
            hearing,
            _busy,
        }) = running
        {
            runtime.block_on(async {
                worker.stop().await;
                // What was heard until then is still told, and written down as told.
                hearing.await.ok();
            });
            // Its threads end now, not when the app lets go of this. A name being looked up isn't waited for.
            runtime.shutdown_background();
        }
    }
}

impl Syncing {
    fn ask(&self, wake: Wake) {
        if let Some(Running { worker, .. }) = &*self.running.lock().unwrap_or_else(PoisonError::into_inner) {
            worker.ask(wake);
        }
    }
}

/// Queues saving to the server those of the drafts `owed`, written since they were last saved there, that are
/// `account`'s. Whether any was.
pub(crate) fn save_owed(store: &mut Store, account: &Account, owed: &[u64]) -> bool {
    let mut saved = false;
    for draft in owed {
        // One that can't be read, or whose file can't be, stays owed, and doesn't keep the others or the sync.
        if let Ok(Some(draft)) = store.draft(*draft)
            && draft.account == account.id
        {
            saved |= save_to_server(store, &account.identities, &draft).is_ok();
        }
    }
    saved
}

/// Queues saving to the server the drafts back from Trash, as going there dropped what was queued. Whether any was.
pub(crate) fn save_back_from_trash(store: &mut Store) -> Result<bool, MailError> {
    let owed = store.drafts_owed_since_trash()?;
    let mut saved = false;
    for account in store.accounts()? {
        saved |= save_owed(store, &account, &owed);
    }
    Ok(saved)
}

/// What to say of `drafts` that were tried, with their copies on the server put in order.
pub(crate) fn after_sending(
    drafts: Vec<(u64, Sending)>,
    account: &Account,
    place: &(PathBuf, Key),
    shared: &Shared,
) -> Vec<SyncNews> {
    let news = of_sending(drafts, &mut shared.queued());
    // What can't be tidied now is by the next sync.
    if let Ok(mut store) = Store::open(&place.0, &place.1) {
        tidy(&mut store, account, &news).ok();
    }
    news
}

/// Deletes the server's copy of what was sent, and saves there what wasn't.
fn tidy(store: &mut Store, account: &Account, news: &[SyncNews]) -> Result<(), MailError> {
    for news in news {
        if let SyncNews::Sent { draft } = news {
            store.delete_draft_saves(account.id, *draft)?;
        }
    }
    let owed = store.drafts_owed()?;
    save_owed(store, account, &owed);
    Ok(())
}

/// Those in `queued` were said to wait already: every try reports them again.
fn of_sending(drafts: Vec<(u64, Sending)>, queued: &mut HashSet<u64>) -> Vec<SyncNews> {
    let news = drafts.into_iter().map(of_draft);
    news.filter(|news| !matches!(news, SyncNews::Queued { draft } if !queued.insert(*draft)))
        .collect()
}

fn of_draft((draft, sending): (u64, Sending)) -> SyncNews {
    let words = match sending {
        Sending::Sent => return SyncNews::Sent { draft },
        Sending::Waiting => return SyncNews::Queued { draft },
        Sending::Failed { subject, why } => {
            let message = match subject.as_str() {
                "" => "the message".to_owned(),
                subject => format!("\u{201c}{subject}\u{201d}"),
            };
            format!("Couldn't send {message}: {why}. It's in your drafts.")
        }
        Sending::Unconfirmed { subject } => {
            let message = match subject.as_str() {
                "" => "The message".to_owned(),
                subject => format!("\u{201c}{subject}\u{201d}"),
            };
            format!(
                "{message} may have gone out: the server didn't confirm it. Check Sent before sending it \
                 again; it's in your drafts."
            )
        }
    };
    SyncNews::NotSent { draft, words }
}

fn news(report: Report, host: &str, port: u16) -> Option<SyncNews> {
    let count = |messages| u64::try_from(messages).unwrap_or(u64::MAX);
    Some(match report {
        Report::Sync(
            _,
            SyncEvent::HistoryProgress {
                mailbox,
                stored,
                total,
            },
        ) if mailbox.eq_ignore_ascii_case("INBOX") => match stored < total {
            true => SyncNews::Inbox {
                stored: count(stored),
                total: count(total),
            },
            false => SyncNews::InStep,
        },
        Report::Sync(_, SyncEvent::Progress { .. } | SyncEvent::HistoryProgress { .. })
        | Report::Inbox(_)
        | Report::Filtered => SyncNews::Changed,
        Report::Sync(_, SyncEvent::Watching) => SyncNews::InStep,
        Report::Sync(_, SyncEvent::Refused { .. }) => SyncNews::Problem {
            words: format!("{host} didn't take a change you made, so Merle put it back."),
        },
        Report::Sync(_, SyncEvent::Failed { mailbox, .. }) => SyncNews::Problem {
            words: format!("Merle couldn't get the mail in {mailbox}."),
        },
        Report::Sync(
            _,
            SyncEvent::Retrying {
                error: Error::Network(_),
                ..
            },
        ) => SyncNews::Waiting {
            reason: format!("Can't reach {host}. Merle keeps trying, and your changes are kept."),
        },
        Report::Sync(_, SyncEvent::Retrying { error, .. }) => SyncNews::Waiting {
            reason: explain(&error, host, port).to_string(),
        },
        Report::Stopped(_, Status::LoginRefused) => SyncNews::Refused {
            reason: MailError::SignInRefused {
                host: host.to_owned(),
            }
            .to_string(),
        },
        Report::Stopped(_, Status::Stopped(why)) => SyncNews::Ended {
            reason: why.to_string(),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use engine::Action;

    use super::*;

    const ACCOUNT: AccountId = AccountId(1);

    fn heard(event: SyncEvent) -> Option<SyncNews> {
        news(Report::Sync(ACCOUNT, event), "imap.example.org", 993)
    }

    #[test]
    fn only_the_inbox_counts_towards_the_first_sync() {
        let history = |mailbox: &str, stored| {
            let mailbox = mailbox.to_owned();
            heard(SyncEvent::HistoryProgress {
                mailbox,
                stored,
                total: 5040,
            })
        };
        assert_eq!(
            history("Inbox", 200),
            Some(SyncNews::Inbox {
                stored: 200,
                total: 5040
            })
        );
        assert_eq!(history("INBOX", 5040), Some(SyncNews::InStep));
        assert_eq!(history("Archive", 5040), Some(SyncNews::Changed));
        // One new email while older ones still come doesn't make the Inbox complete.
        let arrived = SyncEvent::Progress {
            mailbox: "INBOX".to_owned(),
            done: 1,
            total: 1,
        };
        assert_eq!(heard(arrived), Some(SyncNews::Changed));
    }

    #[test]
    fn a_message_waiting_for_the_server_is_told_once() {
        let mut queued = HashSet::from([7]);
        let mut tell = |drafts: Vec<(u64, Sending)>| of_sending(drafts, &mut queued);
        let both = vec![(7, Sending::Waiting), (8, Sending::Waiting)];
        assert_eq!(tell(both.clone()), [SyncNews::Queued { draft: 8 }]);
        assert_eq!(tell(both), []);
        assert_eq!(tell(vec![(8, Sending::Sent)]), [SyncNews::Sent { draft: 8 }]);
    }

    #[test]
    fn a_change_the_server_refuses_and_a_mailbox_it_cannot_read_are_told() {
        let refused = SyncEvent::Refused {
            action: Action::DeleteMailbox {
                name: "Lists".to_owned(),
            },
            error: Error::Rejected("no".into()),
        };
        assert!(matches!(heard(refused), Some(SyncNews::Problem { words }) if words.contains("put it back")));
        let failed = SyncEvent::Failed {
            mailbox: "Lists".to_owned(),
            error: Error::Protocol("no".into()),
        };
        assert!(matches!(heard(failed), Some(SyncNews::Problem { words }) if words.contains("Lists")));
    }

    #[test]
    fn a_lost_connection_names_the_server_and_a_refused_password_ends_it() {
        let error = Error::Network("gone".into());
        let lost = heard(SyncEvent::Retrying {
            after: Duration::from_secs(5),
            error,
        });
        assert!(
            matches!(lost, Some(SyncNews::Waiting { reason }) if reason.starts_with("Can't reach imap.example.org. "))
        );
        let refused = news(
            Report::Stopped(ACCOUNT, Status::LoginRefused),
            "imap.example.org",
            993,
        );
        assert!(matches!(refused, Some(SyncNews::Refused { .. })), "{refused:?}");
    }
}
