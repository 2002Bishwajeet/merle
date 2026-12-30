//! Mail that keeps coming while the app is open.

use std::sync::{Arc, Mutex, PoisonError};

use engine::{AccountId, SyncEvent, Wake};
use mail_service::{Report, Status, Worker, runtime};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::unbounded_channel;

use crate::sync::{explain, login, trusted};
use crate::{MailError, MailStore};

/// What a running sync has to say.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SyncNews {
    /// The Inbox now holds `stored` of the `total` messages the server has there, newest first.
    Inbox { stored: u64, total: u64 },
    /// The mail on the phone changed: a list on screen reads it again.
    Changed,
    /// Everything the server has is here, and new mail comes as it arrives.
    InStep,
    /// The server can't be reached or trusted. The sync tries again by itself.
    Waiting { reason: String },
    /// The sync ended by itself, and stays so until it is started again; `sign_in` when the server refused the
    /// password.
    Ended { reason: String, sign_in: bool },
}

/// Hears a sync out, on a thread of the sync's own: it hands the news on and returns at once.
#[uniffi::export(with_foreign)]
pub trait SyncWatcher: Send + Sync {
    fn heard(&self, news: SyncNews);
}

/// A running sync. It ends when it is stopped or let go of; one started later goes on where it was.
#[derive(uniffi::Object)]
pub struct Syncing {
    worker: Mutex<Option<Worker>>,
    runtime: Runtime,
}

#[uniffi::export]
impl MailStore {
    /// Keeps `account` in step with its server until the answer is stopped: what was done on the phone goes
    /// there, and mail comes here. Returns at once; `watcher` hears how it goes.
    pub fn start_sync(
        &self,
        account: u64,
        password: &str,
        watcher: Arc<dyn SyncWatcher>,
    ) -> Result<Arc<Syncing>, MailError> {
        let account = self.account(AccountId(account))?;
        let runtime = runtime();
        let (sender, mut reports) = unbounded_channel();
        let worker = Worker::start(
            &runtime,
            login(&account, password),
            trusted(&account.smtp.host).1,
            self.place.clone(),
            sender,
        );
        runtime.spawn(async move {
            while let Some(report) = reports.recv().await {
                if let Some(news) = news(report, &account.host, account.port) {
                    watcher.heard(news);
                }
            }
        });
        Ok(Arc::new(Syncing {
            worker: Mutex::new(Some(worker)),
            runtime,
        }))
    }

    /// Takes the account and its mail off this phone; the server keeps its own. Its sync is stopped first.
    pub fn remove_account(&self, account: u64) -> Result<(), MailError> {
        Ok(self.lock().remove_account(AccountId(account))?)
    }
}

#[uniffi::export]
impl Syncing {
    /// Sends what was done on the phone now, or connects again now rather than after a pause.
    pub fn wake(&self) {
        self.ask(Wake::Replay);
    }

    /// Checks every folder for new mail now.
    pub fn refresh(&self) {
        self.ask(Wake::Everything);
    }

    /// Ends the sync, and returns once it writes nothing to the store any more.
    pub fn stop(&self) {
        let worker = self.worker.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(worker) = worker {
            self.runtime.block_on(worker.stop());
        }
    }
}

impl Syncing {
    fn ask(&self, wake: Wake) {
        if let Some(worker) = &*self.worker.lock().unwrap_or_else(PoisonError::into_inner) {
            worker.ask(wake);
        }
    }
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
            }
            | SyncEvent::Progress {
                mailbox,
                done: stored,
                total,
            },
        ) if mailbox.eq_ignore_ascii_case("INBOX") => SyncNews::Inbox {
            stored: count(stored),
            total: count(total),
        },
        Report::Sync(_, SyncEvent::Progress { .. } | SyncEvent::HistoryProgress { .. })
        | Report::Inbox(_)
        | Report::Filtered => SyncNews::Changed,
        Report::Sync(_, SyncEvent::Watching) => SyncNews::InStep,
        Report::Sync(_, SyncEvent::Retrying { error, .. }) => SyncNews::Waiting {
            reason: explain(&error, host, port).to_string(),
        },
        Report::Stopped(_, Status::LoginRefused) => SyncNews::Ended {
            reason: MailError::SignInRefused {
                host: host.to_owned(),
            }
            .to_string(),
            sign_in: true,
        },
        Report::Stopped(_, Status::Stopped(why)) => SyncNews::Ended {
            reason: why.to_string(),
            sign_in: false,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use engine::Error;

    use super::*;

    const ACCOUNT: AccountId = AccountId(1);

    fn heard(event: SyncEvent) -> Option<SyncNews> {
        news(Report::Sync(ACCOUNT, event), "imap.example.org", 993)
    }

    #[test]
    fn only_the_inbox_counts_towards_the_first_sync() {
        let history = |mailbox: &str| {
            let mailbox = mailbox.to_owned();
            heard(SyncEvent::HistoryProgress {
                mailbox,
                stored: 200,
                total: 5040,
            })
        };
        assert_eq!(
            history("Inbox"),
            Some(SyncNews::Inbox {
                stored: 200,
                total: 5040
            })
        );
        assert_eq!(history("Archive"), Some(SyncNews::Changed));
    }

    #[test]
    fn a_lost_connection_names_the_server_and_a_refused_password_ends_it() {
        let error = Error::Network("gone".into());
        let lost = heard(SyncEvent::Retrying {
            after: Duration::from_secs(5),
            error,
        });
        assert!(
            matches!(lost, Some(SyncNews::Waiting { reason }) if reason.contains("imap.example.org:993"))
        );
        let refused = news(
            Report::Stopped(ACCOUNT, Status::LoginRefused),
            "imap.example.org",
            993,
        );
        assert!(
            matches!(refused, Some(SyncNews::Ended { sign_in: true, .. })),
            "{refused:?}"
        );
    }
}
