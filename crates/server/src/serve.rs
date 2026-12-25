use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use engine::{Account, AccountId, Error, LocalDraft, Protocol, SyncEvent};
use mail_service::{
    Login, Report, Sending, SmtpLogin, Status, Worker, draft_save, runtime, wait_for, wait_for_rounds,
};
use mail_smtp::Smtp;
use mail_store::{
    Backend, Holder, Key, OpenedProfile, PasswordError, Passwords, Store, SyncLock, account_credential,
    open_profile, profile_directory,
};
use rustls::ClientConfig;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep_until, timeout};

/// How long mail that is on its way when the server is told to stop has to get out. What doesn't stays
/// queued for the next start.
const FINISH: Duration = Duration::from_secs(5);
/// How long the accounts then have to stop, and after them what else still runs.
const STOP: Duration = Duration::from_secs(2);
/// How long between two looks for snoozed mail that is due, when none is known to be.
const LOOK: Duration = Duration::from_secs(60);
const SHORTEST_LOOK: Duration = Duration::from_secs(1);
/// How often the agents' log lets go of what it need not keep.
const CLEAN_UP: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, thiserror::Error)]
pub(crate) enum Failed {
    #[error(transparent)]
    Store(#[from] mail_store::Error),
    #[error(transparent)]
    Passwords(#[from] PasswordError),
    #[error("the signals that stop the server can't be heard: {0}")]
    Signals(#[from] std::io::Error),
}

/// Syncs every account of the profile in `directory`, by default the user's, and sends its mail, until
/// SIGTERM or SIGINT.
pub(crate) fn serve(directory: Option<PathBuf>) -> Result<(), Failed> {
    let directory = directory.or_else(profile_directory);
    let (OpenedProfile { database, key, store }, passwords) = open_profile(directory, Backend::Tpm2, true)?;
    let _syncing = SyncLock::take(&database, Holder::Server)?;
    let runtime = runtime();
    let stop = {
        let _entered = runtime.enter();
        stop_signal()?
    };
    let (reporter, reports) = unbounded_channel();
    let mut server = Server {
        store,
        accounts: HashMap::new(),
    };
    server.start_accounts(&runtime, &passwords?, &(database, key), &reporter)?;
    runtime.block_on(server.run(reports, stop));
    runtime.shutdown_timeout(STOP);
    log::info!("stopped");
    Ok(())
}

/// Ends at the first SIGTERM or SIGINT from now on.
#[cfg(unix)]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};

    let (mut terminate, mut interrupt) = (signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?);
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// Ends at Ctrl-C.
#[cfg(not(unix))]
fn stop_signal() -> std::io::Result<impl Future<Output = ()>> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        interrupt.recv().await;
    })
}

/// The certificates the mail servers are checked against, and how their mail is submitted.
#[cfg(not(feature = "testing"))]
fn trusted() -> (Arc<ClientConfig>, SmtpLogin) {
    (imap::web_tls(), Smtp::new)
}

/// As without the feature, or any certificate when `MERLE_TEST_ANY_CERTIFICATE` is set.
#[cfg(feature = "testing")]
fn trusted() -> (Arc<ClientConfig>, SmtpLogin) {
    match std::env::var_os("MERLE_TEST_ANY_CERTIFICATE") {
        Some(_) => (fixture::tls_config(), Smtp::accepting_any_certificate),
        None => (imap::web_tls(), Smtp::new),
    }
}

struct Server {
    store: Store,
    accounts: HashMap<AccountId, Syncing>,
}

struct Syncing {
    /// `None` once the server stops.
    worker: Option<Worker>,
    account: Account,
    status: Status,
    failing_since: Option<SystemTime>,
}

impl Server {
    fn start_accounts(
        &mut self,
        runtime: &Runtime,
        passwords: &Passwords,
        opened_from: &(PathBuf, Key),
        reports: &UnboundedSender<Report>,
    ) -> Result<(), Failed> {
        self.store.forget_trashed_drafts()?;
        let (tls, smtp) = trusted();
        for account in self.store.accounts()? {
            let id = account.id;
            let credential = match account_credential(passwords.clone(), &account) {
                Ok(credential) => credential,
                Err(error) => {
                    log::error!("account {} doesn't sync: {error}", id.0);
                    continue;
                }
            };
            let login = Login::new(&account, credential, tls.clone());
            let worker = Worker::start(runtime, login, smtp, opened_from.clone(), reports.clone());
            let syncing = Syncing {
                worker: Some(worker),
                account,
                status: Status::Syncing,
                failing_since: self.store.failing_since(id)?,
            };
            self.accounts.insert(id, syncing);
        }
        self.save_owed_drafts();
        let (version, count) = (env!("CARGO_PKG_VERSION"), self.accounts.len());
        log::info!("merle-server {version} runs, accounts: {count}");
        Ok(())
    }

