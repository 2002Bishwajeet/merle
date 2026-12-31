//! Which notifications of new mail the app shows and takes away. The engine's [`Notifier`] decides, and
//! [`mail_service::notice`] words them. What it keeps is in a file beside the store, with [how far each Inbox was
//! heard](crate::heard), and names mail by number only. A notice is written down as shown right before the app gets
//! it, so that none is told twice, and mail that wasn't told of yet when the app was ended is news again.

use std::collections::HashSet;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use engine::{
    AccountId, Alert, AlertId, AlertKind, Category, FILING_WAIT, MailKey, NewMail, Notifier, NotifyMail,
    Settings, SyncEvent, Uid,
};
use jiff::tz::TimeZone;
use mail_service::{Report, notice};
use mail_store::{Key, Store};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, timeout_at};

use crate::heard::{HeardMail, Judged};
use crate::shared::Shared;
use crate::{MailError, MailStore};

const FILE: &str = "notifications";

/// A notification of new mail, for the app to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MailNotice {
    /// What it is taken away by.
    pub id: u64,
    pub account: u64,
    /// The email it is about. One of several emails opens the account's Inbox.
    pub opens: Option<NoticeEmail>,
    pub title: String,
    /// May be empty.
    pub body: String,
    pub sound: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoticeEmail {
    pub folder: u64,
    pub thread: u64,
    pub message: u64,
}

/// What to show and to take away now.
#[derive(Debug, Default)]
pub(crate) struct Told {
    pub(crate) raise: Vec<MailNotice>,
    pub(crate) withdraw: Vec<u64>,
}

/// The time zone called `name`; for one Merle doesn't know, the one the phone is set to, or UTC when that can't be
/// told either.
pub(crate) fn zone_called(name: &str) -> TimeZone {
    TimeZone::get(name)
        .or_else(|_| TimeZone::try_system())
        .unwrap_or(TimeZone::UTC)
}

pub(crate) struct Notices {
    file: PathBuf,
    state: Mutex<State>,
}

struct State {
    /// While the app is in front, nothing is told.
    in_front: bool,
    zone: TimeZone,
    /// As the file has it. `None` until it is read, and after a change that couldn't be written there.
    kept: Option<Kept>,
}

struct Kept {
    notifier: Notifier,
    heard: HeardMail,
}

impl Kept {
    fn save(&self) -> String {
        format!("{}{}", self.notifier.save(), self.heard.save())
    }

    fn load(text: &str) -> Self {
        Self {
            notifier: Notifier::load(text),
            heard: HeardMail::load(text),
        }
    }
}

#[uniffi::export]
impl MailStore {
    /// Says whether the app is in front, with the phone's time zone, such as "Europe/Paris": first when it opens the
    /// store and then each time that changes. In front nothing is raised, and the mail that is here then is never told
    /// of later. That holds for every store this process opens on the file; until it is said, none is in front, as
    /// for a check in the background. Gives the ids of the notices whose mail was read or has gone meanwhile, to
    /// take away.
    pub fn set_in_front(&self, in_front: bool, zone: &str) -> Result<Vec<u64>, MailError> {
        let (store, notices) = (self.lock(), &self.shared.notices);
        notices.move_to(zone_called(zone));
        // What is here when the app leaves counts as seen, so it is in front until that is written down.
        if in_front {
            notices.lock().in_front = true;
        }
        let told = notices.tell(&store, SystemTime::now(), None);
        notices.lock().in_front = in_front;
        Ok(told?.withdraw)
    }
}

/// What a sync has to tell the notices.
#[derive(Default)]
pub(crate) struct News<'a> {
    /// An account whose new mail to tell of, up to this email or all of it.
    pub(crate) arrived: Option<(AccountId, Option<Uid>)>,
    /// Mail that waited long enough to be filed: it counts as filed in Primary.
    pub(crate) overdue: &'a [MailKey],
    /// Also tell of the mail held in a quiet time that is over.
    pub(crate) held: bool,
}

