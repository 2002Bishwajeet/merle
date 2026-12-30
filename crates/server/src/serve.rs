use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use engine::{Account, AccountId, LocalDraft, Protocol, SyncEvent};
use mail_mcp::{KeyringConnect, MailServer};
use mail_service::{
    Login, Report, Sending, SmtpLogin, Status, Worker, draft_save, runtime, wait_for, wait_for_rounds,
};
use mail_smtp::Smtp;
use mail_store::{
    AgentSendState, Holder, Key, OpenedProfile, PasswordError, Passwords, QueuedSend, Store, SyncLock,
    account_credential, profile_directory,
};
use rustls::ClientConfig;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, interval, sleep_until, timeout};

use crate::mcp::{self, Endpoint, Place};
use crate::{keys, oauth};

/// How long mail that is on its way when the server is told to stop has to get out. What doesn't stays
/// queued for the next start.
const FINISH: Duration = Duration::from_secs(5);
/// How long the accounts then have to stop, and after them what else still runs.
const STOP: Duration = Duration::from_secs(2);
/// Who did what no command line and no request did, in the client log.
const SOURCE: &str = "server";
/// How long between two looks for snoozed mail that is due, when none is known to be.
const LOOK: Duration = Duration::from_secs(60);
const SHORTEST_LOOK: Duration = Duration::from_secs(1);
/// How often the server looks for what the command line (`admin.rs`) or agents did: accounts added or removed,
/// tokens made or revoked, mail changed, and what the owner did on Merle's page: sends approved.
const LOOK_FOR_ACCOUNTS: Duration = Duration::from_secs(10);
/// How often the logs let go of what they need not keep.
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
    let (directory, config) = keys::configured(directory.or_else(profile_directory))?;
    let (OpenedProfile { database, key, store }, passwords) = keys::open(Some(directory), true)?;
    let _syncing = SyncLock::take(&database, Holder::Server)?;
    let runtime = runtime();
    let stop = {
        let _entered = runtime.enter();
        stop_signal()?
    };
    let (reporter, reports) = unbounded_channel();
    let (tls, smtp) = trusted();
    let places = [
        config.mcp_port.map(Place::Local),
        config.public.map(Place::Public),
    ];
    let doors = places.into_iter().flatten().map(|place| Door {
        place,
        endpoint: None,
        has_failed: false,
    });
    let mut server = Server {
        runtime: &runtime,
        store,
        passwords: passwords?,
        opened_from: (database, key),
        tls,
        smtp,
        reporter,
        accounts: HashMap::new(),
        doors: doors.collect(),
        mail_server: None,
        agent_log_end: 0,
        approved: Vec::new(),
    };
    server.store.forget_trashed_drafts()?;
    server.agent_log_end = server.store.agent_log_end()?;
    runtime.block_on(async {
        server.look_for_accounts().await?;
        server.save_owed_drafts();
        let running = server
            .accounts
            .values()
            .filter(|syncing| syncing.worker.is_some());
        let (version, count) = (env!("CARGO_PKG_VERSION"), running.count());
        log::info!("merle-server {version} runs, accounts: {count}");
        server.run(reports, stop).await;
        Ok::<_, Failed>(())
    })?;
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
pub(crate) fn trusted() -> (Arc<ClientConfig>, SmtpLogin) {
    (imap::web_tls(), Smtp::new)
}

/// As without the feature, or any certificate when `MERLE_TEST_ANY_CERTIFICATE` is set.
#[cfg(feature = "testing")]
pub(crate) fn trusted() -> (Arc<ClientConfig>, SmtpLogin) {
    match std::env::var_os("MERLE_TEST_ANY_CERTIFICATE") {
        Some(_) => (fixture::tls_config(), Smtp::accepting_any_certificate),
        None => (imap::web_tls(), Smtp::new),
    }
}

/// `usual`.
#[cfg(not(feature = "testing"))]
fn usual_or(_variable: &str, usual: Duration) -> Duration {
    usual
}

/// `usual`, or the milliseconds that `variable` of the environment is set to.
#[cfg(feature = "testing")]
fn usual_or(variable: &str, usual: Duration) -> Duration {
    let set = std::env::var(variable).ok().and_then(|set| set.parse().ok());
    set.map_or(usual, Duration::from_millis)
}