    async fn run(mut self, mut reports: UnboundedReceiver<Report>, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        let (mut look_at, mut clean_up_at) = (Instant::now(), Instant::now());
        loop {
            tokio::select! {
                () = &mut stop => break,
                Some(report) = reports.recv() => self.receive(report),
                () = sleep_until(look_at) => {
                    look_at = Instant::now() + self.wake_snoozed();
                    if clean_up_at <= Instant::now() {
                        self.clean_up();
                        clean_up_at += CLEAN_UP;
                    }
                }
            }
        }
        log::info!("stopping");
        self.stop(reports).await;
    }

    /// Lets the mail being sent get out, stops every account and settles what their last reports say.
    async fn stop(mut self, mut reports: UnboundedReceiver<Report>) {
        let workers: Vec<_> = self
            .accounts
            .values_mut()
            .filter_map(|syncing| syncing.worker.take())
            .collect();
        wait_for_rounds(workers.iter().filter_map(Worker::send_round).collect(), FINISH).await;
        let stopping = async {
            for worker in workers {
                worker.stop().await;
            }
        };
        if timeout(STOP, stopping).await.is_err() {
            log::warn!("an account didn't stop in time and is cut off");
        }
        while let Ok(report) = reports.try_recv() {
            self.receive(report);
        }
    }

    fn receive(&mut self, report: Report) {
        match report {
            Report::Sync(account, event) => self.synced(account, &event),
            Report::Stopped(account, status) => self.set_status(account, status),
            Report::Sending(account, outcomes) => {
                for (draft, outcome) in outcomes {
                    self.sent_or_not(account, draft, &outcome);
                }
            }
            Report::Checking(_)
            | Report::Body(..)
            | Report::Inbox(_)
            | Report::Filtered
            | Report::Skipped(_)
            | Report::Delivering => {}
        }
    }

    /// Panics as a bug would, with a password in the message, once an account is in step.
    #[cfg(feature = "testing")]
    fn crash_if_asked(&self, account: AccountId) {
        if std::env::var_os("MERLE_TEST_CRASH").is_some() {
            let worker = self.accounts[&account].worker.as_ref();
            let secret = worker.map(|worker| worker.login().credential.secret());
            panic!("crashed with {}", secret.unwrap().expose());
        }
    }

    fn synced(&mut self, account: AccountId, event: &SyncEvent) {
        let id = account.0;
        match event {
            SyncEvent::Progress { .. } => self.set_failing_since(account, None),
            SyncEvent::Watching => {
                #[cfg(feature = "testing")]
                self.crash_if_asked(account);
                self.save_owed_drafts();
            }
            SyncEvent::Retrying { after, error } => {
                let seconds = after.as_secs();
                log::debug!("account {id}: {}, next try in {seconds} s", kind(error));
            }
            SyncEvent::Failed { error, .. } => {
                log::warn!("account {id}: a mailbox didn't sync: {}", kind(error));
            }
            SyncEvent::Refused { error, .. } => {
                log::warn!("account {id}: a change was given up: {}", kind(error));
            }
            SyncEvent::TooLarge { size, .. } => {
                log::debug!("account {id}: a message of {size} bytes is too large and stays on the server");
            }
        }
        let pop3 = self
            .accounts
            .get(&account)
            .is_some_and(|syncing| syncing.account.protocol != Protocol::Imap);
        if let Some(status) = Status::after(event, pop3) {
            self.set_status(account, status);
        }
    }

    fn set_status(&mut self, account: AccountId, status: Status) {
        let Some(syncing) = self.accounts.get_mut(&account) else {
            return;
        };
        let since = status.failing_since(syncing.failing_since);
        let id = account.0;
        if syncing.status != status {
            match &status {
                Status::Syncing | Status::NoPassword => {}
                Status::UpToDate => log::info!("account {id} is up to date"),
                Status::Offline => log::warn!("account {id} can't reach its server and tries again"),
                Status::Untrusted => log::warn!("account {id}: its server's certificate is refused"),
                Status::InUse => log::warn!("account {id}: another app reads its mailbox"),
                Status::LoginRefused => {
                    log::error!(
                        "account {id}: its server refused the sign-in, so it stops until the next start"
                    );
                }
                Status::Stopped(why) => log::error!("account {id} stops until the next start: {why}"),
            }
            syncing.status = status;
        }
        self.set_failing_since(account, since);
    }