impl Notices {
    pub(crate) fn beside(store: &Path) -> Self {
        let state = State {
            in_front: false,
            zone: TimeZone::UTC,
            kept: None,
        };
        Self {
            file: store.with_file_name(FILE),
            state: Mutex::new(state),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what is kept, and writes it down before the answer is given.
    fn change<T>(
        &self,
        change: impl FnOnce(&mut Kept, &State) -> Result<T, MailError>,
    ) -> Result<T, MailError> {
        let mut state = self.lock();
        let mut kept = match state.kept.take() {
            Some(kept) => kept,
            None => self.load()?,
        };
        let changed = change(&mut kept, &state)?;
        self.save(&kept)?;
        state.kept = Some(kept);
        Ok(changed)
    }

    /// The clock from now on is that of `zone`.
    pub(crate) fn move_to(&self, zone: TimeZone) {
        self.lock().zone = zone;
    }

    pub(crate) fn are_on(&self) -> Result<bool, MailError> {
        self.change(|kept, _| Ok(!kept.notifier.quiet()))
    }

    /// Turns notices on or off. The mail in `store` when they are turned on is never told of.
    pub(crate) fn turn(&self, on: bool, store: &Store) -> Result<(), MailError> {
        self.change(|Kept { notifier, heard }, _| {
            if !on {
                drop_untold(notifier);
            } else if notifier.quiet() {
                for account in store.accounts()? {
                    heard.hear_all(store, account.id)?;
                }
            }
            notifier.set_quiet(!on);
            Ok(())
        })
    }

    /// Forgets the mail of `account`; the ids of its notices.
    pub(crate) fn forget(&self, account: AccountId) -> Result<Vec<u64>, MailError> {
        self.change(|kept, _| {
            kept.heard.forget(account);
            Ok(ids(kept.notifier.forget(account)))
        })
    }

    /// The new mail of `account` still to be told of, oldest first: none while nothing is told.
    pub(crate) fn unheard(&self, store: &Store, account: AccountId) -> Result<Vec<NewMail>, MailError> {
        self.change(|kept, state| match state.in_front || kept.notifier.quiet() {
            true => Ok(Vec::new()),
            false => kept.heard.unheard(store, account),
        })
    }

    /// The mail of `account` that is to be told of once it is filed: what waits for that already, and that in `new`.
    pub(crate) fn unfiled(
        &self,
        store: &Store,
        account: AccountId,
        new: &[NewMail],
    ) -> Result<Vec<MailKey>, MailError> {
        let mut unfiled = self.waiting(account)?;
        if store.settings()?.notify_accounts.mail(account) == NotifyMail::Primary {
            unfiled.extend(new.iter().filter(|mail| !mail.seen).map(|mail| mail.key));
        }
        let mut waiting = Vec::new();
        for key in unfiled {
            if let Some(message) = store.message_at(key.mailbox, key.uid)?
                && store.filed_under(message.id)?.is_none()
            {
                waiting.push(key);
            }
        }
        Ok(waiting)
    }

    /// The mail of `account` that waits to be filed.
    fn waiting(&self, account: AccountId) -> Result<Vec<MailKey>, MailError> {
        self.change(|kept, _| {
            let mut waiting = kept.notifier.waiting();
            waiting.retain(|key| key.account == account);
            Ok(waiting)
        })
    }

    /// What to show and take away at `now`, after `news`; without any, only what to take away. While the app is in
    /// front or notices are off, all the mail in `store` counts as heard.
    pub(crate) fn tell(
        &self,
        store: &Store,
        now: SystemTime,
        news: Option<&News>,
    ) -> Result<Told, MailError> {
        self.change(|Kept { notifier, heard }, state| {
            let settings = store.settings()?;
            let is_silent = state.in_front || notifier.quiet();
            let mut gone = Vec::new();
            for account in store.accounts()? {
                if let Some(renumbered) = heard.follow(store, account.id)? {
                    gone.extend(
                        notifier
                            .mail()
                            .into_iter()
                            .filter(|key| key.mailbox == renumbered),
                    );
                }
                match news {
                    _ if !is_silent => {}
                    Some(_) => heard.hear_in_step(store, account.id)?,
                    None => heard.hear_all(store, account.id)?,
                }
            }
            gone.extend(no_longer_new(notifier, store, &settings)?);
            let withdrawn = notifier.withdraw(&gone);

            let mut alerts = Vec::new();
            if state.in_front {
                let waiting = notifier.waiting();
                notifier.withdraw(&waiting);
            } else if let Some(news) = news
                && !is_silent
            {
                notifier.follow_clock(now, &state.zone, &settings);
                if news.held {
                    alerts = notifier.recovered(&settings);
                }
                if let Some((account, up_to)) = news.arrived {
                    let mut mail = heard.unheard(store, account)?;
                    mail.retain(|mail| up_to.is_none_or(|up_to| mail.key.uid <= up_to));
                    if let Some(newest) = mail.last() {
                        heard.hear(account, newest.key.uid);
                    }
                    alerts.extend(notifier.arrived(&mail, &[], &settings));
                }
                let filed = filed(notifier, store, news.overdue)?;
                alerts.extend(notifier.filed(&filed, &[], &settings));
            }
            for alert in &alerts {
                notifier.shown(alert.id);
            }
            let raise = worded(alerts, store)?;
            Ok(Told {
                raise,
                withdraw: ids(withdrawn),
            })
        })
    }

    /// What the last change left. Off until it was turned on, also when the file can't be made sense of.
    fn load(&self) -> Result<Kept, MailError> {
        let kept = match std::fs::read_to_string(&self.file) {
            Ok(text) => Some(Kept::load(&text)).filter(|kept| kept.save() == text),
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => None,
            Err(error) => return Err(not_kept(&error)),
        };
        Ok(kept.unwrap_or_else(|| {
            let mut off = Kept::load("");
            off.notifier.set_quiet(true);
            off
        }))
    }

    fn save(&self, kept: &Kept) -> Result<(), MailError> {
        let text = kept.save();
        if std::fs::read_to_string(&self.file).is_ok_and(|kept| kept == text) {
            return Ok(());
        }
        let written = self.file.with_extension("new");
        let write = || {
            let mut file = std::fs::File::create(&written)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&written, &self.file)
        };
        write().map_err(|error| not_kept(&error))
    }
}

/// Names no path.
fn not_kept(error: &std::io::Error) -> MailError {
    MailError::Store {
        reason: format!("the notifications weren't kept ({})", error.kind()),
    }
}

fn ids(alerts: Vec<AlertId>) -> Vec<u64> {
    alerts.into_iter().map(|alert| alert.0).collect()
}

/// Drops the mail that is still to be told of.
fn drop_untold(notifier: &mut Notifier) {
    let untold = [notifier.unshown(), notifier.waiting()].concat();
    notifier.withdraw(&untold);
}

/// The mail `notifier` keeps that was read or has gone, and what is still to be told of that the user has since chosen
/// not to hear of.
fn no_longer_new(notifier: &Notifier, store: &Store, settings: &Settings) -> Result<Vec<MailKey>, MailError> {
    let unshown: HashSet<MailKey> = notifier.unshown().into_iter().collect();
    let mut gone = Vec::new();
    for key in notifier.mail() {
        let is_new = match store.message_at(key.mailbox, key.uid)? {
            Some(message) if !message.flags.seen => {
                !unshown.contains(&key)
                    || settings.notifies(key.account, store.category(message.id)?.unwrap_or_default())
            }
            _ => false,
        };
        if !is_new {
            gone.push(key);
        }
    }
    Ok(gone)
}

/// The mail waiting to be filed under a category, with the one it is under, of each account that has it all filed,
/// so that mail that came together is told of together. That among `overdue` waits for no other.
fn filed(
    notifier: &Notifier,
    store: &Store,
    overdue: &[MailKey],
) -> Result<Vec<(NewMail, Category)>, MailError> {
    let mut mail = Vec::new();
    let mut unfiled = HashSet::new();
    for key in notifier.waiting() {
        let Some(message) = store.message_at(key.mailbox, key.uid)? else {
            continue;
        };
        let is_overdue = overdue.contains(&key);
        let category = store.filed_under(message.id)?;
        match category.or(is_overdue.then_some(Category::Primary)) {
            Some(category) => {
                let mail_there = NewMail::of(key, &message.envelope, message.flags.seen);
                mail.push((mail_there, category, is_overdue));
            }
            None => {
                unfiled.insert(key.account);
            }
        }
    }
    mail.retain(|(mail, _, is_overdue)| *is_overdue || !unfiled.contains(&mail.key.account));
    Ok(mail
        .into_iter()
        .map(|(mail, category, _)| (mail, category))
        .collect())
}

fn worded(alerts: Vec<Alert>, store: &Store) -> Result<Vec<MailNotice>, MailError> {
    if alerts.is_empty() {
        return Ok(Vec::new());
    }
    let accounts = store.accounts()?;
    let accounts: Vec<_> = accounts.iter().collect();
    let mut notices = Vec::with_capacity(alerts.len());
    for alert in alerts {
        let (title, body) = notice::words(&alert, &accounts, Some(store));
        let mail = match &alert.kind {
            AlertKind::Message { key, .. } => std::slice::from_ref(key),
            AlertKind::Summary { mail } => mail,
        };
        let Some(first) = mail.first() else { continue };
        let opens = match mail {
            [only] => store.message_at(only.mailbox, only.uid)?,
            _ => None,
        };
        notices.push(MailNotice {
            id: alert.id.0,
            account: first.account.0,
            opens: opens.map(|message| NoticeEmail {
                folder: first.mailbox.0,
                thread: message.thread.0,
                message: message.id.0,
            }),
            title: title.to_string(),
            body: body.to_string(),
            sound: alert.sound,
        });
    }
    Ok(notices)
}

/// What is heard of a sync next.
pub(crate) enum Heard {
    Report(Report),
    /// These waited [`FILING_WAIT`] to be filed.
    Overdue(Vec<MailKey>),
}

/// Follows the running sync of one account for what the app is to be told of it.
pub(crate) struct Herald {
    shared: Arc<Shared>,
    account: AccountId,
    store: (PathBuf, Key),
    judged: Judged,
    /// The mail that waits to be filed, and until when.
    filing: Option<(Instant, Vec<MailKey>)>,
}

impl Herald {
    pub(crate) fn new(shared: Arc<Shared>, account: AccountId, store: (PathBuf, Key)) -> Self {
        Self {
            shared,
            account,
            store,
            judged: Judged::of(account),
            filing: None,
        }
    }

