//! The outbox: sends the drafts handed over to be sent, once each.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use engine::trust::KnownBy;
use engine::{
    Account, AccountId, Action, Answer, Credential, Delivery, Error, Identities, LocalDraft, LocalSent,
    Outbox, Outgoing, Protocol, SentMailbox, Transport,
};
use mail_mime::{AttachmentUnreadable, Draft, build_message};
use mail_smtp::{Smtp, SmtpServer, server_saves_sent};
use mail_store::{AGENT_DRAFTS, Key, Leave, Store};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::{Notify, oneshot};

use crate::worker::{IDLE_STORE, Login, Report, next_or_let_go, wait_for};
use crate::{Unprotected, approval, openpgp};

/// How long mail that couldn't be sent waits before the next try, unless sync wakes it sooner.
const SEND_RETRY: Duration = Duration::from_secs(60);
/// How many rounds that reach the incoming server a draft may wait through before it goes back to
/// the drafts: an SMTP server that is never reached may not be where it was guessed to be, and
/// one may keep turning a message away.
pub(crate) const SEND_TRIES: u32 = 5;

/// Asks a worker for a send round, answered once one that started after the asking is over.
pub(crate) type RoundAsked = oneshot::Sender<()>;

/// Logs in to an SMTP server with an account's password or OAuth grant.
pub type SmtpLogin = fn(&SmtpServer, &Credential) -> engine::Result<Smtp>;

/// What became of a draft handed over to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sending {
    Sent,
    /// Still waiting to go: the server can't be reached or turned it away for now.
    Waiting,
    /// Back in the drafts, not sent.
    Failed {
        subject: String,
        why: NotSent,
    },
    /// Back in the drafts, possibly sent: the server had the whole message but didn't confirm it.
    Unconfirmed {
        subject: String,
    },
}

/// Why a draft handed over to be sent didn't go out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotSent {
    #[error(transparent)]
    Server(#[from] Error),
    #[error("{host}:{port} didn't take it after {tries} tries")]
    NotTaken { host: String, port: u16, tries: u32 },
    #[error("it isn't what was approved")]
    NotApproved,
    #[error("{name} can't be read ({detail})")]
    FileUnread { name: String, detail: String },
    #[error(transparent)]
    Unprotected(#[from] Unprotected),
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

impl From<AttachmentUnreadable> for NotSent {
    fn from(AttachmentUnreadable { name, source }: AttachmentUnreadable) -> Self {
        Self::FileUnread {
            name,
            detail: source.to_string(),
        }
    }
}

/// Where and how an account submits mail.
pub(crate) struct Submission {
    pub(crate) account: Account,
    pub(crate) connect: SmtpLogin,
}

/// Sends the account's drafts handed over to be sent, each time it is woken, once the undo-send
/// window of each is over and, while some wait for the server or the store can't be opened, every
/// [`SEND_RETRY`]. Each round answers the requests for one in `asked` that came before it started.
pub(crate) async fn send_drafts(
    login: &Login,
    submission: &Submission,
    database: &Path,
    key: &Key,
    (wake, mut asked): (&Notify, UnboundedReceiver<RoundAsked>),
    reports: &UnboundedSender<Report>,
) {
    let account = submission.account.id;
    let mut store = None;
    let mut sender = Sender::default();
    loop {
        if store.is_none() {
            store = Store::open(database, key)
                .inspect_err(|error| log::warn!("the outbox can't open the store: {error}"))
                .ok();
        }
        let answers: Vec<_> = std::iter::from_fn(|| asked.try_recv().ok()).collect();
        let outcomes = match &mut store {
            Some(store) => {
                sender
                    .round(store, (database, key), login, submission, reports)
                    .await
            }
            None => Vec::new(),
        };
        for answer in answers {
            let _ = answer.send(());
        }
        let waiting = !sender.sent_copies.is_empty()
            || outcomes.iter().any(|(_, outcome)| *outcome == Sending::Waiting);
        if !outcomes.is_empty() {
            drop(reports.send(Report::Sending(account, outcomes)));
        }
        let held = store
            .as_ref()
            .and_then(|store| store.next_send_at(account).ok().flatten())
            .map(wait_for);
        let retry = (waiting || store.is_none()).then_some(SEND_RETRY);
        let woken = next_or_let_go(&mut store, IDLE_STORE, wake.notified());
        match held.into_iter().chain(retry).min() {
            Some(wait) => drop(tokio::time::timeout(wait, woken).await),
            None => woken.await,
        }
    }
}

/// Waits until each of `rounds` is answered, or its worker gone, for at most `limit`.
pub async fn wait_for_rounds(rounds: Vec<oneshot::Receiver<()>>, limit: Duration) {
    let all = async {
        for round in rounds {
            drop(round.await);
        }
    };
    drop(tokio::time::timeout(limit, all).await);
}

#[derive(Default)]
pub(crate) struct Sender {
    /// Drafts handed over that wait to go out, whose recipients are counted already.
    waiting: HashMap<u64, Waiting>,
    /// Sent mail whose copy in Sent is still due.
    sent_copies: Vec<Outbox>,
}

/// A draft built once, so every try sends the same message with the same Message-ID.
struct Waiting {
    message: Outgoing,
    /// Rounds that reached the server without it being sent.
    tries: u32,
}

/// The local Sent mailbox of a POP3 account, on a store connection of its own for each copy: the
/// one the drafts come from is busy while they are sent.
struct SentHere<'a> {
    database: &'a Path,
    key: &'a Key,
    account: AccountId,
}

impl SentMailbox for SentHere<'_> {
    async fn file(&mut self, message: &[u8]) -> engine::Result<()> {
        let store = &mut Store::open(self.database, self.key)?;
        let account = self.account;
        LocalSent { store, account }.file(message).await
    }
}