    /// Keeps when `account`'s trouble started, for whoever opens the profile next.
    fn set_failing_since(&mut self, account: AccountId, since: Option<SystemTime>) {
        let Some(syncing) = self.accounts.get_mut(&account) else {
            return;
        };
        if syncing.failing_since != since {
            syncing.failing_since = since;
            if let Err(error) = self.store.set_failing_since(account, since) {
                log::warn!("can't save since when account {} fails: {error}", account.0);
            }
        }
    }

    fn sent_or_not(&mut self, account: AccountId, draft: u64, outcome: &Sending) {
        let id = account.0;
        match outcome {
            Sending::Sent => {
                log::info!("account {id} sent draft {draft}");
                if let Err(error) = self.store.delete_draft_saves(account, draft) {
                    log::warn!("the saves of draft {draft} weren't deleted: {error}");
                }
                self.wake(account);
            }
            Sending::Waiting => log::info!("account {id}: draft {draft} waits to be sent"),
            Sending::Failed(_) => {
                log::warn!("account {id} didn't send draft {draft}, which is back in its drafts");
                self.save_owed_drafts();
            }
        }
    }

    /// Queues saving to the server the drafts it has no latest version of, such as one that wasn't sent.
    fn save_owed_drafts(&mut self) {
        let owed = self.store.drafts_owed().unwrap_or_else(|error| {
            log::warn!("the drafts owed to the servers weren't read: {error}");
            Vec::new()
        });
        for draft in owed {
            if let Err(error) = self.save_draft(&draft) {
                log::warn!("draft {} wasn't saved to its server: {error}", draft.id);
            }
        }
    }

    fn save_draft(&mut self, draft: &LocalDraft) -> Result<(), Unsaved> {
        let Some(syncing) = self.accounts.get(&draft.account) else {
            return Ok(());
        };
        let save = draft_save(&syncing.account.identities, draft, Some(&self.store))
            .map_err(|_| Unsaved::Attachment)?;
        self.store.queue(draft.account, &save)?;
        self.store.draft_queued_for_server(draft)?;
        self.wake(draft.account);
        Ok(())
    }

    fn wake(&self, account: AccountId) {
        let syncing = self.accounts.get(&account);
        if let Some(worker) = syncing.and_then(|syncing| syncing.worker.as_ref()) {
            worker.wake();
        }
    }

    /// Brings back the snoozed mail that is due, and returns how long to wait before the next look.
    fn wake_snoozed(&mut self) -> Duration {
        match self.store.wake_snoozed(SystemTime::now()) {
            Ok(accounts) => {
                for account in accounts {
                    self.wake(account);
                }
            }
            Err(error) => log::warn!("snoozed mail wasn't brought back: {error}"),
        }
        let next = self.store.next_wake().ok().flatten();
        next.map_or(LOOK, |at| wait_for(at).max(SHORTEST_LOOK))
    }

    fn clean_up(&mut self) {
        match self.store.forget_old_agent_calls() {
            Ok(0) => {}
            Ok(calls) => log::info!("{calls} agents' calls of over a year ago left the log"),
            Err(error) => log::warn!("the agents' log wasn't cleaned up: {error}"),
        }
    }
}

/// Why a draft wasn't queued for its server. Neither shows the draft.
#[derive(Debug, thiserror::Error)]
enum Unsaved {
    #[error("one of its files can't be read")]
    Attachment,
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

/// `error` without its text, which can hold what the server said: a password it repeats, or mail.
fn kind(error: &Error) -> &'static str {
    match error {
        Error::Network(_) => "the server can't be reached",
        Error::Certificate(_) => "its certificate is refused",
        Error::Auth(_) => "it refused the sign-in",
        Error::Busy { .. } | Error::TooManyConnections(_) | Error::Deferred(_) => "it is busy",
        Error::Protocol(_) => "it gave an answer that makes no sense",
        Error::Rejected(_) => "it refused",
        Error::NotFound(_) | Error::Gone | Error::UidValidityChanged { .. } => "it is no longer there",
        Error::Uncertain(_) => "the answer was lost",
        Error::TooLarge => "it is too large",
        Error::Store(_) => "the database failed",
    }
}