    /// `None` once the sync is over. Nothing is lost when this is dropped before it is ready.
    pub(crate) async fn next(&mut self, reports: &mut UnboundedReceiver<Report>) -> Option<Heard> {
        let Some((until, _)) = &self.filing else {
            return reports.recv().await.map(Heard::Report);
        };
        match timeout_at(*until, reports.recv()).await {
            Ok(report) => report.map(Heard::Report),
            Err(_) => {
                let (_, waited) = self.filing.take()?;
                Some(Heard::Overdue(waited))
            }
        }
    }

    /// What the app is to be told after `heard`: also of mail held in a quiet time that is over, and of what an
    /// earlier sync stored and didn't get to tell of.
    pub(crate) fn tell(&mut self, heard: &Heard) -> Result<Told, MailError> {
        let overdue: &[MailKey] = match heard {
            Heard::Report(
                report @ (Report::Inbox(_) | Report::Filtered | Report::Sync(_, SyncEvent::Watching)),
            ) => {
                self.judged.hear(report);
                &[]
            }
            Heard::Overdue(overdue) => overdue,
            Heard::Report(_) => return Ok(Told::default()),
        };
        let (mut store, notices) = (Store::open(&self.store.0, &self.store.1)?, &self.shared.notices);
        let new = notices.unheard(&store, self.account)?;
        let judged = self.judged.among(&mut store, &new)?.last();
        let news = News {
            arrived: judged.map(|newest| (self.account, Some(newest.key.uid))),
            overdue,
            held: true,
        };
        let told = notices.tell(&store, SystemTime::now(), Some(&news))?;
        let waiting = notices.waiting(self.account)?;
        self.filing = match self.filing.take() {
            _ if waiting.is_empty() => None,
            None => Some((Instant::now() + FILING_WAIT, waiting)),
            earlier => earlier,
        };
        Ok(told)
    }
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use engine::{FlagUpdate, Flags, InboxChange, JunkStore as _, MailboxId, NotifyShows};
    use jiff::Timestamp;