struct Server<'a> {
    runtime: &'a Runtime,
    store: Store,
    passwords: Passwords,
    opened_from: (PathBuf, Key),
    tls: Arc<ClientConfig>,
    smtp: SmtpLogin,
    reporter: UnboundedSender<Report>,
    accounts: HashMap<AccountId, Syncing>,
    doors: Vec<Door>,
    /// The mail for agents, while an endpoint is open. They share it, so that its limits are for all of them.
    mail_server: Option<MailServer<KeyringConnect>>,
    /// The newest agent's call whose changes the accounts were woken for.
    agent_log_end: u64,
    /// The approved sends of agents that their accounts were told of and that didn't leave yet.
    approved: Vec<(u64, AccountId)>,
}

/// An endpoint for agents that the configuration names, open while somebody can use it.
struct Door {
    place: Place,
    endpoint: Option<Endpoint>,
    /// Whether it failed to start and the log says so already.
    has_failed: bool,
}

struct Syncing {
    /// `None` when its password can't be read, and once the server stops.
    worker: Option<Worker>,
    account: Account,
    status: Status,
    failing_since: Option<SystemTime>,
}

impl Syncing {
    /// Whether its server refused how it signed in, and `passwords` has something else by now.
    fn signed_in_again(&self, passwords: &Passwords) -> bool {
        let Some(worker) = self
            .worker
            .as_ref()
            .filter(|_| self.status == Status::LoginRefused)
        else {
            return false;
        };
        let saved = passwords.get(&self.account.host, &self.account.username);
        matches!(saved, Ok(Some(secret)) if secret != worker.login().credential.secret())
    }
}

