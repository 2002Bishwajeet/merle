use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use crate::settings::time_of;
use crate::{
    AccountId, Address, Category, Download, Envelope, Error, FlagUpdate, Listed, Mailbox, MailboxId,
    MailboxRole, MessageId, MessageSummary, Messages, NotifyMail, NotifyShows, NotifySound, Pop3Store,
    Result, SavedDraft, Settings, Uid, UidValidity, WantedBody, sync::LocalStore,
};

/// More new messages than this for one account raise one summary instead of one each.
pub const SUMMARY_OVER: usize = 3;
/// How long new mail that notifies only from Primary waits to be filed under a category. Mail not
/// filed by then counts as filed in Primary.
pub const FILING_WAIT: Duration = Duration::from_secs(10);
const MAX_QUEUED: usize = 1000;
const FORMAT: &str = "rust-mail notifications 1";
/// Starts the line of a message still waiting to be filed in what [`Notifier::save`] writes.
const WAITING: &str = "waiting ";
/// Starts the line that says when a pause ends in what [`Notifier::save`] writes.
const PAUSE: &str = "pause ";
/// When a pause until tomorrow ends without quiet hours, in minutes of the day.
const MORNING: u16 = 8 * 60;
/// Subjects that header protection puts outside an encrypted message: "[...]" (RFC 9788
/// §4.2.1) and the older "..." of Autocrypt and Enigmail.
const PROTECTED_SUBJECTS: [&str; 2] = ["[...]", "..."];
/// Local parts, without punctuation, of senders that are machines, not people.
const AUTOMATED_SENDERS: [&str; 7] = [
    "noreply",
    "donotreply",
    "mailerdaemon",
    "postmaster",
    "bounce",
    "notification",
    "newsletter",
];

/// Where a message is: enough to open it from a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MailKey {
    pub account: AccountId,
    pub mailbox: MailboxId,
    pub uid: Uid,
}

/// A message sync stored in an Inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMail {
    pub key: MailKey,
    pub from: Option<Address>,
    pub subject: Option<String>,
    /// Its header says it is encrypted.
    pub encrypted: bool,
    pub seen: bool,
}

impl NewMail {
    pub fn of(key: MailKey, envelope: &Envelope, seen: bool) -> Self {
        Self {
            key,
            from: envelope.from.first().cloned(),
            subject: envelope.subject.clone(),
            encrypted: envelope.marks.encrypted,
            seen,
        }
    }
}

/// What sync changed in an Inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxChange {
    Arrived(Vec<NewMail>),
    /// Read, moved or deleted, here or on another device.
    Gone(Vec<MailKey>),
}