    use super::*;
    use crate::testing::{Received, empty_inbox};

    /// A Wednesday.
    const NOON: &str = "2026-12-30T12:00:00Z";

    fn at(time: &str) -> SystemTime {
        time.parse::<Timestamp>().unwrap().try_into().unwrap()
    }

    /// An empty Inbox with notifications on.
    fn listening() -> Received {
        let phone = empty_inbox();
        phone.store.set_notices_on(true).unwrap();
        phone
    }

    impl Received {
        fn tell(&self, time: &str, news: &News) -> Told {
            let store = self.store.lock();
            self.store
                .shared
                .notices
                .tell(&store, at(time), Some(news))
                .unwrap()
        }

        /// What a sync in the background leads to once the mail that came is judged.
        fn synced(&self, time: &str) -> Vec<MailNotice> {
            let news = News {
                arrived: Some((AccountId(self.account()), None)),
                ..News::default()
            };
            self.tell(time, &news).raise
        }

        /// What a check at `time` in which nothing came leads to.
        fn later(&self, time: &str) -> Vec<MailNotice> {
            let news = News {
                held: true,
                ..News::default()
            };
            self.tell(time, &news).raise
        }

        fn read(&self, mail: &NewMail) {
            let update = FlagUpdate {
                uid: mail.key.uid,
                flags: Flags {
                    seen: true,
                    ..Flags::default()
                },
                modseq: None,
            };
            let mut store = self.store.lock();
            store.update_flags(mail.key.mailbox, &[update]).unwrap();
        }