impl Sender {
    pub(crate) async fn round(
        &mut self,
        store: &mut Store,
        opened_from: (&Path, &Key),
        login: &Login,
        submission: &Submission,
        reports: &UnboundedSender<Report>,
    ) -> Vec<(u64, Sending)> {
        let account = submission.account.id;
        let mut outcomes: Vec<_> = store
            .uncertain_drafts(account)
            .unwrap_or_default()
            .into_iter()
            .map(|draft| (draft.id, maybe_sent(store, draft)))
            .collect();
        let due = store
            .any_draft_due(account, SystemTime::now())
            .unwrap_or_default();
        if due || !self.sent_copies.is_empty() {
            outcomes.extend(
                self.send_due(store, opened_from, login, submission, reports)
                    .await,
            );
        }
        self.forget_settled(store, account);
        outcomes
    }

    /// Takes the drafts due only once the server answered or didn't, so that until then they can
    /// be taken back, and lets go of those that didn't go out.
    async fn send_due(
        &mut self,
        store: &mut Store,
        (database, key): (&Path, &Key),
        login: &Login,
        submission: &Submission,
        reports: &UnboundedSender<Report>,
    ) -> Vec<(u64, Sending)> {
        let account = submission.account.id;
        let connected = match submission.account.protocol {
            Protocol::Imap => login.connect().await.map(Some),
            Protocol::Pop3 { .. } => login.reach_pop3().await.map(|()| None),
        };
        self.forget_settled(store, account);
        let drafts = store
            .take_drafts_due(account, SystemTime::now())
            .unwrap_or_default();
        let outcomes = match connected {
            Err(error @ Error::Auth(_)) => failed_all(store, drafts, &error),
            Err(_) => self.wait(store, drafts),
            Ok(imap) => match (submission.connect)(&submission.account.smtp, &login.credential) {
                Ok(mut smtp) => match imap {
                    Some(mut imap) => {
                        self.deliver(store, submission, &mut imap, &mut smtp, drafts, reports)
                            .await
                    }
                    None => {
                        let mut here = SentHere {
                            database,
                            key,
                            account,
                        };
                        self.deliver(store, submission, &mut here, &mut smtp, drafts, reports)
                            .await
                    }
                },
                Err(error) => failed_all(store, drafts, &error),
            },
        };
        if let Err(error) = store.leave_waiting(account) {
            log::warn!("mail still waiting can't be taken back: {error}");
        }
        outcomes
    }

    /// Forgets the messages built for drafts that are gone or were taken back, so one edited and
    /// sent again goes out as it is now.
    fn forget_settled(&mut self, store: &Store, account: AccountId) {
        if self.waiting.is_empty() {
            return;
        }
        let kept = store.drafts_taken_before(account).unwrap_or_default();
        self.waiting.retain(|draft, _| kept.contains(draft));
    }