/// One desktop notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AlertId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub id: AlertId,
    pub kind: AlertKind,
    /// What it may say. `kind` already leaves out what a single message may not.
    pub shows: NotifyShows,
    /// Play the new-mail sound: set on the first alert of a batch with mail that is to make one.
    pub sound: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertKind {
    /// One message. `from` and `subject` are `None` when the user chose not to show them, and
    /// `subject` always is for an encrypted message.
    Message {
        key: MailKey,
        from: Option<Address>,
        subject: Option<String>,
        encrypted: bool,
    },
    /// Several new messages, newest first and never none: more than [`SUMMARY_OVER`] of one
    /// account at once, or one account's mail that came in a quiet time or was never shown before a
    /// restart.
    Summary { mail: Vec<MailKey> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Queued {
    key: MailKey,
    alert: AlertId,
    shown: bool,
}

/// Decides which new Inbox mail raises a notification and which notification to withdraw.
/// Its queue outlives the app ([`Notifier::save`]): mail notifies once, and mail queued but
/// never shown is shown on the next start.
///
/// It is a quiet time, in which mail is only queued, while any of these holds: do not disturb, a
/// pause until tomorrow, quiet hours, a quiet weekend. All but the first follow the clock, which
/// it hears of through [`Notifier::follow_clock`]. What ends a quiet time says so, and
/// [`Notifier::recovered`] then raises what came in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Notifier {
    do_not_disturb: bool,
    /// When the pause ends by the clock of wherever the computer is then.
    pause: Option<DateTime>,
    /// Whether a pause, quiet hours or a quiet weekend held when it last heard of the clock.
    timed: bool,
    queue: VecDeque<Queued>,
    /// Mail of accounts that notify only from Primary, not filed under a category yet.
    waiting: VecDeque<MailKey>,
    next_alert: u64,
}

impl Notifier {
    /// The alerts for `mail`, queued until [`Notifier::shown`]. Mail already seen, already
    /// queued, landing in `viewing`, the mailbox on screen, or of an account whose mail isn't to
    /// notify raises none. Mail that notifies only from Primary waits for [`Notifier::filed`].
    /// In a quiet time the mail is only queued.
    pub fn arrived(&mut self, mail: &[NewMail], viewing: &[MailboxId], settings: &Settings) -> Vec<Alert> {
        let mut fresh = Vec::new();
        for mail in mail {
            if mail.seen || viewing.contains(&mail.key.mailbox) || self.is_queued(mail.key) {
                continue;
            }
            match settings.notify_accounts.mail(mail.key.account) {
                NotifyMail::All => fresh.push(mail),
                NotifyMail::Primary => self.waiting.push_back(mail.key),
                NotifyMail::Nothing => {}
            }
        }
        let excess = self.waiting.len().saturating_sub(MAX_QUEUED);
        self.waiting.drain(..excess);
        self.raise(fresh, settings)
    }

    /// All the mail it keeps: queued, on screen or not, and waiting to be filed.
    pub fn mail(&self) -> Vec<MailKey> {
        let queued = self.queue.iter().map(|q| q.key);
        queued.chain(self.waiting.iter().copied()).collect()
    }

    /// The mail that waits to be filed under a category, oldest first.
    pub fn waiting(&self) -> Vec<MailKey> {
        self.waiting.iter().copied().collect()
    }

    /// The alerts for the mail in `mail` that was waiting to be filed and is now filed under the
    /// category beside it, as [`Notifier::arrived`] raises them. It waits no longer, so filing it
    /// again raises nothing.
    pub fn filed(
        &mut self,
        mail: &[(NewMail, Category)],
        viewing: &[MailboxId],
        settings: &Settings,
    ) -> Vec<Alert> {
        let mut fresh = Vec::new();
        for (mail, category) in mail {
            let Some(at) = self.waiting.iter().position(|&key| key == mail.key) else {
                continue;
            };
            self.waiting.remove(at);
            if !mail.seen
                && !viewing.contains(&mail.key.mailbox)
                && settings.notifies(mail.key.account, *category)
            {
                fresh.push(mail);
            }
        }
        self.raise(fresh, settings)
    }

    fn raise(&mut self, mut fresh: Vec<&NewMail>, settings: &Settings) -> Vec<Alert> {
        fresh.sort_unstable_by_key(|m| (m.key.account, m.key.uid));
        if self.is_quiet_time() {
            for mail in fresh {
                self.enqueue([mail.key]);
            }
            return Vec::new();
        }
        let mut alerts = Vec::new();
        for of_account in fresh.chunk_by(|a, b| a.key.account == b.key.account) {
            if of_account.len() > SUMMARY_OVER {
                let mail = of_account.iter().map(|m| m.key).collect();
                alerts.push(self.summary(mail, settings));
            } else {
                for mail in of_account {
                    let id = self.enqueue([mail.key]);
                    alerts.push(alert(id, message(mail, settings.notify_shows), settings));
                }
            }
        }
        if let Some(first) = alerts.first_mut() {
            first.sound = match settings.notify_sound {
                NotifySound::People => fresh
                    .iter()
                    .any(|m| m.from.as_ref().is_some_and(|from| !is_automated(from))),
                NotifySound::All => true,
                NotifySound::Never => false,
            };
        }
        alerts
    }

    /// Whether do not disturb is on.
    pub fn quiet(&self) -> bool {
        self.do_not_disturb
    }

    /// Turns do not disturb on or off. Returns whether that ended a quiet time.
    pub fn set_quiet(&mut self, quiet: bool) -> bool {
        self.change_quiet(|this| this.do_not_disturb = quiet)
    }

    /// Pauses until quiet hours end tomorrow, or until 08:00 when there are none.
    pub fn pause_until_tomorrow(&mut self, now: SystemTime, zone: &TimeZone, settings: &Settings) {
        let ends = if settings.quiet_hours {
            settings.quiet_to
        } else {
            MORNING
        };
        let now = Timestamp::try_from(now).ok();
        let tomorrow = now.and_then(|now| zone.to_datetime(now).date().tomorrow().ok());
        self.pause = tomorrow.and_then(|day| time_of(day, ends));
        self.timed |= self.pause.is_some();
    }

    /// Ends the pause. Returns whether that ended a quiet time.
    pub fn resume(&mut self, now: SystemTime, zone: &TimeZone, settings: &Settings) -> bool {
        self.pause = None;
        self.follow_clock(now, zone, settings)
    }

    /// Has the pause of `other` in place of its own, unless that one is over. Returns whether that ended a
    /// quiet time.
    pub fn take_pause(
        &mut self,
        other: &Notifier,
        now: SystemTime,
        zone: &TimeZone,
        settings: &Settings,
    ) -> bool {
        self.pause = other.pause;
        self.follow_clock(now, zone, settings)
    }

    /// When the pause ends, if there is one.
    pub fn paused_until(&self, zone: &TimeZone) -> Option<SystemTime> {
        SystemTime::try_from(zone.to_timestamp(self.pause?).ok()?).ok()
    }

    /// Hears that it is `now` in `zone`: call it before mail is raised, and while
    /// [`Notifier::waits_for_clock`]. It ends a pause that is over. Returns whether a quiet time is
    /// over.
    pub fn follow_clock(&mut self, now: SystemTime, zone: &TimeZone, settings: &Settings) -> bool {
        self.change_quiet(|this| {
            if this.paused_until(zone).is_none_or(|end| end <= now) {
                this.pause = None;
            }
            this.timed = this.pause.is_some() || settings.quiet_at(now, zone);
        })
    }

    /// Whether a pause, quiet hours or a quiet weekend holds, which ends with time.
    pub fn waits_for_clock(&self) -> bool {
        self.timed
    }

    fn is_quiet_time(&self) -> bool {
        self.do_not_disturb || self.timed
    }

    fn change_quiet(&mut self, change: impl FnOnce(&mut Self)) -> bool {
        let was_quiet = self.is_quiet_time();
        change(self);
        was_quiet && !self.is_quiet_time()
    }

    /// The mail queued and not on screen, as in a quiet time, oldest first.
    pub fn unshown(&self) -> Vec<MailKey> {
        let unshown = self.queue.iter().filter(|q| !q.shown);
        unshown.map(|q| q.key).collect()
    }

    fn take_unshown(&mut self) -> Vec<MailKey> {
        let unshown = self.unshown();
        self.queue.retain(|q| q.shown);
        unshown
    }

    /// Records that `alert` is on screen, so a restart won't show it again. Returns `false`
    /// when its mail went while it was on its way, and it should be closed.
    pub fn shown(&mut self, alert: AlertId) -> bool {
        let mut wanted = false;
        for queued in self.queue.iter_mut().filter(|q| q.alert == alert) {
            queued.shown = true;
            wanted = true;
        }
        wanted
    }

    /// Forgets `gone` mail; returns the alerts left with no mail, which should be closed.
    pub fn withdraw(&mut self, gone: &[MailKey]) -> Vec<AlertId> {
        let gone: HashSet<MailKey> = gone.iter().copied().collect();
        self.drop_mail(|key| gone.contains(&key))
    }

    /// Forgets the mail of `account`, which was removed; returns the alerts left with no mail,
    /// which should be closed.
    pub fn forget(&mut self, account: AccountId) -> Vec<AlertId> {
        self.drop_mail(|key| key.account == account)
    }

    fn drop_mail(&mut self, gone: impl Fn(MailKey) -> bool) -> Vec<AlertId> {
        self.waiting.retain(|&key| !gone(key));
        let mut touched: Vec<AlertId> = Vec::new();
        self.queue.retain(|q| {
            let keep = !gone(q.key);
            if !keep && !touched.contains(&q.alert) {
                touched.push(q.alert);
            }
            keep
        });
        touched.retain(|&alert| !self.queue.iter().any(|q| q.alert == alert));
        touched
    }

    /// The queue, do not disturb and the pause as text. It names mail by account, mailbox
    /// and UID only: senders and subjects stay in the encrypted store (ADR-0003).
    pub fn save(&self) -> String {
        let mut text = format!("{FORMAT}\nquiet {}\n", u8::from(self.do_not_disturb));
        if let Some(end) = self.pause {
            text += &format!("{PAUSE}{end}\n");
        }
        for q in &self.queue {
            text += &format!("{} {} {}\n", key_text(q.key), q.alert.0, u8::from(q.shown));
        }
        for &key in &self.waiting {
            text += &format!("{WAITING}{}\n", key_text(key));
        }
        text
    }

    /// Reads what [`Notifier::save`] wrote, skipping anything malformed.
    pub fn load(text: &str) -> Notifier {
        let mut notifier = Notifier::default();
        let mut lines = text.lines();
        if lines.next() != Some(FORMAT) {
            return notifier;
        }
        for line in lines {
            if let Some(quiet) = line.strip_prefix("quiet ") {
                notifier.do_not_disturb = quiet == "1";
            } else if let Some(end) = line.strip_prefix(PAUSE) {
                notifier.pause = end.parse().ok();
            } else if let Some(waiting) = line.strip_prefix(WAITING) {
                notifier.waiting.extend(parse_waiting(waiting));
            } else if let Some(queued) = parse_queued(line) {
                let Some(next_alert) = queued.alert.0.checked_add(1) else {
                    continue;
                };
                notifier.next_alert = notifier.next_alert.max(next_alert);
                notifier.queue.push_back(queued);
            }
        }
        notifier
    }

    /// The alerts for mail that was queued but not shown, in a quiet time that is over or before a
    /// restart: one summary per account, as its sender and subject were not kept. In a quiet time
    /// that mail stays queued and raises nothing.
    pub fn recovered(&mut self, settings: &Settings) -> Vec<Alert> {
        if self.is_quiet_time() {
            return Vec::new();
        }
        let mut unshown = self.take_unshown();
        unshown.sort_by_key(|key| key.account);
        unshown
            .chunk_by(|a, b| a.account == b.account)
            .map(|of_account| self.summary(of_account.to_vec(), settings))
            .collect()
    }

    /// Queues `mail`, oldest first, under one summary.
    fn summary(&mut self, mut mail: Vec<MailKey>, settings: &Settings) -> Alert {
        let id = self.enqueue(mail.iter().copied());
        mail.reverse();
        alert(id, AlertKind::Summary { mail }, settings)
    }

    fn is_queued(&self, key: MailKey) -> bool {
        self.waiting.contains(&key) || self.queue.iter().any(|q| q.key == key)
    }

    fn enqueue(&mut self, keys: impl IntoIterator<Item = MailKey>) -> AlertId {
        let alert = AlertId(self.next_alert);
        self.next_alert += 1;
        for key in keys {
            self.queue.push_back(Queued {
                key,
                alert,
                shown: false,
            });
        }
        while self.queue.len() > MAX_QUEUED {
            self.queue.pop_front();
        }
        alert
    }
}

fn alert(id: AlertId, kind: AlertKind, settings: &Settings) -> Alert {
    Alert {
        id,
        kind,
        shows: settings.notify_shows,
        sound: false,
    }
}

fn message(mail: &NewMail, shows: NotifyShows) -> AlertKind {
    let subject = mail.subject.as_deref();
    let encrypted = mail.encrypted || subject.is_some_and(|s| PROTECTED_SUBJECTS.contains(&s.trim()));
    let shows_sender = shows != NotifyShows::OnlyThatMailCame;
    let shows_subject = shows == NotifyShows::SenderAndSubject && !encrypted;
    AlertKind::Message {
        key: mail.key,
        from: mail.from.clone().filter(|_| shows_sender),
        subject: mail.subject.clone().filter(|_| shows_subject),
        encrypted,
    }
}

/// Whether `address` belongs to a machine rather than a person, such as `no-reply@` or
/// `newsletter@`, judged by its local part.
pub fn is_automated(address: &Address) -> bool {
    let local_part = address.email.split('@').next().unwrap_or_default();
    let letters: String = local_part
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    AUTOMATED_SENDERS
        .iter()
        .any(|automated| letters.starts_with(automated))
}

fn key_text(key: MailKey) -> String {
    format!("{} {} {}", key.account.0, key.mailbox.0, key.uid.get())
}

fn parse_key(mut next: impl FnMut() -> Option<u64>) -> Option<MailKey> {
    Some(MailKey {
        account: AccountId(next()?),
        mailbox: MailboxId(next()?),
        uid: Uid::new(u32::try_from(next()?).ok()?)?,
    })
}

fn parse_waiting(line: &str) -> Option<MailKey> {
    let mut fields = line.split(' ').map(str::parse::<u64>);
    let mut next = || fields.next()?.ok();
    let key = parse_key(&mut next)?;
    next().is_none().then_some(key)
}

fn parse_queued(line: &str) -> Option<Queued> {
    let mut fields = line.split(' ').map(str::parse::<u64>);
    let mut next = || fields.next()?.ok();
    let queued = Queued {
        key: parse_key(&mut next)?,
        alert: AlertId(next()?),
        shown: match next()? {
            0 => false,
            1 => true,
            _ => return None,
        },
    };
    next().is_none().then_some(queued)
}

/// A [`LocalStore`] that tells `on_change` what sync changed in each account's Inbox: new mail,
/// and mail read, moved or deleted on any device.
///
/// Mail is new when its UID is at or past the UIDNEXT of the Inbox's last complete sync. The
/// first sync and a sync after a UIDVALIDITY change report none, and each sync of an Inbox
/// reports its new mail once, when the sync completes. So the history of an Inbox, the mail it
/// held when sync first saw it, never notifies, however long after sync stores it. For a POP3
/// account, it is a [`Pop3Store`] that tells what each poll says [arrived](Pop3Store::arrived).
pub struct InboxChanges<S, F> {
    store: S,
    on_change: F,
    inboxes: RefCell<HashMap<MailboxId, Inbox>>,
}

struct Inbox {
    account: AccountId,
    name: String,
    synced: Option<(UidValidity, Uid)>,
    arrived: Vec<NewMail>,
}

impl<S: LocalStore, F: FnMut(InboxChange)> InboxChanges<S, F> {
    pub fn new(store: S, on_change: F) -> Self {
        Self {
            store,
            on_change,
            inboxes: RefCell::default(),
        }
    }

    fn note(&self, account: AccountId, id: MailboxId, mailbox: &Mailbox) {
        if mailbox.role != Some(MailboxRole::Inbox) {
            return;
        }
        let mut inboxes = self.inboxes.borrow_mut();
        let inbox = inboxes.entry(id).or_insert_with(|| Inbox {
            account,
            name: mailbox.name.clone(),
            synced: None,
            arrived: Vec::new(),
        });
        if let Some(sync) = mailbox.sync {
            if inbox.synced.is_some_and(|(v, _)| v != sync.uid_validity) {
                inbox.arrived.clear();
            }
            inbox.synced = Some((sync.uid_validity, sync.uid_next));
        }
    }

    /// The Inbox that saving `mailbox` renumbers, dropping its stored messages.
    fn renumbered(&self, account: AccountId, mailbox: &Mailbox) -> Option<MailboxId> {
        let uid_validity = mailbox.sync?.uid_validity;
        self.inboxes
            .borrow()
            .iter()
            .find(|(_, inbox)| inbox.account == account && inbox.name == mailbox.name)
            .filter(|(_, inbox)| inbox.synced.is_some_and(|(v, _)| v != uid_validity))
            .map(|(&id, _)| id)
    }

    fn report_gone(&mut self, mailbox: MailboxId, uids: impl IntoIterator<Item = Uid>) {
        let Some(account) = self.inboxes.borrow().get(&mailbox).map(|i| i.account) else {
            return;
        };
        self.report_gone_from(account, mailbox, uids);
    }

    fn report_gone_from(
        &mut self,
        account: AccountId,
        mailbox: MailboxId,
        uids: impl IntoIterator<Item = Uid>,
    ) {
        let gone: Vec<MailKey> = uids
            .into_iter()
            .map(|uid| MailKey {
                account,
                mailbox,
                uid,
            })
            .collect();
        if !gone.is_empty() {
            (self.on_change)(InboxChange::Gone(gone));
        }
    }
}

impl<S: Pop3Store, F: FnMut(InboxChange)> Pop3Store for InboxChanges<S, F> {
    fn downloads(&self, account: AccountId) -> Result<Vec<Download>> {
        self.store.downloads(account)
    }

    fn save_download(&mut self, account: AccountId, listed: &Listed, raw: &[u8]) -> Result<NewMail> {
        self.store.save_download(account, listed, raw)
    }

    fn arrived(&mut self, mail: Vec<NewMail>) {
        self.store.arrived(mail.clone());
        (self.on_change)(InboxChange::Arrived(mail));
    }

    fn forget_downloads(&mut self, account: AccountId, uidls: &[String]) -> Result<()> {
        self.store.forget_downloads(account, uidls)
    }

    fn file_sent(&mut self, account: AccountId, message: &[u8]) -> Result<()> {
        self.store.file_sent(account, message)
    }
}

impl<S: LocalStore, F: FnMut(InboxChange)> LocalStore for InboxChanges<S, F> {
    fn mailboxes(&self, account: AccountId) -> Result<Vec<(MailboxId, Mailbox)>> {
        let mailboxes = self.store.mailboxes(account)?;
        for (id, mailbox) in &mailboxes {
            self.note(account, *id, mailbox);
        }
        Ok(mailboxes)
    }

    fn save_mailbox(&mut self, account: AccountId, mailbox: &Mailbox) -> Result<MailboxId> {
        let dropped = match self.renumbered(account, mailbox) {
            Some(id) => self.store.known_uids(id)?,
            None => Vec::new(),
        };
        let id = self.store.save_mailbox(account, mailbox)?;
        self.note(account, id, mailbox);
        self.report_gone(id, dropped);
        let arrived = match self.inboxes.borrow_mut().get_mut(&id) {
            Some(inbox) if mailbox.sync.is_some() => std::mem::take(&mut inbox.arrived),
            _ => Vec::new(),
        };
        if !arrived.is_empty() {
            (self.on_change)(InboxChange::Arrived(arrived));
        }
        Ok(id)
    }

    fn remove_mailbox(&mut self, mailbox: MailboxId) -> Result<()> {
        let removed = self.inboxes.borrow_mut().remove(&mailbox);
        let dropped = match removed {
            Some(_) => self.store.known_uids(mailbox)?,
            None => Vec::new(),
        };
        self.store.remove_mailbox(mailbox)?;
        if let Some(inbox) = removed {
            self.report_gone_from(inbox.account, mailbox, dropped);
        }
        Ok(())
    }

    fn known_uids(&self, mailbox: MailboxId) -> Result<Vec<Uid>> {
        self.store.known_uids(mailbox)
    }

    fn history_below(&self, mailbox: MailboxId) -> Result<Option<Uid>> {
        self.store.history_below(mailbox)
    }

    fn set_history_below(&mut self, mailbox: MailboxId, below: Option<Uid>) -> Result<()> {
        self.store.set_history_below(mailbox, below)
    }

    fn full_compare_owed(&self, mailbox: MailboxId) -> Result<bool> {
        self.store.full_compare_owed(mailbox)
    }

    fn set_full_compare_owed(&mut self, mailbox: MailboxId, owed: bool) -> Result<()> {
        self.store.set_full_compare_owed(mailbox, owed)
    }

    fn set_keywords_allowed(&mut self, mailbox: MailboxId, allowed: bool) -> Result<()> {
        self.store.set_keywords_allowed(mailbox, allowed)
    }

    fn add_messages(&mut self, mailbox: MailboxId, messages: &[MessageSummary]) -> Result<Vec<Uid>> {
        let moved = self.store.add_messages(mailbox, messages)?;
        let mut inboxes = self.inboxes.borrow_mut();
        let Some(inbox) = inboxes.get_mut(&mailbox) else {
            return Ok(moved);
        };
        let Some((_, uid_next)) = inbox.synced else {
            return Ok(moved);
        };
        let account = inbox.account;
        let new = messages
            .iter()
            .filter(|m| m.uid >= uid_next && !moved.contains(&m.uid));
        inbox.arrived.extend(new.map(|m| {
            let key = MailKey {
                account,
                mailbox,
                uid: m.uid,
            };
            NewMail::of(key, &m.envelope, m.flags.seen)
        }));
        Ok(moved)
    }

    fn update_flags(&mut self, mailbox: MailboxId, updates: &[FlagUpdate]) -> Result<Vec<Uid>> {
        let gone = self.store.update_flags(mailbox, updates)?;
        self.report_gone(mailbox, gone.iter().copied());
        Ok(gone)
    }

    fn remove_messages(&mut self, mailbox: MailboxId, uids: &[Uid]) -> Result<()> {
        self.store.remove_messages(mailbox, uids)?;
        self.report_gone(mailbox, uids.iter().copied());
        Ok(())
    }

    fn settle_moves(&mut self, mailbox: MailboxId) -> Result<()> {
        self.store.settle_moves(mailbox)
    }

    fn body(&self, message: MessageId) -> Result<Option<Vec<u8>>> {
        self.store.body(message)
    }

    fn copy_of(&self, message: MessageId) -> Result<Option<(MailboxId, Mailbox, Uid)>> {
        self.store.copy_of(message)
    }

    fn save_body(&mut self, message: MessageId, raw: &[u8]) -> Result<()> {
        self.store.save_body(message, raw)
    }

    fn source(&self, message: MessageId) -> Result<Option<Vec<u8>>> {
        self.store.source(message)
    }

    fn save_text_parts(&mut self, message: MessageId, readable: &[u8]) -> Result<()> {
        self.store.save_text_parts(message, readable)
    }

    fn bodies_wanted(&self, mailbox: MailboxId, now: SystemTime, limit: usize) -> Result<Vec<WantedBody>> {
        self.store.bodies_wanted(mailbox, now, limit)
    }

    fn body_failed(&mut self, message: MessageId, failures: u32, retry_at: SystemTime) -> Result<()> {
        self.store.body_failed(message, failures, retry_at)
    }

    fn next_action(&self, account: AccountId) -> Result<Option<crate::Queued>> {
        self.store.next_action(account)
    }

    fn claim(&mut self, id: u64) -> Result<bool> {
        self.store.claim(id)
    }

    fn dequeue(&mut self, id: u64) -> Result<()> {
        self.store.dequeue(id)
    }

    fn copied(&mut self, id: u64, copies: &Messages) -> Result<()> {
        self.store.copied(id, copies)
    }

    fn defer(&mut self, id: u64, deferrals: u32, retry_at: SystemTime) -> Result<()> {
        self.store.defer(id, deferrals, retry_at)
    }

    fn give_up(&mut self, id: u64, error: &Error) -> Result<()> {
        self.store.give_up(id, error)
    }

    fn draft_saved(
        &mut self,
        account: AccountId,
        id: u64,
        draft: u64,
        versions: &[SavedDraft],
    ) -> Result<Vec<SavedDraft>> {
        self.store.draft_saved(account, id, draft, versions)
    }

    fn cancel_draft(&mut self, account: AccountId, draft: u64) -> Result<Vec<SavedDraft>> {
        self.store.cancel_draft(account, draft)
    }

    fn forget_draft(&mut self, account: AccountId, draft: u64) -> Result<()> {
        self.store.forget_draft(account, draft)
    }

    fn cancelled_drafts(&self, account: AccountId) -> Result<Vec<u64>> {
        self.store.cancelled_drafts(account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeServer;
    use std::future::{pending, ready};

    use crate::{Envelope, Flags, ImapSession as _, Pacing, SyncEvent, sync_account, watch_inbox};

    const ADA: AccountId = AccountId(1);
    const BOB: AccountId = AccountId(2);
    const INBOX: MailboxId = MailboxId(10);

    fn key(account: AccountId, uid: u32) -> MailKey {
        MailKey {
            account,
            mailbox: INBOX,
            uid: Uid::new(uid).unwrap(),
        }
    }

    fn keys(account: AccountId, uids: impl IntoIterator<Item = u32>) -> Vec<MailKey> {
        uids.into_iter().map(|uid| key(account, uid)).collect()
    }

    fn mail(account: AccountId, uid: u32, from: &str, subject: &str) -> NewMail {
        NewMail {
            key: key(account, uid),
            from: Some(Address {
                name: None,
                email: from.into(),
            }),
            subject: Some(subject.into()),
            encrypted: false,
            seen: false,
        }
    }

    fn batch(account: AccountId, uids: std::ops::RangeInclusive<u32>) -> Vec<NewMail> {
        uids.map(|uid| mail(account, uid, "grace@example.org", "Hello"))
            .collect()
    }

    fn kinds(alerts: &[Alert]) -> Vec<AlertKind> {
        alerts.iter().map(|a| a.kind.clone()).collect()
    }

    impl LocalStore for Memory {
        fn mailboxes(&self, _: AccountId) -> Result<Vec<(MailboxId, Mailbox)>> {
            Ok(self
                .mailboxes
                .iter()
                .enumerate()
                .map(|(index, (mailbox, _))| (id(index), mailbox.clone()))
                .collect())
        }
        fn save_mailbox(&mut self, _: AccountId, mailbox: &Mailbox) -> Result<MailboxId> {
            let Some(index) = self.mailboxes.iter().position(|(m, _)| m.name == mailbox.name) else {
                self.mailboxes.push((mailbox.clone(), Vec::new()));
                return Ok(id(self.mailboxes.len() - 1));
            };
            let (stored, uids) = &mut self.mailboxes[index];
            if let Some(sync) = mailbox.sync {
                if stored.sync.is_some_and(|s| s.uid_validity != sync.uid_validity) {
                    uids.clear();
                }
                stored.sync = Some(sync);
            }
            Ok(id(index))
        }
        fn remove_mailbox(&mut self, mailbox: MailboxId) -> Result<()> {
            uids(self, mailbox).clear();
            Ok(())
        }
        fn known_uids(&self, mailbox: MailboxId) -> Result<Vec<Uid>> {
            Ok(self.mailboxes[(mailbox.0 - INBOX.0) as usize].1.clone())
        }
        fn history_below(&self, mailbox: MailboxId) -> Result<Option<Uid>> {
            Ok(self.history_below.get(&mailbox).copied())
        }
        fn set_history_below(&mut self, mailbox: MailboxId, below: Option<Uid>) -> Result<()> {
            match below {
                Some(below) => self.history_below.insert(mailbox, below),
                None => self.history_below.remove(&mailbox),
            };
            Ok(())
        }
        fn set_keywords_allowed(&mut self, _: MailboxId, _: bool) -> Result<()> {
            Ok(())
        }
        fn add_messages(&mut self, mailbox: MailboxId, messages: &[MessageSummary]) -> Result<Vec<Uid>> {
            let uids = uids(self, mailbox);
            uids.extend(messages.iter().map(|m| m.uid));
            uids.sort_unstable();
            Ok(Vec::new())
        }
        fn update_flags(&mut self, _: MailboxId, updates: &[FlagUpdate]) -> Result<Vec<Uid>> {
            let read = updates.iter().filter(|u| u.flags.seen || u.flags.deleted);
            Ok(read.map(|u| u.uid).collect())
        }
        fn remove_messages(&mut self, mailbox: MailboxId, gone: &[Uid]) -> Result<()> {
            uids(self, mailbox).retain(|uid| !gone.contains(uid));
            Ok(())
        }
        fn settle_moves(&mut self, _: MailboxId) -> Result<()> {
            Ok(())
        }
        fn body(&self, _: MessageId) -> Result<Option<Vec<u8>>> {
            Ok(None)
        }
        fn copy_of(&self, _: MessageId) -> Result<Option<(MailboxId, Mailbox, Uid)>> {
            Ok(None)
        }
        fn save_body(&mut self, _: MessageId, _: &[u8]) -> Result<()> {
            Ok(())
        }
        fn source(&self, _: MessageId) -> Result<Option<Vec<u8>>> {
            Ok(None)
        }
        fn save_text_parts(&mut self, _: MessageId, _: &[u8]) -> Result<()> {
            Ok(())
        }
        fn bodies_wanted(&self, _: MailboxId, _: SystemTime, _: usize) -> Result<Vec<WantedBody>> {
            Ok(Vec::new())
        }
        fn body_failed(&mut self, _: MessageId, _: u32, _: SystemTime) -> Result<()> {
            Ok(())
        }
        fn next_action(&self, _: AccountId) -> Result<Option<crate::Queued>> {
            Ok(None)
        }
        fn claim(&mut self, _: u64) -> Result<bool> {
            Ok(true)
        }
        fn dequeue(&mut self, _: u64) -> Result<()> {
            Ok(())
        }
        fn copied(&mut self, _: u64, _: &Messages) -> Result<()> {
            Ok(())
        }
        fn defer(&mut self, _: u64, _: u32, _: SystemTime) -> Result<()> {
            Ok(())
        }
        fn give_up(&mut self, _: u64, _: &Error) -> Result<()> {
            Ok(())
        }
        fn draft_saved(&mut self, _: AccountId, _: u64, _: u64, _: &[SavedDraft]) -> Result<Vec<SavedDraft>> {
            Ok(Vec::new())
        }
        fn cancel_draft(&mut self, _: AccountId, _: u64) -> Result<Vec<SavedDraft>> {
            Ok(Vec::new())
        }
        fn forget_draft(&mut self, _: AccountId, _: u64) -> Result<()> {
            Ok(())
        }
        fn cancelled_drafts(&self, _: AccountId) -> Result<Vec<u64>> {
            Ok(Vec::new())
        }
    }

    fn changes_after<R>(
        change: impl FnOnce(&mut InboxChanges<Memory, &mut dyn FnMut(InboxChange)>) -> R,
    ) -> Vec<InboxChange> {
        let mut changes = Vec::new();
        let mut record = |c| changes.push(c);
        let inbox_holding = |uids: Vec<Uid>| Memory {
            mailboxes: vec![(inbox(), uids)],
            ..Memory::default()
        };
        let three = (1..=3).filter_map(Uid::new).collect();
        let mut store = InboxChanges::new(inbox_holding(three), &mut record as &mut dyn FnMut(InboxChange));
        store.mailboxes(ADA).unwrap();
        change(&mut store);
        drop(store);
        changes
    }

    #[test]
    fn one_new_message_raises_one_alert_with_its_sender_and_subject() {
        let new = mail(ADA, 7, "grace@example.org", "Lunch?");
        let alerts = Notifier::default().arrived(std::slice::from_ref(&new), &[], &Settings::default());
        assert_eq!(
            kinds(&alerts),
            [AlertKind::Message {
                key: new.key,
                from: new.from,
                subject: Some("Lunch?".into()),
                encrypted: false,
            }]
        );
    }

    #[test]
    fn up_to_three_messages_raise_one_alert_each() {
        assert_eq!(
            Notifier::default()
                .arrived(&batch(ADA, 1..=3), &[], &Settings::default())
                .len(),
            3
        );
    }

    #[test]
    fn more_than_three_messages_raise_one_summary() {
        let alerts = Notifier::default().arrived(&batch(ADA, 1..=4), &[], &Settings::default());
        assert_eq!(
            kinds(&alerts),
            [AlertKind::Summary {
                mail: keys(ADA, [4, 3, 2, 1])
            }]
        );
    }

    #[test]
    fn summaries_count_each_account_apart() {
        let mut mail = batch(ADA, 1..=5);
        mail.extend(batch(BOB, 1..=2));
        assert_eq!(
            Notifier::default()
                .arrived(&mail, &[], &Settings::default())
                .len(),
            3
        );
    }

    #[test]
    fn mail_already_seen_raises_nothing() {
        let mut new = mail(ADA, 1, "grace@example.org", "Read on the phone");
        new.seen = true;
        assert_eq!(Notifier::default().arrived(&[new], &[], &Settings::default()), []);
    }

    #[test]
    fn mail_landing_in_the_mailbox_on_screen_raises_nothing() {
        assert_eq!(
            Notifier::default().arrived(&batch(ADA, 1..=2), &[INBOX], &Settings::default()),
            []
        );
    }

    #[test]
    fn mail_landing_in_any_of_the_mailboxes_listed_together_on_screen_raises_nothing() {
        let listed = [MailboxId(99), INBOX];
        assert_eq!(
            Notifier::default().arrived(&batch(ADA, 1..=2), &listed, &Settings::default()),
            []
        );
    }

    #[test]
    fn mail_landing_outside_the_mailbox_on_screen_notifies() {
        let alerts = Notifier::default().arrived(&batch(ADA, 1..=1), &[MailboxId(99)], &Settings::default());
        assert_eq!(alerts.len(), 1);
    }

    fn quiet() -> Notifier {
        Notifier {
            do_not_disturb: true,
            ..Notifier::default()
        }
    }

    #[test]
    fn do_not_disturb_raises_nothing() {
        assert_eq!(quiet().arrived(&batch(ADA, 1..=5), &[], &Settings::default()), []);
    }

    /// What turning do not disturb off raises.
    fn turned_off(notifier: &mut Notifier) -> Vec<Alert> {
        match notifier.set_quiet(false) {
            true => notifier.recovered(&Settings::default()),
            false => Vec::new(),
        }
    }

    #[test]
    fn turning_do_not_disturb_off_raises_one_summary_per_account_of_what_came_meanwhile() {
        let mut notifier = quiet();
        notifier.arrived(&batch(ADA, 1..=2), &[], &Settings::default());
        notifier.arrived(&batch(BOB, 7..=7), &[], &Settings::default());
        let summaries = [keys(ADA, [2, 1]), keys(BOB, [7])].map(|mail| AlertKind::Summary { mail });
        assert_eq!(kinds(&turned_off(&mut notifier)), summaries);
    }

    #[test]
    fn do_not_disturb_counts_no_mail_read_meanwhile_or_landing_on_screen() {
        let mut notifier = quiet();
        notifier.arrived(&batch(ADA, 1..=2), &[], &Settings::default());
        notifier.arrived(&batch(ADA, 3..=3), &[INBOX], &Settings::default());
        notifier.withdraw(&[key(ADA, 1)]);
        let mail = keys(ADA, [2]);
        assert_eq!(kinds(&turned_off(&mut notifier)), [AlertKind::Summary { mail }]);
    }

    #[test]
    fn do_not_disturb_counts_no_mail_of_a_removed_account() {
        let mut notifier = quiet();
        notifier.arrived(&batch(ADA, 1..=5), &[], &Settings::default());
        notifier.arrived(&batch(BOB, 1..=2), &[], &Settings::default());
        notifier.forget(ADA);
        let mail = keys(BOB, [2, 1]);
        assert_eq!(kinds(&turned_off(&mut notifier)), [AlertKind::Summary { mail }]);
    }

    #[test]
    fn do_not_disturb_turned_off_after_no_mail_raises_nothing() {
        let mut notifier = Notifier::default();
        let alert = notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default())[0].id;
        notifier.shown(alert);
        notifier.set_quiet(true);
        assert_eq!([(); 2].map(|()| turned_off(&mut notifier)), [vec![], vec![]]);
    }

    #[test]
    fn do_not_disturb_summarises_its_mail_only_once() {
        let mut notifier = quiet();
        notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default());
        let summary = turned_off(&mut notifier)[0].id;
        notifier.shown(summary);
        notifier.set_quiet(true);
        assert_eq!(turned_off(&mut notifier), []);
    }

    #[test]
    fn mail_notifies_only_once() {
        let mut notifier = Notifier::default();
        notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default());
        assert_eq!(
            notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default()),
            []
        );
    }

    #[test]
    fn mail_from_a_person_sounds_once_per_batch() {
        let alerts = Notifier::default().arrived(&batch(ADA, 1..=3), &[], &Settings::default());
        let sounds: Vec<bool> = alerts.iter().map(|a| a.sound).collect();
        assert_eq!(sounds, [true, false, false]);
    }

    #[test]
    fn mail_from_machines_is_silent() {
        let mail = [
            mail(ADA, 1, "no-reply@example.org", "Your receipt"),
            mail(ADA, 2, "notifications@github.com", "Build passed"),
            mail(ADA, 3, "MAILER-DAEMON@example.org", "Undelivered"),
        ];
        let alerts = Notifier::default().arrived(&mail, &[], &Settings::default());
        assert!(alerts.iter().all(|a| !a.sound));
    }

    #[test]
    fn an_encrypted_message_shows_its_sender_but_not_its_subject() {
        let new = mail(ADA, 1, "grace@example.org", "[...]");
        let alerts = Notifier::default().arrived(std::slice::from_ref(&new), &[], &Settings::default());
        assert_eq!(
            kinds(&alerts),
            [AlertKind::Message {
                key: new.key,
                from: new.from,
                subject: None,
                encrypted: true,
            }]
        );
    }

    #[test]
    fn reading_notified_mail_withdraws_its_alert() {
        let mut notifier = Notifier::default();
        let alerts = notifier.arrived(&batch(ADA, 1..=2), &[], &Settings::default());
        assert_eq!(notifier.withdraw(&[key(ADA, 2)]), [alerts[1].id]);
    }

    #[test]
    fn a_summary_is_withdrawn_once_all_its_mail_is_gone() {
        let mut notifier = Notifier::default();
        let summary = notifier.arrived(&batch(ADA, 1..=4), &[], &Settings::default())[0].id;
        let some_read = notifier.withdraw(&[key(ADA, 1), key(ADA, 2), key(ADA, 3)]);
        let all_read = notifier.withdraw(&[key(ADA, 4)]);
        assert_eq!((some_read, all_read), (vec![], vec![summary]));
    }

    #[test]
    fn an_alert_whose_mail_went_before_it_was_shown_is_unwanted() {
        let mut notifier = Notifier::default();
        let alert = notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default())[0].id;
        notifier.withdraw(&[key(ADA, 1)]);
        assert!(!notifier.shown(alert));
    }

    #[test]
    fn a_shown_alert_with_mail_left_is_wanted() {
        let mut notifier = Notifier::default();
        let alert = notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default())[0].id;
        assert!(notifier.shown(alert));
    }

    #[test]
    fn withdrawing_mail_that_never_notified_closes_nothing() {
        assert_eq!(Notifier::default().withdraw(&[key(ADA, 1)]), []);
    }

    fn restarted(notifier: &Notifier) -> (Notifier, Vec<Alert>) {
        let mut restarted = Notifier::load(&notifier.save());
        let recovered = restarted.recovered(&Settings::default());
        (restarted, recovered)
    }

    #[test]
    fn mail_shown_before_a_restart_does_not_notify_again() {
        let mut notifier = Notifier::default();
        for alert in notifier.arrived(&batch(ADA, 1..=2), &[], &Settings::default()) {
            notifier.shown(alert.id);
        }
        let (mut restarted, recovered) = restarted(&notifier);
        let again = restarted.arrived(&batch(ADA, 1..=2), &[], &Settings::default());
        assert_eq!((recovered, again), (vec![], vec![]));
    }

    #[test]
    fn mail_queued_but_never_shown_comes_back_as_a_summary_after_a_restart() {
        let mut notifier = Notifier::default();
        notifier.arrived(&batch(ADA, 1..=2), &[], &Settings::default());
        let (_, recovered) = restarted(&notifier);
        assert_eq!(
            kinds(&recovered),
            [AlertKind::Summary {
                mail: keys(ADA, [2, 1])
            }]
        );
    }

    #[test]
    fn a_recovered_summary_is_withdrawn_with_its_mail() {
        let mut notifier = Notifier::default();
        notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default());
        let (mut restarted, recovered) = restarted(&notifier);
        assert_eq!(restarted.withdraw(&[key(ADA, 1)]), [recovered[0].id]);
    }

    #[test]
    fn alerts_after_a_restart_get_new_ids() {
        let mut notifier = Notifier::default();
        let before = notifier.arrived(&batch(ADA, 1..=1), &[], &Settings::default())[0].id;
        notifier.shown(before);
        let (mut restarted, _) = restarted(&notifier);
        let after = restarted.arrived(&batch(ADA, 2..=2), &[], &Settings::default())[0].id;
        assert!(after > before);
    }

    #[test]
    fn do_not_disturb_survives_a_restart() {
        assert!(Notifier::load(&quiet().save()).quiet());
    }

    #[test]
    fn a_queue_in_an_unknown_format_loads_empty() {
        assert_eq!(Notifier::load("quiet 1\n"), Notifier::default());
    }

    #[test]
    fn the_queue_forgets_the_oldest_mail_past_its_cap() {
        let mut notifier = Notifier::default();
        for uid in 1..=MAX_QUEUED as u32 + 1 {
            notifier.arrived(&batch(ADA, uid..=uid), &[], &Settings::default());
        }
        assert_eq!(notifier.withdraw(&[key(ADA, 1)]), []);
    }

    #[test]
    fn do_not_disturb_keeps_its_count_over_a_restart() {
        let mut notifier = quiet();
        notifier.arrived(&batch(ADA, 1..=2), &[], &Settings::default());
        let (mut restarted, recovered) = restarted(&notifier);
        let mail = keys(ADA, [2, 1]);
        assert_eq!(
            (recovered, kinds(&turned_off(&mut restarted))),
            (vec![], vec![AlertKind::Summary { mail }])
        );
    }

    /// Mailboxes with their sync state and the UIDs stored in them.
    #[derive(Default)]
    struct Memory {
        mailboxes: Vec<(Mailbox, Vec<Uid>)>,
        history_below: HashMap<MailboxId, Uid>,
    }

    fn id(index: usize) -> MailboxId {
        MailboxId(INBOX.0 + index as u64)
    }

    fn uids(mailbox: &mut Memory, id: MailboxId) -> &mut Vec<Uid> {
        &mut mailbox.mailboxes[(id.0 - INBOX.0) as usize].1
    }

    fn inbox() -> Mailbox {
        Mailbox {
            name: "INBOX".into(),
            delimiter: Some('/'),
            role: Some(MailboxRole::Inbox),
            spare_role: None,
            sync: None,
        }
    }

    fn flags(seen: bool) -> Flags {
        Flags {
            seen,
            ..Flags::default()
        }
    }

    fn update(uid: u32, seen: bool) -> FlagUpdate {
        FlagUpdate {
            uid: Uid::new(uid).unwrap(),
            flags: flags(seen),
            modseq: None,
        }
    }

    const LUNCH: &[u8] = b"From: Grace <grace@example.org>\r\nSubject: Lunch?\r\n\r\nHi\r\n";

    /// Syncs `server` into `store` and returns what the Inbox reported.
    async fn sync(server: &FakeServer, store: &mut Memory) -> Vec<InboxChange> {
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        let mut changes = Vec::new();
        let mut inbox = InboxChanges::new(std::mem::take(store), |c| changes.push(c));
        sync_account(&mut imap, &mut inbox, ADA, drop).await.unwrap();
        *store = inbox.store;
        changes
    }

    fn arrived(changes: &[InboxChange]) -> Vec<Vec<Uid>> {
        changes
            .iter()
            .filter_map(|change| match change {
                InboxChange::Arrived(mail) => Some(mail.iter().map(|m| m.key.uid).collect()),
                InboxChange::Gone(_) => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn the_first_sync_reports_no_new_mail() {
        let server = FakeServer::new("ada", "secret");
        server.deliver("INBOX", LUNCH).unwrap();
        assert_eq!(sync(&server, &mut Memory::default()).await, []);
    }

    #[tokio::test]
    async fn new_inbox_mail_from_sync_is_reported() {
        let server = FakeServer::new("ada", "secret");
        let mut store = Memory::default();
        sync(&server, &mut store).await;
        server.deliver("INBOX", LUNCH).unwrap();
        let grace = Address {
            name: Some("Grace".into()),
            email: "grace@example.org".into(),
        };
        assert_eq!(
            sync(&server, &mut store).await,
            [InboxChange::Arrived(vec![NewMail {
                key: key(ADA, 1),
                from: Some(grace),
                subject: Some("Lunch?".into()),
                encrypted: false,
                seen: false,
            }])]
        );
    }

    #[tokio::test]
    async fn new_mail_fetched_in_several_chunks_is_reported_once() {
        let server = FakeServer::new("ada", "secret");
        let mut store = Memory::default();
        sync(&server, &mut store).await;
        for _ in 0..250 {
            server.deliver("INBOX", LUNCH).unwrap();
        }
        let changes = sync(&server, &mut store).await;
        let reported = arrived(&changes);
        assert_eq!(reported.iter().map(Vec::len).collect::<Vec<_>>(), [250]);
        let mut notifier = Notifier::default();
        let InboxChange::Arrived(mail) = &changes[0] else {
            unreachable!()
        };
        assert_eq!(
            kinds(&notifier.arrived(mail, &[], &Settings::default())),
            [AlertKind::Summary {
                mail: keys(ADA, (1..=250).rev())
            }]
        );
    }

    #[tokio::test]
    async fn a_new_uidvalidity_reports_no_new_mail_and_withdraws_the_old() {
        let server = FakeServer::new("ada", "secret");
        let mut store = Memory::default();
        sync(&server, &mut store).await;
        server.deliver("INBOX", LUNCH).unwrap();
        sync(&server, &mut store).await;
        server.deliver("INBOX", LUNCH).unwrap();
        server.change_uid_validity("INBOX").unwrap();
        assert_eq!(
            sync(&server, &mut store).await,
            [InboxChange::Gone(vec![key(ADA, 1)])]
        );
    }

    #[tokio::test]
    async fn inbox_history_never_notifies_while_mail_arriving_during_its_backfill_does() {
        let server = FakeServer::new("ada", "secret");
        for _ in 0..450 {
            server.deliver("INBOX", LUNCH).unwrap();
        }
        let mut attempts = 0;
        let connect = || {
            attempts += 1;
            let mut imap = server.session();
            async move {
                match attempts {
                    1 => imap.login("ada", "secret").await.map(|()| imap),
                    _ => Err(Error::Auth("stop the test".into())),
                }
            }
        };
        let on_event = |event: SyncEvent| match event {
            SyncEvent::HistoryProgress { stored: 200, .. } => {
                server.deliver("INBOX", LUNCH).unwrap();
            }
            SyncEvent::Watching => server.fail_next("idle", Error::Network("reset".into())),
            _ => {}
        };
        let mut changes = Vec::new();
        let mut inbox = InboxChanges::new(Memory::default(), |c| changes.push(c));
        watch_inbox(
            connect,
            |_| ready(()),
            pending,
            &mut Pacing::default(),
            &mut inbox,
            ADA,
            on_event,
        )
        .await;
        drop(inbox);
        assert_eq!(arrived(&changes), [vec![Uid::new(451).unwrap()]]);
    }

    #[tokio::test]
    async fn inbox_history_left_by_an_interrupted_first_sync_never_notifies() {
        let server = FakeServer::new("ada", "secret");
        for _ in 0..450 {
            server.deliver("INBOX", LUNCH).unwrap();
        }
        let mut imap = server.session();
        imap.login("ada", "secret").await.unwrap();
        let mut store = Memory::default();
        let interrupt = |_| server.fail_next("fetch_summaries", Error::Network("reset".into()));
        let interrupted = sync_account(&mut imap, &mut store, ADA, interrupt).await;
        assert!(interrupted.is_err());
        assert_eq!(sync(&server, &mut store).await, []);
    }

    #[test]
    fn removing_the_inbox_reports_its_mail_gone() {
        let changes = changes_after(|store| store.remove_mailbox(INBOX).unwrap());
        assert_eq!(
            changes,
            [InboxChange::Gone(vec![key(ADA, 1), key(ADA, 2), key(ADA, 3)])]
        );
    }

    #[test]
    fn mail_added_outside_the_inbox_is_not_reported() {
        let archive = Mailbox {
            name: "Archive".into(),
            role: Some(MailboxRole::Archive),
            spare_role: None,
            ..inbox()
        };
        let message = MessageSummary {
            uid: Uid::new(1).unwrap(),
            flags: flags(false),
            envelope: Envelope::default(),
            modseq: None,
        };
        let changes = changes_after(|store| {
            let archive = store.save_mailbox(ADA, &archive).unwrap();
            store.add_messages(archive, &[message]).unwrap();
        });
        assert_eq!(changes, []);
    }

    #[test]
    fn inbox_mail_read_elsewhere_is_reported_gone() {
        let changes = changes_after(|store| {
            store
                .update_flags(INBOX, &[update(1, true), update(2, false)])
                .unwrap();
        });
        assert_eq!(changes, [InboxChange::Gone(vec![key(ADA, 1)])]);
    }

    #[test]
    fn flag_changes_that_leave_mail_unread_report_nothing() {
        let changes = changes_after(|store| store.update_flags(INBOX, &[update(1, false)]).unwrap());
        assert_eq!(changes, []);
    }

    #[test]
    fn inbox_mail_moved_or_deleted_elsewhere_is_reported_gone() {
        let changes = changes_after(|store| store.remove_messages(INBOX, &[Uid::new(3).unwrap()]).unwrap());
        assert_eq!(changes, [InboxChange::Gone(vec![key(ADA, 3)])]);
    }
}