        fn file(&self, mail: &NewMail, category: Category) {
            let mut store = self.store.lock();
            let message = store.message_at(mail.key.mailbox, mail.key.uid).unwrap().unwrap();
            store.move_to_category(&[message.id], category).unwrap();
        }
    }

    fn said(notices: &[MailNotice]) -> Vec<(&str, &str)> {
        notices
            .iter()
            .map(|notice| (notice.title.as_str(), notice.body.as_str()))
            .collect()
    }

    #[test]
    fn nothing_is_told_until_notifications_are_on_and_what_came_before_never_is() {
        let phone = empty_inbox();
        assert!(!phone.store.notice_settings().unwrap().on);
        phone.arrive(1, "Before");
        assert_eq!(phone.synced(NOON), []);
        phone.arrive(2, "Not even heard of");
        phone.store.set_notices_on(true).unwrap();
        assert_eq!(phone.later(NOON), []);
        assert_eq!(phone.synced(NOON), []);
        phone.arrive(3, "After");
        let told = phone.synced(NOON);
        assert_eq!(said(&told), [("Inès Laurent", "After")]);

        phone.store.set_notices_on(false).unwrap();
        phone.arrive(4, "Off again");
        phone.store.set_notices_on(true).unwrap();
        assert_eq!(phone.synced(NOON), []);
    }

    #[test]
    fn mail_held_when_notifications_are_turned_off_is_dropped() {
        let phone = listening();
        phone.store.set_quiet_hours(true).unwrap();
        phone.arrive(1, "Held");
        phone.synced("2026-12-30T23:00:00Z");
        phone.store.set_notices_on(false).unwrap();
        phone.store.set_notices_on(true).unwrap();
        assert_eq!(phone.later("2026-12-31T08:00:00Z"), []);
    }

    #[test]
    fn a_notice_opens_its_email_and_is_told_once_also_after_a_restart() {
        let mut phone = listening();
        phone.arrive(1, "Keys to the flat");
        let told = phone.synced(NOON);
        assert_eq!(said(&told), [("Inès Laurent", "Keys to the flat")]);
        let opens = told[0].opens.clone().unwrap();
        assert_eq!((told[0].account, opens.folder), (phone.account(), phone.inbox));
        let conversation = phone.store.conversation(opens.folder, opens.thread).unwrap();
        assert_eq!(conversation.messages[0].id, opens.message);

        assert_eq!(phone.synced(NOON), []);
        assert_eq!(phone.later(NOON), []);
        phone.restart();
        assert!(phone.store.notice_settings().unwrap().on);
        assert_eq!(phone.synced(NOON), []);
        assert_eq!(phone.later(NOON), []);
    }

    #[test]
    fn nothing_is_told_in_front_nor_later_of_what_came_then() {
        let phone = listening();
        let account = phone.account();
        phone.store.set_notice_mail(account, NotifyMail::Primary).unwrap();
        let waits = phone.arrive(1, "Waits to be filed");
        assert_eq!(phone.synced(NOON), []);
        phone.store.set_in_front(true, "UTC").unwrap();
        phone.file(&waits, Category::Primary);
        assert_eq!(phone.later(NOON), []);
        phone.store.set_notice_mail(account, NotifyMail::All).unwrap();
        phone.arrive(2, "Seen as it came");
        assert_eq!(phone.synced(NOON), []);
        phone.arrive(3, "Here as the app leaves");

        phone.store.set_in_front(false, "UTC").unwrap();
        assert_eq!(phone.synced(NOON), []);
        phone.arrive(4, "In the background");
        // Said again, as a check that opens the store does, it changes nothing.
        phone.store.set_in_front(false, "UTC").unwrap();
        let told = phone.synced(NOON);
        assert_eq!(said(&told), [("Inès Laurent", "In the background")]);
    }