    /// Keeps `drafts` waiting while the server can't be reached, counting their recipients.
    fn wait(&mut self, store: &mut Store, drafts: Vec<LocalDraft>) -> Vec<(u64, Sending)> {
        drafts
            .into_iter()
            .map(|draft| {
                let outcome = match self.message(store, &draft) {
                    Ok(message) => {
                        self.counted(store, &draft, message);
                        Sending::Waiting
                    }
                    Err(why) => not_sent(store, draft.clone(), why),
                };
                (draft.id, outcome)
            })
            .collect()
    }

    /// Sends `drafts` in order until one has to wait, once the Sent copies still due are made.
    /// A draft still waiting after [`SEND_TRIES`] goes back to the drafts.
    pub(crate) async fn deliver(
        &mut self,
        store: &mut Store,
        submission: &Submission,
        sent_mailbox: &mut impl SentMailbox,
        smtp: &mut impl Transport,
        drafts: Vec<LocalDraft>,
        reports: &UnboundedSender<Report>,
    ) -> Vec<(u64, Sending)> {
        if !drafts.is_empty() {
            drop(reports.send(Report::Delivering));
        }
        for copies in &mut self.sent_copies {
            drop(copies.flush(sent_mailbox, smtp).await);
        }
        self.sent_copies.retain(|copies| !copies.is_empty());
        let server = &submission.account.smtp;
        // A copy the server saves never reaches the local Sent of a POP3 account.
        let server_saves = submission.account.protocol == Protocol::Imap && server_saves_sent(&server.host);
        let mut outcomes = Vec::new();
        for draft in drafts {
            let message = match self.message(store, &draft) {
                Ok(message) => message,
                Err(why) => {
                    outcomes.push((draft.id, not_sent(store, draft, why)));
                    continue;
                }
            };
            let mut outbox = Outbox::new(server_saves);
            let mut uncertain = |_: &Outgoing| {
                if let Err(error) = store.set_uncertain(draft.id, true) {
                    log::warn!("draft {} may be sent twice after a crash: {error}", draft.id);
                }
            };
            let sent = outbox
                .send(sent_mailbox, smtp, message.clone(), &mut uncertain)
                .await;
            let outcome = match sent {
                Ok(Delivery::Sent) => Sending::Sent,
                Ok(Delivery::Queued | Delivery::Held(_)) => Sending::Waiting,
                Err(Error::Uncertain(_)) => maybe_sent(store, draft.clone()),
                Err(error) => not_sent(store, draft.clone(), error.into()),
            };
            let outcome = match outcome {
                Sending::Waiting => {
                    if let Err(error) = store.set_uncertain(draft.id, false) {
                        log::warn!("draft {} won't be sent again: {error}", draft.id);
                    }
                    let waiting = self.counted(store, &draft, message);
                    waiting.tries += 1;
                    if waiting.tries < SEND_TRIES {
                        Sending::Waiting
                    } else {
                        let why = NotSent::NotTaken {
                            host: server.host.clone(),
                            port: server.port,
                            tries: SEND_TRIES,
                        };
                        not_sent(store, draft.clone(), why)
                    }
                }
                Sending::Sent => {
                    self.counted(store, &draft, message);
                    if let Err(error) = know_recipients(store, &draft) {
                        log::warn!("the recipients of draft {} aren't known: {error}", draft.id);
                    }
                    if let Err(error) = store.send_left(draft.id) {
                        log::warn!("the agent isn't told that draft {} left: {error}", draft.id);
                    }
                    if let Err(error) = store.remove_draft(draft.id) {
                        log::warn!("sent draft {} stays in the store: {error}", draft.id);
                    }
                    if !outbox.is_empty() {
                        self.sent_copies.push(outbox);
                    }
                    Sending::Sent
                }
                failed => failed,
            };
            let stop = outcome == Sending::Waiting;
            outcomes.push((draft.id, outcome));
            if stop {
                break;
            }
        }
        outcomes
    }

