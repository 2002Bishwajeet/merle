//! One look for new mail while the app is in the background, within the time the system gives it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use engine::{Account, AccountId, InboxChange, MailKey, MailboxRole, NewMail, SyncEvent, SyncState, Uid};
use mail_service::Report;
use mail_store::{Key, Store};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, timeout_at};

use crate::notices::{Heard, Herald, News, Notices, Told, zone_called};
use crate::session::after_sending;
use crate::sync::{Busy, QUIET, failure};
use crate::{MailError, MailStore, Notice, SyncNews};

/// What a check in the background has to tell.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct Checked {
    /// Notifications to show: of the mail that came in the check, and one for each account of the mail that quiet
    /// hours held, once they are over.
    pub raise: Vec<Notice>,
    /// The ids of notices whose mail was read or has gone since.
    pub withdraw: Vec<u64>,
    /// What became of messages that were due to be sent: `Sent`, `Queued` or `NotSent`.
    pub sending: Vec<SyncNews>,
}

#[uniffi::export]
impl MailStore {
    /// Brings `account` in step with its server once, as [`MailStore::sync`] does, within `seconds`: what it didn't
    /// get to is for the next check. Quiet hours are by the clock of `zone`. The app shows every notice it
    /// gets, as none is given twice. It fails only when there is nothing to tell. `password` is what the app has kept,
    /// if it still does.
    pub fn check_mail(
        &self,
        account: u64,
        password: Option<String>,
        seconds: u32,
        zone: &str,
    ) -> Result<Checked, MailError> {
        let ends = Instant::now() + Duration::from_secs(seconds.into());
        self.notices.move_to(zone_called(zone));
        let busy = Busy::with(&self.syncing, AccountId(account));
        let (account, login) = self.login(AccountId(account), password)?;
        self.wake_snoozed()?;
        let mut check = Check::new(self, account)?;
        let (runtime, worker, mut reports) = self.work(&check.account, login);
        let ended = runtime.block_on(async {
            let ended = check.follow(&mut reports, ends).await;
            worker.stop().await;
            ended
        });
        // A name being looked up isn't waited for.
        runtime.shutdown_background();
        drop(busy);
        check.answer(ended)
    }
}

struct Check {
    account: Account,
    place: (PathBuf, Key),
    store: Store,
    notices: Arc<Notices>,
    herald: Herald,
    queued: Arc<Mutex<HashSet<u64>>>,
    /// How far the Inbox was in step before, and its newest mail then: a sync that was cut short stores mail
    /// without noting how far it got.
    before: Option<(SyncState, Option<Uid>)>,
    /// The new mail the junk filter and the rules are done with.
    judged: HashSet<Uid>,
    checked: Checked,
}

impl Check {
    fn new(mail: &MailStore, account: Account) -> Result<Self, MailError> {
        let (place, notices) = (mail.place.clone(), mail.notices.clone());
        let mut check = Self {
            store: Store::open(&place.0, &place.1)?,
            herald: Herald::new(notices.clone(), account.id, place.clone()),
            account,
            place,
            notices,
            queued: mail.queued.clone(),
            before: None,
            judged: HashSet::new(),
            checked: Checked::default(),
        };
        if let Some((inbox, state)) = check.inbox()? {
            check.before = Some((state, check.store.uids(inbox)?.last().copied()));
        }
        Ok(check)
    }

    /// Hears the sync out until nothing is left to come of it, or until `ends`.
    async fn follow(
        &mut self,
        reports: &mut UnboundedReceiver<Report>,
        ends: Instant,
    ) -> Result<(), MailError> {
        let (mut in_step, mut delivering) = (false, false);
        loop {
            let is_done =
                in_step && !delivering && !self.herald.waits_for_filing() && self.unjudged()?.is_empty();
            let until = match is_done {
                true => ends.min(Instant::now() + QUIET),
                false => ends,
            };
            let Ok(Some(heard)) = timeout_at(until, self.herald.next(reports)).await else {
                return Ok(());
            };
            if let Heard::Report(report) = &heard {
                if let Some(error) = failure(report, &self.account) {
                    return Err(error);
                }
                in_step |= matches!(report, Report::Sync(_, SyncEvent::Watching));
                delivering = match report {
                    Report::Delivering => true,
                    Report::Sending(..) => false,
                    _ => delivering,
                };
                if let Report::Inbox(InboxChange::Arrived(mail)) = report {
                    self.judged.extend(mail.iter().map(|mail| mail.key.uid));
                }
            }
            let told = self.herald.tell(&heard, false)?;
            self.add(told);
            if let Heard::Report(Report::Sending(_, drafts)) = heard {
                let news = after_sending(drafts, &self.account, &self.place, &self.queued);
                self.checked.sending.extend(news);
            }
        }
    }