    #[test]
    fn quiet_hours_hold_mail_for_one_summary_of_what_is_still_unread() {
        let mut phone = listening();
        phone.store.set_quiet_hours(true).unwrap();
        // 22:00 to 08:00 in Paris is an hour earlier here.
        phone.store.shared.notices.move_to(zone_called("Europe/Paris"));
        let night = [1, 2, 3].map(|uid| phone.arrive(uid, "In the night"));
        assert_eq!(phone.synced("2026-12-30T21:00:00Z"), []);
        phone.read(&night[0]);
        phone.restart();
        phone.store.shared.notices.move_to(zone_called("Europe/Paris"));
        assert_eq!(phone.later("2026-12-31T06:59:00Z"), []);
        let told = phone.later("2026-12-31T07:00:00Z");
        assert_eq!(
            said(&told),
            [("2 new messages in bea@example.org", "Inès Laurent")]
        );
        assert_eq!(told[0].opens, None);
        assert_eq!(phone.later("2026-12-31T07:01:00Z"), []);
    }

    #[test]
    fn mail_held_of_an_account_since_silenced_is_not_told() {
        let phone = listening();
        phone.store.set_quiet_hours(true).unwrap();
        phone.arrive(1, "Held");
        phone.synced("2026-12-30T23:00:00Z");
        phone
            .store
            .set_notice_mail(phone.account(), NotifyMail::Nothing)
            .unwrap();
        assert_eq!(phone.later("2026-12-31T08:00:00Z"), []);
    }

    #[test]
    fn mail_for_primary_only_is_told_once_it_is_filed_there_or_waited_long_enough() {
        let phone = listening();
        phone
            .store
            .set_notice_mail(phone.account(), NotifyMail::Primary)
            .unwrap();
        let [letter, offer] = [phone.arrive(1, "A letter"), phone.arrive(2, "An offer")];
        assert_eq!(phone.synced(NOON), []);
        phone.file(&letter, Category::Primary);
        assert_eq!(phone.later(NOON), [], "it waits for what came with it");
        phone.file(&offer, Category::Promotions);
        assert_eq!(said(&phone.later(NOON)), [("Inès Laurent", "A letter")]);

        let unfiled = phone.arrive(3, "Not filed");
        assert_eq!(phone.synced(NOON), []);
        let news = News {
            overdue: &[unfiled.key],
            ..News::default()
        };
        assert_eq!(
            said(&phone.tell(NOON, &news).raise),
            [("Inès Laurent", "Not filed")]
        );
    }

    #[test]
    fn the_notice_of_mail_read_in_the_app_or_gone_is_taken_away() {
        let phone = listening();
        let [read, gone, _] = [1, 2, 3].map(|uid| phone.arrive(uid, "Hello"));
        let ids: Vec<u64> = phone.synced(NOON).iter().map(|notice| notice.id).collect();
        phone.read(&read);
        assert_eq!(phone.store.set_in_front(true, "UTC").unwrap(), [ids[0]]);
        phone
            .store
            .lock()
            .remove_messages(MailboxId(phone.inbox), &[gone.key.uid])
            .unwrap();
        assert_eq!(phone.store.set_in_front(false, "UTC").unwrap(), [ids[1]]);
        phone.number_anew();
        // It holds as many as before, and none of them is new.
        phone.arrive(3, "Hello");
        let told = phone.tell(NOON, &News::default());
        assert_eq!((said(&told.raise), told.withdraw), (Vec::new(), vec![ids[2]]));
        assert_eq!(phone.synced(NOON), []);
    }

    #[test]
    fn a_notice_shows_only_what_the_user_chose() {
        let phone = listening();
        for (uid, shows, says) in [
            (1, NotifyShows::SenderOnly, ("Inès Laurent", "")),
            (2, NotifyShows::OnlyThatMailCame, ("New mail", "")),
        ] {
            phone.store.set_notice_shows(shows).unwrap();
            phone.arrive(uid, "Secret");
            let told = phone.synced(NOON);
            assert_eq!(said(&told), [says]);
        }
    }