    /// The message `draft` goes out as: the one built for it before, or built now.
    fn message(&self, store: &mut Store, draft: &LocalDraft) -> Result<Outgoing, NotSent> {
        if let Some(waiting) = self.waiting.get(&draft.id) {
            return Ok(waiting.message.clone());
        }
        let built = approval::built(store, draft)?;
        let is_approved = match store.may_leave(draft.id)? {
            Leave::Free => true,
            Leave::Approved(digest) => approval::digest(&built, draft) == digest,
            Leave::Refused => false,
        };
        if !is_approved {
            log::error!("draft {} is not what was approved and doesn't leave", draft.id);
            return Err(NotSent::NotApproved);
        }
        Ok(Outgoing {
            from: built.from.email.clone(),
            recipients: draft
                .recipients()
                .into_iter()
                .map(|address| address.email)
                .collect(),
            message: openpgp::outgoing(store, &built, draft)?,
        })
    }

    /// The entry of `draft`, sent or waiting as `message`, counting its recipients the first time.
    fn counted(&mut self, store: &mut Store, draft: &LocalDraft, message: Outgoing) -> &mut Waiting {
        self.waiting.entry(draft.id).or_insert_with(|| {
            let message_id = engine::message_id(&message.message).unwrap_or_default();
            if let Err(error) = store.record_sent(&message_id, &draft.recipients(), SystemTime::now()) {
                log::warn!("the recipients of draft {} weren't counted: {error}", draft.id);
            }
            Waiting { message, tries: 0 }
        })
    }
}

/// Makes those the user wrote to in `draft` known senders. Not whom they replied to, who only wrote first, nor
/// whom an agent wrote to, since it reads what strangers write.
pub(crate) fn know_recipients(store: &mut Store, draft: &LocalDraft) -> mail_store::Result<()> {
    let reply =
        draft.in_reply_to.is_some() || matches!(draft.answers, Some((_, Answer::Reply | Answer::ReplyAll)));
    if reply || draft.id >= AGENT_DRAFTS || store.answers_meeting(draft.id)? {
        return Ok(());
    }
    for recipient in draft.recipients() {
        store.know_sender(&recipient.email, KnownBy::Sent, SystemTime::now())?;
    }
    Ok(())
}

/// Puts `draft` back among the drafts being written, as not sent because of `why`. An
/// agent's send of it is given back to the agents' limits.
pub(crate) fn not_sent(store: &mut Store, draft: LocalDraft, why: NotSent) -> Sending {
    let subject = back_in_drafts(store, draft, false);
    Sending::Failed { subject, why }
}

/// Puts `draft` back among the drafts being written, as possibly sent: the SMTP server had the
/// whole message when the connection or its answer was lost, so it isn't sent again by itself.
fn maybe_sent(store: &mut Store, draft: LocalDraft) -> Sending {
    let subject = back_in_drafts(store, draft, true);
    Sending::Unconfirmed { subject }
}

/// Puts `draft` back among the drafts being written, as not sent or as possibly sent, and gives its subject.
fn back_in_drafts(store: &mut Store, mut draft: LocalDraft, maybe_sent: bool) -> String {
    if let Err(error) = store.back_in_drafts(&mut draft, maybe_sent) {
        log::warn!("draft {} stays handed over: {error}", draft.id);
    }
    draft.subject.trim().to_owned()
}

fn failed_all(store: &mut Store, drafts: Vec<LocalDraft>, error: &Error) -> Vec<(u64, Sending)> {
    drafts
        .into_iter()
        .map(|draft| (draft.id, not_sent(store, draft, error.clone().into())))
        .collect()
}

/// `draft` as the mime crate builds it, from the identity it is sent as, with its files read:
/// those `store` keeps from it, the rest from the disk.
pub(crate) fn build_draft(
    identities: &Identities,
    draft: &LocalDraft,
    store: Option<&Store>,
) -> Result<Draft, AttachmentUnreadable> {
    let kept = |id| match store {
        Some(store) => store.read_kept_file(id),
        None => Err(std::io::ErrorKind::NotFound.into()),
    };
    let files = mail_mime::read_attachments(&draft.attachments, kept)?;
    Ok(Draft::from_local(draft, identities, files))
}

/// The change that saves `draft`, built as [`build_draft`] does, to its account's Drafts mailbox.
pub fn draft_save(
    identities: &Identities,
    draft: &LocalDraft,
    store: Option<&Store>,
) -> Result<Action, AttachmentUnreadable> {
    Ok(Action::AppendDraft {
        draft: draft.id,
        message: build_message(&build_draft(identities, draft, store)?),
        replaces: Vec::new(),
    })
}