    /// The new mail that the junk filter and the rules aren't done with: it is told of after that.
    fn unjudged(&self) -> Result<Vec<NewMail>, MailError> {
        let Some(((before, newest), (inbox, now))) = self.before.as_ref().zip(self.inbox()?) else {
            return Ok(Vec::new());
        };
        // The whole Inbox comes again after its messages were numbered anew, and none of it is new.
        if before.uid_validity != now.uid_validity {
            return Ok(Vec::new());
        }
        let mut unjudged = Vec::new();
        for uid in self.store.uids(inbox)? {
            if uid < before.uid_next || Some(uid) <= *newest || self.judged.contains(&uid) {
                continue;
            }
            if let Some(message) = self.store.message_at(inbox, uid)? {
                let key = MailKey {
                    account: self.account.id,
                    mailbox: inbox,
                    uid,
                };
                unjudged.push(NewMail::of(key, &message.envelope, message.flags.seen));
            }
        }
        Ok(unjudged)
    }

    fn inbox(&self) -> Result<Option<(engine::MailboxId, SyncState)>, MailError> {
        let mut mailboxes = self.store.mailboxes(self.account.id)?.into_iter();
        let inbox = mailboxes.find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox));
        Ok(inbox.and_then(|(id, mailbox)| Some((id, mailbox.sync?))))
    }

    fn add(&mut self, told: Told) {
        self.checked.raise.extend(told.raise);
        self.checked.withdraw.extend(told.withdraw);
    }

    /// Everything to tell once the sync `ended`, with the mail held in a quiet time that is over: only now, as some of
    /// it may have been read on another device. New mail that wasn't judged in time is told of too, as no later
    /// check finds it new. If it turns out to be junk, its notice is taken away.
    fn answer(mut self, ended: Result<(), MailError>) -> Result<Checked, MailError> {
        let told = self.unjudged().and_then(|mail| {
            let rest = News {
                change: Some(&InboxChange::Arrived(mail)),
                held: true,
                ..News::default()
            };
            self.notices.tell(&self.store, SystemTime::now(), Some(&rest))
        });
        let ended = told.map(|told| self.add(told)).and(ended);
        let Checked { raise, withdraw, .. } = &mut self.checked;
        raise.retain(|notice| !withdraw.contains(&notice.id));
        match ended {
            Err(error) if self.checked == Checked::default() => Err(error),
            _ => Ok(self.checked),
        }
    }
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use engine::{Category, Error, Mailbox, MailboxId, NotifyMail, Settings};
    use mail_service::{Sending, runtime};
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

    use super::*;
    use crate::testing::{Received, empty_inbox};

    const LIMIT: Duration = Duration::from_secs(20);

    /// An empty Inbox, in step with its server up to `uid_next`, with notifications on.
    fn in_step(uid_next: u32) -> Received {
        let phone = empty_inbox();
        phone.store.set_notices_on(true).unwrap();
        reach(&phone, uid_next);
        phone
    }

    /// The Inbox gets in step with its server up to `uid_next`.
    fn reach(phone: &Received, uid_next: u32) {
        let account = AccountId(phone.account());
        let mut store = phone.store.lock();
        let mut mailboxes = store.mailboxes(account).unwrap().into_iter();
        let (_, inbox) = mailboxes.find(|(id, _)| id.0 == phone.inbox).unwrap();
        let sync = inbox.sync.map(|sync| SyncState {
            uid_next: Uid::new(uid_next).unwrap(),
            ..sync
        });
        store.save_mailbox(account, &Mailbox { sync, ..inbox }).unwrap();
    }

    /// Checks `phone` for new mail within `limit`, with `sync` in the place of a server's sync, and says how long it
    /// took.
    fn check(
        phone: &Received,
        limit: Duration,
        sync: impl FnOnce(UnboundedSender<Report>) + Send,
    ) -> (Result<Checked, MailError>, Duration) {
        let account = phone.store.account(AccountId(phone.account())).unwrap();
        let mut check = Check::new(&phone.store, account).unwrap();
        let (sender, mut reports) = unbounded_channel();
        let started = Instant::now();
        let (ended, took) = std::thread::scope(|threads| {
            threads.spawn(|| sync(sender));
            let ended = runtime().block_on(check.follow(&mut reports, started + limit));
            (ended, started.elapsed())
        });
        (check.answer(ended), took)
    }

    fn arrived(mail: Vec<NewMail>) -> Report {
        Report::Inbox(InboxChange::Arrived(mail))
    }

    fn watching(phone: &Received) -> Report {
        Report::Sync(AccountId(phone.account()), SyncEvent::Watching)
    }

    fn titles(checked: &Checked) -> Vec<&str> {
        checked.raise.iter().map(|notice| notice.title.as_str()).collect()
    }

    #[test]
    fn a_check_waits_for_the_junk_filter_and_tells_what_came_once() {
        let phone = in_step(1);
        let (checked, _) = check(&phone, LIMIT, |reports| {
            let mail = phone.arrive(1, "Hello");
            reach(&phone, 2);
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
            reports.send(arrived(vec![mail])).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(titles(&checked.unwrap()), ["Inès Laurent"]);
        let (again, _) = check(&phone, LIMIT, |reports| {
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(again.unwrap(), Checked::default());
    }

    #[test]
    fn a_notice_taken_away_does_not_take_a_new_one_with_it() {
        let phone = in_step(1);
        let arrives = |uid: u32, reports: &UnboundedSender<Report>| {
            let mail = phone.arrive(uid, "Hello");
            reach(&phone, uid + 1);
            reports.send(arrived(vec![mail.clone()])).unwrap();
            mail.key
        };
        let mut key = None;
        let (first, _) = check(&phone, QUIET, |reports| {
            key = Some(arrives(1, &reports));
        });
        let first = first.unwrap().raise[0].id;
        let (second, _) = check(&phone, QUIET, |reports| {
            let gone = InboxChange::Gone(key.into_iter().collect());
            reports.send(Report::Inbox(gone)).unwrap();
            arrives(2, &reports);
        });
        let second = second.unwrap();
        assert_eq!(second.withdraw, [first]);
        assert_eq!(titles(&second), ["Inès Laurent"]);
    }

    #[test]
    fn mail_that_waits_to_be_filed_is_told_in_the_same_check() {
        let phone = in_step(1);
        phone
            .store
            .set_notice_mail(phone.account(), NotifyMail::Primary)
            .unwrap();
        let (checked, took) = check(&phone, LIMIT, |reports| {
            let mail = phone.arrive(1, "Hello");
            reach(&phone, 2);
            reports.send(arrived(vec![mail.clone()])).unwrap();
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
            {
                let mut store = phone.store.lock();
                let message = store.message_at(MailboxId(phone.inbox), mail.key.uid).unwrap();
                store
                    .move_to_category(&[message.unwrap().id], Category::Primary)
                    .unwrap();
            }
            reports.send(Report::Filtered).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(titles(&checked.unwrap()), ["Inès Laurent"]);
        assert!(took < engine::FILING_WAIT, "{took:?}");
    }

    #[test]
    fn a_check_ends_in_time_and_mail_still_to_be_filed_is_told_by_the_next() {
        let phone = in_step(1);
        phone
            .store
            .set_notice_mail(phone.account(), NotifyMail::Primary)
            .unwrap();
        let mail = phone.arrive(1, "Hello");
        reach(&phone, 2);
        let (checked, took) = check(&phone, QUIET, |reports| {
            reports.send(arrived(vec![mail.clone()])).unwrap();
            reports.send(watching(&phone)).unwrap();
            // The server goes on for longer than the check may.
            std::thread::sleep(QUIET * 3);
        });
        assert_eq!(checked.unwrap(), Checked::default());
        assert!(took >= QUIET && took < QUIET * 2, "{took:?}");
        let mut store = phone.store.lock();
        let message = store.message_at(MailboxId(phone.inbox), mail.key.uid).unwrap();
        store
            .move_to_category(&[message.unwrap().id], Category::Primary)
            .unwrap();
        drop(store);
        let (next, _) = check(&phone, LIMIT, |reports| {
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(titles(&next.unwrap()), ["Inès Laurent"]);
    }

    #[test]
    fn mail_the_junk_filter_had_no_time_for_is_told_and_only_once() {
        let phone = in_step(1);
        let (cut_short, _) = check(&phone, QUIET, |reports| {
            phone.arrive(1, "Hello");
            reach(&phone, 2);
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(titles(&cut_short.unwrap()), ["Inès Laurent"]);
        let (next, _) = check(&phone, LIMIT, |reports| {
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(next.unwrap(), Checked::default());
    }

    #[test]
    fn mail_that_was_here_before_the_check_is_no_news_and_not_waited_for() {
        let phone = in_step(1);
        // The app was closed between storing it and noting how far the Inbox is in step.
        phone.arrive(1, "Seen in the app");
        let (checked, took) = check(&phone, LIMIT, |reports| {
            reach(&phone, 2);
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 3);
        });
        assert_eq!(checked.unwrap(), Checked::default());
        assert!(took < QUIET * 2, "{took:?}");
    }

    #[test]
    fn mail_held_in_quiet_hours_is_told_even_when_the_server_cannot_be_reached() {
        let phone = in_step(1);
        let all_day = |on: bool| {
            let quiet = |settings: &mut Settings| {
                (settings.quiet_hours, settings.quiet_from) = (on, settings.quiet_to);
            };
            phone.store.lock().change_settings(quiet).unwrap();
        };
        let away = |reports: UnboundedSender<Report>| {
            let lost = SyncEvent::Retrying {
                after: QUIET,
                error: Error::Protocol("gone".into()),
            };
            reports
                .send(Report::Sync(AccountId(phone.account()), lost))
                .unwrap();
        };
        all_day(true);
        let mail = phone.arrive(1, "Hello");
        reach(&phone, 2);
        let (quiet, _) = check(&phone, LIMIT, |reports| {
            reports.send(arrived(vec![mail])).unwrap();
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(quiet.unwrap(), Checked::default());
        all_day(false);
        let (told, _) = check(&phone, LIMIT, away);
        assert_eq!(titles(&told.unwrap()), ["1 new message in bea@example.org"]);
        let (nothing, _) = check(&phone, LIMIT, away);
        assert!(matches!(nothing, Err(MailError::Server { .. })), "{nothing:?}");
    }

    #[test]
    fn nothing_is_told_by_a_check_while_the_app_is_in_front() {
        let phone = in_step(1);
        phone.store.set_in_front(true, "UTC").unwrap();
        let mail = phone.arrive(1, "Hello");
        reach(&phone, 2);
        let (checked, _) = check(&phone, LIMIT, |reports| {
            reports.send(arrived(vec![mail])).unwrap();
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 2);
        });
        assert_eq!(checked.unwrap(), Checked::default());
    }

    #[test]
    fn a_message_on_its_way_out_is_waited_for() {
        let phone = in_step(1);
        let (checked, _) = check(&phone, LIMIT, |reports| {
            reports.send(watching(&phone)).unwrap();
            reports.send(Report::Delivering).unwrap();
            std::thread::sleep(QUIET * 2);
            let sent = vec![(7, Sending::Sent)];
            reports
                .send(Report::Sending(AccountId(phone.account()), sent))
                .unwrap();
        });
        assert_eq!(checked.unwrap().sending, [SyncNews::Sent { draft: 7 }]);
    }

    #[test]
    fn a_check_without_a_password_says_so() {
        let phone = in_step(1);
        let checked = phone.store.check_mail(phone.account(), None, 20, "UTC");
        assert!(
            matches!(checked, Err(MailError::NoPassword { .. })),
            "{checked:?}"
        );
    }
}