impl Server<'_> {
    /// Stops the accounts that were removed, saved differently or signed in again, and starts those that
    /// are new, or changed.
    async fn look_for_accounts(&mut self) -> Result<(), mail_store::Error> {
        let saved = self.store.accounts()?;
        let passwords = &self.passwords;
        let gone: Vec<Syncing> = self
            .accounts
            .extract_if(|_, syncing| !saved.contains(&syncing.account) || syncing.signed_in_again(passwords))
            .map(|(_, syncing)| syncing)
            .collect();
        for syncing in gone {
            if let Some(worker) = syncing.worker
                && timeout(STOP, worker.stop()).await.is_err()
            {
                log::warn!("an account didn't stop in time and is cut off");
            }
            let id = syncing.account.id.0;
            match saved.contains(&syncing.account) {
                true => log::info!("account {id} was signed in again"),
                false => log::info!("account {id} was removed or changed"),
            }
        }
        for account in saved {
            if !self.accounts.contains_key(&account.id) {
                self.start(account)?;
            }
        }
        Ok(())
    }

    fn start(&mut self, account: Account) -> Result<(), mail_store::Error> {
        let id = account.id;
        let failing_since = self.store.failing_since(id)?;
        let client = account.oauth.and_then(oauth::client);
        let (worker, status) = match account_credential(self.passwords.clone(), &account, client) {
            Ok(credential) => {
                let login = Login::new(&account, credential, self.tls.clone());
                let (opened_from, reporter) = (self.opened_from.clone(), self.reporter.clone());
                let worker = Worker::start(self.runtime, login, self.smtp, opened_from, reporter);
                (Some(worker), Status::Syncing)
            }
            Err(error) => {
                log::error!("account {} doesn't sync: {error}", id.0);
                (None, Status::NoPassword)
            }
        };
        let syncing = Syncing {
            worker,
            account,
            status,
            failing_since,
        };
        self.accounts.insert(id, syncing);
        Ok(())
    }

    /// Opens each endpoint for agents once somebody can use it, and closes it when nobody can any more (AUTH-1).
    fn look_for_grants(&mut self) -> Result<(), mail_store::Error> {
        for index in 0..self.doors.len() {
            let door = &mut self.doors[index];
            let wanted = door.place.is_wanted(&self.store)?;
            let is_open = door.endpoint.as_ref().is_some_and(Endpoint::is_running);
            if door.endpoint.is_some() && !(wanted && is_open) {
                door.endpoint = None;
                log::info!("the endpoint for agents at {} is closed", door.place);
            }
            if !wanted || is_open {
                continue;
            }
            let place = door.place.clone();
            let opened = self.open_to_agents(place);
            let door = &mut self.doors[index];
            match opened {
                Ok(endpoint) => {
                    door.endpoint = Some(endpoint);
                    door.has_failed = false;
                    log::info!("agents with a token reach their mail at {}", door.place);
                }
                Err(error) if !std::mem::replace(&mut door.has_failed, true) => {
                    log::error!("agents can't reach their mail, and this is tried again: {error}");
                }
                Err(_) => {}
            }
        }
        if self.doors.iter().all(|door| door.endpoint.is_none()) {
            self.mail_server = None;
        }
        Ok(())
    }

    fn open_to_agents(&mut self, place: Place) -> Result<Endpoint, mcp::Failed> {
        let key = self.passwords.token_key()?;
        let server = if let Some(server) = &self.mail_server {
            server.clone()
        } else {
            let (database, store_key) = &self.opened_from;
            let store = Store::open(database, store_key)?;
            let mut server = mcp::mail_server(store, self.passwords.clone(), self.tls.clone());
            if let Some(public) = self.doors.iter().find_map(|door| door.place.public()) {
                server = server.approving_at(public);
            }
            self.mail_server.insert(server).clone()
        };
        Endpoint::start(server, key, place)
    }

    /// Drops what agents asked to send and the owner didn't answer in time, which counts as rejected.
    fn look_for_expired_sends(&mut self) -> Result<(), mail_store::Error> {
        for send in self.store.expire_sends(SystemTime::now())? {
            let id = send.id;
            log::info!("send {id} of the grant {} expired unanswered", send.grant.id);
            self.log_send("send.expire", &send, "ok");
        }
        Ok(())
    }

    /// Logs what became of a send that the grant of an agent asked for (LOG-2).
    fn log_send(&mut self, action: &str, send: &QueuedSend, outcome: &str) {
        let line = send.client_action(action, outcome, SOURCE);
        let logged = self.store.log_client_action(&line);
        if let Err(error) = logged {
            log::error!("{action} of send {} is not in the client log: {error}", send.id);
        }
    }

    /// Has the accounts carry out what agents did since the last look, and send what the owner approved.
    fn look_for_changes(&mut self) -> Result<(), mail_store::Error> {
        let end = self.store.agent_log_end()?;
        if std::mem::replace(&mut self.agent_log_end, end) != end {
            for syncing in self.accounts.values() {
                if let Some(worker) = &syncing.worker {
                    worker.wake();
                }
            }
        }
        // Each once: a send that waits for its mail server is tried again only so often.
        let approved = self.store.approved_sends()?;
        for (_, account) in approved.iter().filter(|send| !self.approved.contains(send)) {
            let syncing = self.accounts.get(account);
            if let Some(worker) = syncing.and_then(|syncing| syncing.worker.as_ref()) {
                worker.send_due();
            }
        }
        self.approved = approved;
        Ok(())
    }

    async fn run(mut self, mut reports: UnboundedReceiver<Report>, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        let (mut look_at, mut clean_up_at) = (Instant::now(), Instant::now());
        let mut look_for_accounts = interval(usual_or("MERLE_TEST_LOOK", LOOK_FOR_ACCOUNTS));
        loop {
            tokio::select! {
                () = &mut stop => break,
                Some(report) = reports.recv() => self.receive(report),
                _ = look_for_accounts.tick() => {
                    if let Err(error) = self.look_for_accounts().await {
                        log::warn!("the accounts weren't read: {error}");
                    }
                    let looked = self
                        .look_for_grants()
                        .and_then(|()| self.look_for_expired_sends())
                        .and_then(|()| self.look_for_changes());
                    if let Err(error) = looked {
                        log::warn!("what agents may do and did wasn't read: {error}");
                    }
                }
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
        self.doors.clear();
        self.mail_server = None;
        let workers: Vec<_> = self
            .accounts
            .values_mut()
            .filter_map(|syncing| syncing.worker.take())
            .collect();
        let finish = usual_or("MERLE_TEST_FINISH", FINISH);
        wait_for_rounds(workers.iter().filter_map(Worker::send_round).collect(), finish).await;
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

    fn synced(&mut self, account: AccountId, event: &SyncEvent) {
        let id = account.0;
        match event {
            SyncEvent::Progress { .. } | SyncEvent::HistoryProgress { .. } | SyncEvent::Live => {
                self.set_failing_since(account, None);
            }
            SyncEvent::Watching => {
                #[cfg(feature = "testing")]
                if let Some(worker) = self
                    .accounts
                    .get(&account)
                    .and_then(|syncing| syncing.worker.as_ref())
                {
                    crate::crash_if_asked(&worker.login().credential.secret());
                }
                self.save_owed_drafts();
            }
            SyncEvent::Retrying { after, error } => {
                let seconds = after.as_secs();
                log::debug!("account {id}: {}, next try in {seconds} s", error.kind());
            }
            SyncEvent::Failed { error, .. } => {
                log::warn!("account {id}: a mailbox didn't sync: {}", error.kind());
            }
            SyncEvent::Refused { error, .. } => {
                log::warn!("account {id}: a change was given up: {}", error.kind());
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
        let refused = status == Status::LoginRefused && syncing.status != status;
        if syncing.status != status {
            match &status {
                Status::Syncing | Status::NoPassword => {}
                Status::UpToDate => log::info!("account {id} is up to date"),
                Status::Offline => log::warn!("account {id} can't reach its server and tries again"),
                Status::Untrusted => log::warn!("account {id}: its server's certificate is refused"),
                Status::InUse => log::warn!("account {id}: another app reads its mailbox"),
                Status::LoginRefused if syncing.account.oauth.is_some() => {
                    log::error!(
                        "account {id} needs signing in again: run `account add --oauth` with its address"
                    );
                }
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
        if refused && let Err(error) = self.store.set_login_refused(account) {
            log::warn!("can't save that account {id} needs signing in again: {error}");
        }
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
                self.settle_send(draft, "ok");
            }
            Sending::Waiting => log::info!("account {id}: draft {draft} waits to be sent"),
            Sending::Failed(_) => {
                log::warn!("account {id} didn't send draft {draft}, which is back in its drafts");
                self.settle_send(draft, "failed");
                self.save_owed_drafts();
            }
        }
    }

    /// Logs that the send of `draft` is over, if an agent's grant asked for it.
    fn settle_send(&mut self, draft: u64, outcome: &str) {
        match self.store.send_of_draft(draft) {
            Ok(Some(send)) => {
                let is_unsure = send.state == AgentSendState::Unconfirmed;
                let outcome = if is_unsure { "unconfirmed" } else { outcome };
                log::info!("send {} of the grant {}: {outcome}", send.id, send.grant.id);
                self.log_send("send", &send, outcome);
            }
            Ok(None) => {}
            Err(error) => log::warn!("whether an agent asked to send draft {draft} wasn't read: {error}"),
        }
    }

    /// Queues saving to the server the drafts it has no latest version of, such as one that wasn't sent.
    fn save_owed_drafts(&mut self) {
        let owed = self.store.drafts_owed().unwrap_or_else(|error| {
            log::warn!("the drafts owed to the servers weren't read: {error}");
            Vec::new()
        });
        for draft in owed {
            let id = draft.id;
            if let Err(error) = self.save_draft(draft) {
                log::warn!("draft {id} wasn't saved to its server: {error}");
            }
        }
    }

    /// Queues saving `draft`, which comes without its images.
    fn save_draft(&mut self, mut draft: LocalDraft) -> Result<(), Unsaved> {
        let Some(syncing) = self.accounts.get(&draft.account) else {
            return Ok(());
        };
        draft.inline = self.store.draft_images(draft.id)?;
        let save = draft_save(&syncing.account.identities, &draft, Some(&self.store))
            .map_err(|_| Unsaved::Attachment)?;
        self.store.queue(draft.account, &save)?;
        self.store.draft_queued_for_server(&draft)?;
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
        match self.store.forget_old_client_actions() {
            Ok(0) => {}
            Ok(actions) => log::info!("{actions} actions of over a year ago left the client log"),
            Err(error) => log::warn!("the client log wasn't cleaned up: {error}"),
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