    #[test]
    fn what_is_kept_names_no_one_and_when_it_makes_no_sense_nothing_is_told() {
        let mut phone = listening();
        phone.arrive(1, "Keys to the flat");
        phone.synced(NOON);
        let file = phone.directory.path().join(FILE);
        let kept = std::fs::read_to_string(&file).unwrap();
        for word in ["Inès", "example.org", "Keys"] {
            assert!(!kept.contains(word), "{kept}");
        }
        for nonsense in ["", "quiet 0", &kept[..kept.len() - 3]] {
            std::fs::write(&file, nonsense).unwrap();
            phone.restart();
            assert!(!phone.store.notice_settings().unwrap().on, "{nonsense:?}");
        }
    }

    #[test]
    fn a_notice_that_cannot_be_written_down_is_not_told() {
        let phone = listening();
        phone.arrive(1, "Hello");
        // What is written goes here first.
        let blocked = phone.directory.path().join(FILE).with_extension("new");
        std::fs::create_dir(&blocked).unwrap();
        let news = News {
            arrived: Some((AccountId(phone.account()), None)),
            ..News::default()
        };
        let told = {
            let store = phone.store.lock();
            phone.store.shared.notices.tell(&store, at(NOON), Some(&news))
        };
        let words = told.unwrap_err().to_string();
        assert!(
            !words.contains(&*phone.directory.path().to_string_lossy()),
            "{words}"
        );
        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(said(&phone.synced(NOON)), [("Inès Laurent", "Hello")]);
    }

    #[test]
    fn two_stores_on_one_file_tell_as_one() {
        let phone = listening();
        let beside = phone.beside();
        phone.arrive(1, "First");
        let first = phone.synced(NOON);
        // The other one writes what is kept, and what was told is still known.
        beside.set_in_front(true, "UTC").unwrap();
        phone.arrive(2, "In front");
        assert_eq!(phone.synced(NOON), []);
        beside.set_in_front(false, "UTC").unwrap();
        phone.arrive(3, "Second");
        let second = phone.synced(NOON);
        assert_eq!(said(&second), [("Inès Laurent", "Second")]);
        assert_ne!(first[0].id, second[0].id);
        let ids = vec![first[0].id, second[0].id];
        assert_eq!(beside.remove_account(phone.account()).unwrap(), ids);
    }

    #[test]
    fn a_running_sync_tells_what_is_judged_and_what_an_earlier_one_left() {
        let phone = listening();
        let account = AccountId(phone.account());
        let shared = phone.store.shared.clone();
        let mut herald = Herald::new(shared, account, phone.store.place.clone());
        let mut hear = |report| said(&herald.tell(&Heard::Report(report)).unwrap().raise).len();
        phone.arrive(1, "Left");
        assert_eq!(hear(Report::Sync(account, SyncEvent::Watching)), 0);
        phone.judge();
        let late = phone.arrive(2, "Came");
        assert_eq!(hear(Report::Filtered), 1);
        let arrived = InboxChange::Arrived(vec![late]);
        assert_eq!(hear(Report::Inbox(arrived)), 1);
        assert_eq!(hear(Report::Filtered), 0);
    }

    #[test]
    fn mail_the_junk_filter_has_yet_to_judge_waits_for_it_though_the_rules_are_done() {
        let phone = listening();
        let account = AccountId(phone.account());
        let trusts = |settings: &mut Settings| settings.junk.trust_server(account, true);
        phone.store.lock().change_settings(trusts).unwrap();
        let shared = phone.store.shared.clone();
        let mut herald = Herald::new(shared, account, phone.store.place.clone());
        let mut raised = || herald.tell(&Heard::Report(Report::Filtered)).unwrap().raise.len();
        phone.arrive(1, "Perhaps junk");
        phone.judge();
        assert_eq!(raised(), 0);
        let mut store = phone.store.lock();
        let due = store.junk_wanted(account).unwrap();
        store.keep_in_inbox(due[0]).unwrap();
        drop(store);
        assert_eq!(raised(), 1);
    }

    #[test]
    fn a_zone_merle_does_not_know_is_the_one_the_phone_is_set_to() {
        assert_eq!(zone_called("Europe/Paris").iana_name(), Some("Europe/Paris"));
        let phones = TimeZone::try_system().unwrap_or(TimeZone::UTC);
        assert_eq!(zone_called("Mars/Olympus_Mons"), phones);
    }
}
