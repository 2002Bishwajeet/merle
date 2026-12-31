//! One look for new mail while the app is in the background, within the time the system gives it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use engine::{Account, AccountId, FILING_WAIT, MailKey, SyncEvent};
use mail_service::Report;
use mail_store::{Key, Store};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, timeout_at};

use crate::heard::Judged;
use crate::notices::{News, zone_called};
use crate::session::after_sending;
use crate::shared::Shared;
use crate::sync::{Busy, QUIET, failure};
use crate::{MailError, MailNotice, MailStore, SyncNews};

/// What a check in the background has to tell.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct Checked {
    /// Notifications to show: of the mail that came, and one for each account of the mail that quiet hours held, once
    /// they are over.
    pub raise: Vec<MailNotice>,
    /// The ids of notices whose mail was read or has gone since.
    pub withdraw: Vec<u64>,
    /// What became of messages that were due to be sent: `Sent`, `Queued` or `NotSent`.
    pub sending: Vec<SyncNews>,
}

#[uniffi::export]
impl MailStore {
    /// Brings `account` in step with its server once, as [`MailStore::sync`] does, within `seconds`: what it didn't
    /// get to is for the next check, as is all of it when the system ends the app before this returns. Quiet hours
    /// are by the clock of `zone`. The app shows every notice it gets, as none is given twice. It fails only when
    /// there is nothing to tell. `password` is what the app has kept, if it still does.
    ///
    /// Beside a [running sync](MailStore::start_sync) of `account`, which tells of the new mail itself, it returns
    /// at once with the rest. An app that the system suspends in the background stops its syncs first.
    pub fn check_mail(
        &self,
        account: u64,
        password: Option<String>,
        seconds: u32,
        zone: &str,
    ) -> Result<Checked, MailError> {
        let ends = Instant::now() + Duration::from_secs(seconds.into());
        let (id, notices) = (AccountId(account), &self.shared.notices);
        notices.move_to(zone_called(zone));
        if self.shared.telling.lock().contains(&id) {
            let news = News {
                held: true,
                ..News::default()
            };
            let told = notices.tell(&self.lock(), SystemTime::now(), Some(&news))?;
            return Ok(Checked {
                raise: told.raise,
                withdraw: told.withdraw,
                sending: Vec::new(),
            });
        }
        let busy = Busy::with(&self.shared.syncing, id);
        let (account, login) = self.login(id, password)?;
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

/// Nothing is told, nor written down as told, before [`Check::answer`]: what a check that is cut off stored is news
/// to the next one.
struct Check {
    account: Account,
    place: (PathBuf, Key),
    store: Store,
    shared: Arc<Shared>,
    judged: Judged,
    /// The mail that waits to be filed, and since when.
    filing: HashMap<MailKey, Instant>,
    sending: Vec<SyncNews>,
}

impl Check {
    fn new(mail: &MailStore, account: Account) -> Result<Self, MailError> {
        let place = mail.place.clone();
        Ok(Self {
            store: Store::open(&place.0, &place.1)?,
            judged: Judged::of(account.id),
            account,
            place,
            shared: mail.shared.clone(),
            filing: HashMap::new(),
            sending: Vec::new(),
        })
    }

    /// Hears the sync out until nothing is left to come of it, or until `ends`.
    async fn follow(
        &mut self,
        reports: &mut UnboundedReceiver<Report>,
        ends: Instant,
    ) -> Result<(), MailError> {
        let (mut in_step, mut delivering) = (false, false);
        loop {
            let is_done = in_step && !delivering && self.is_ready()?;
            // Not all that is waited for is reported.
            let until = ends.min(Instant::now() + QUIET);
            let report = match timeout_at(until, reports.recv()).await {
                Ok(Some(report)) => report,
                Ok(None) => return Ok(()),
                Err(_) if is_done || until == ends => return Ok(()),
                Err(_) => continue,
            };
            if let Some(error) = failure(&report, &self.account) {
                return Err(error);
            }
            self.judged.hear(&report);
            in_step |= matches!(report, Report::Sync(_, SyncEvent::Watching));
            delivering = match report {
                Report::Delivering => true,
                Report::Sending(..) => false,
                _ => delivering,
            };
            if let Report::Sending(_, drafts) = report {
                let news = after_sending(drafts, &self.account, &self.place, &self.shared);
                self.sending.extend(news);
            }
        }
    }

    /// Whether the junk filter and the rules are done with the new mail, and it is filed as far as that matters or
    /// waited long enough for that.
    fn is_ready(&mut self) -> Result<bool, MailError> {
        let notices = &self.shared.notices;
        let new = notices.unheard(&self.store, self.account.id)?;
        let judged = self.judged.among(&mut self.store, &new)?.len();
        let (now, before) = (Instant::now(), std::mem::take(&mut self.filing));
        let unfiled = notices.unfiled(&self.store, self.account.id, &new)?;
        let since = |key| (key, before.get(&key).copied().unwrap_or(now));
        self.filing = unfiled.into_iter().map(since).collect();
        Ok(judged == new.len() && self.overdue().len() == self.filing.len())
    }

    fn overdue(&self) -> Vec<MailKey> {
        let overdue = self
            .filing
            .iter()
            .filter(|(_, since)| since.elapsed() >= FILING_WAIT);
        overdue.map(|(key, _)| *key).collect()
    }

    /// Everything to tell once the sync `ended`, with the mail held in a quiet time that is over. New mail that wasn't
    /// judged in time is told of too: if it turns out to be junk, its notice is taken away.
    fn answer(self, ended: Result<(), MailError>) -> Result<Checked, MailError> {
        let news = News {
            arrived: Some((self.account.id, None)),
            overdue: &self.overdue(),
            held: true,
        };
        let told = self
            .shared
            .notices
            .tell(&self.store, SystemTime::now(), Some(&news));
        let mut checked = Checked {
            sending: self.sending,
            ..Checked::default()
        };
        let ended = told
            .map(|told| (checked.raise, checked.withdraw) = (told.raise, told.withdraw))
            .and(ended);
        match ended {
            Err(error) if checked == Checked::default() => Err(error),
            _ => Ok(checked),
        }
    }
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use std::net::TcpListener;

    use engine::{Category, Error, InboxChange, MailboxId, NewMail, NotifyMail, Settings, TlsMode};
    use jiff::tz::TimeZone;
    use mail_service::{Sending, runtime};
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

    use super::*;
    use crate::testing::{Received, empty_inbox};

    /// Far more than any check here takes, unless it waits for what never comes.
    const LIMIT: Duration = Duration::from_secs(120);

    /// An empty Inbox, in step with its server, with notifications on.
    fn listening() -> Received {
        let phone = empty_inbox();
        phone.store.set_notices_on(true).unwrap();
        phone
    }

    /// A check of `store` that goes on for at most `limit` and has still to answer, with `sync` in the place of a
    /// server's sync, and how that ended.
    fn followed(
        store: &MailStore,
        limit: Duration,
        sync: impl FnOnce(UnboundedSender<Report>) + Send,
    ) -> (Check, Result<(), MailError>) {
        let account = store.accounts().unwrap()[0].id;
        let mut check = Check::new(store, store.account(AccountId(account)).unwrap()).unwrap();
        let (sender, mut reports) = unbounded_channel();
        let ends = Instant::now() + limit;
        let ended = std::thread::scope(|threads| {
            threads.spawn(|| sync(sender));
            let ended = runtime().block_on(check.follow(&mut reports, ends));
            // The sync hears that the check is over, and the scope waits for it.
            drop(reports);
            ended
        });
        (check, ended)
    }

    fn check(
        phone: &Received,
        limit: Duration,
        sync: impl FnOnce(UnboundedSender<Report>) + Send,
    ) -> Result<Checked, MailError> {
        let (check, ended) = followed(&phone.store, limit, sync);
        check.answer(ended)
    }

    /// A check in which nothing comes.
    fn check_again(phone: &Received) -> Result<Checked, MailError> {
        check(phone, LIMIT, |reports| {
            reports.send(watching(phone)).unwrap();
            until_over(&reports);
        })
    }

    /// Waits as the server's sync does, which goes on until the check stops it.
    fn until_over(reports: &UnboundedSender<Report>) {
        let over = async { tokio::time::timeout(LIMIT, reports.closed()).await };
        runtime().block_on(over).expect("the check never ended");
    }

    fn arrived(mail: NewMail) -> Report {
        Report::Inbox(InboxChange::Arrived(vec![mail]))
    }

    fn watching(phone: &Received) -> Report {
        Report::Sync(AccountId(phone.account()), SyncEvent::Watching)
    }

    fn titles(checked: &Checked) -> Vec<&str> {
        checked.raise.iter().map(|notice| notice.title.as_str()).collect()
    }

    fn file(phone: &Received, mail: &NewMail) {
        let mut store = phone.store.lock();
        let message = store.message_at(MailboxId(phone.inbox), mail.key.uid).unwrap();
        store
            .move_to_category(&[message.unwrap().id], Category::Primary)
            .unwrap();
    }

    /// Quiet hours from an hour ago to an hour from now in UTC.
    fn quiet_now(phone: &Received) {
        let now = TimeZone::UTC.to_datetime(jiff::Timestamp::now()).time();
        let now = u16::try_from(now.hour()).unwrap() * 60 + u16::try_from(now.minute()).unwrap();
        let (from, to) = ((now + 23 * 60) % (24 * 60), (now + 60) % (24 * 60));
        phone.store.set_quiet_times(from, to).unwrap();
        phone.store.set_quiet_hours(true).unwrap();
    }

    /// Where it is another time of day.
    const FAR_AWAY: &str = "Etc/GMT-12";

    /// A server that takes connections and never says a word, which `phone` signs in to.
    fn silent_server(phone: &Received) -> TcpListener {
        let server = TcpListener::bind((fixture::HOST, 0)).unwrap();
        let mut account = phone.store.account(AccountId(phone.account())).unwrap();
        (account.host, account.port) = (fixture::HOST.to_owned(), server.local_addr().unwrap().port());
        account.tls = TlsMode::Implicit;
        phone.store.lock().save_account(&account).unwrap();
        server
    }

    #[test]
    fn a_check_waits_for_the_junk_filter_and_tells_what_came_once() {
        let phone = listening();
        let checked = check(&phone, LIMIT, |reports| {
            let mail = phone.arrive(1, "Hello");
            reports.send(watching(&phone)).unwrap();
            // The check would be over by now if it didn't wait.
            std::thread::sleep(QUIET * 3);
            assert!(!reports.is_closed());
            reports.send(arrived(mail)).unwrap();
            until_over(&reports);
        });
        assert_eq!(titles(&checked.unwrap()), ["Inès Laurent"]);
        assert_eq!(check_again(&phone).unwrap(), Checked::default());
    }

    #[test]
    fn a_check_killed_at_any_moment_leaves_its_mail_to_the_next_which_tells_it_once() {
        type Stage = fn(&Received, &UnboundedSender<Report>);
        let stages: [(&str, Stage); 4] = [
            ("while storing", |phone, _| {
                phone.store_new(1, "Hello");
            }),
            ("after storing", |phone, reports| {
                phone.arrive(1, "Hello");
                reports.send(watching(phone)).unwrap();
            }),
            ("after judging", |phone, reports| {
                let mail = phone.arrive(1, "Hello");
                phone.judge();
                reports.send(arrived(mail)).unwrap();
            }),
            ("before the answer", |phone, reports| {
                let mail = phone.arrive(1, "Hello");
                phone.judge();
                reports.send(arrived(mail)).unwrap();
                reports.send(watching(phone)).unwrap();
                until_over(reports);
            }),
        ];
        let mut wrong = Vec::new();
        for (moment, stage) in stages {
            let mut phone = listening();
            let (killed, _) = followed(&phone.store, LIMIT, |reports| stage(&phone, &reports));
            drop(killed);
            phone.restart();
            // The next sync goes on where that one was, and says nothing of what was stored already.
            let next = check(&phone, LIMIT, |reports| {
                phone.reach(2);
                phone.judge();
                reports.send(watching(&phone)).unwrap();
                until_over(&reports);
            });
            phone.restart();
            let told = titles(&next.unwrap()).len();
            if (told, check_again(&phone).unwrap()) != (1, Checked::default()) {
                wrong.push((moment, told));
            }
        }
        assert_eq!(wrong, []);
    }

    #[test]
    fn a_check_cut_short_while_mail_is_stored_leaves_it_all_to_the_next() {
        let phone = listening();
        let cut_short = check(&phone, QUIET, |_reports| {
            phone.arrive(1, "An earlier sync got this far");
            phone.store_new(3, "The newest comes first");
        });
        assert_eq!(titles(&cut_short.unwrap()).len(), 1);
        let next = check(&phone, LIMIT, |reports| {
            phone.store_new(2, "Older");
            phone.reach(4);
            phone.judge();
            reports.send(watching(&phone)).unwrap();
            until_over(&reports);
        });
        assert_eq!(titles(&next.unwrap()).len(), 2);
    }

    #[test]
    fn an_inbox_first_seen_or_numbered_anew_between_checks_has_no_news() {
        let mut phone = listening();
        phone.arrive(1, "Told");
        phone.judge();
        let told = check_again(&phone).unwrap().raise[0].id;
        phone.restart();
        phone.number_anew();
        phone.arrive(1, "Told");
        phone.arrive(2, "Another");
        phone.judge();
        let anew = check_again(&phone).unwrap();
        assert_eq!((titles(&anew), &anew.withdraw), (Vec::new(), &vec![told]));
        phone.arrive(3, "New");
        phone.judge();
        assert_eq!(titles(&check_again(&phone).unwrap()), ["Inès Laurent"]);

        let account = AccountId(phone.account());
        phone.store.shared.notices.forget(account).unwrap();
        phone.arrive(4, "Here when it is first seen");
        assert_eq!(check_again(&phone).unwrap(), Checked::default());
    }

    #[test]
    fn a_notice_taken_away_does_not_take_a_new_one_with_it() {
        let phone = listening();
        phone.arrive(1, "Hello");
        phone.judge();
        let first = check_again(&phone).unwrap().raise[0].id;
        let second = check(&phone, LIMIT, |reports| {
            let gone = engine::Uid::new(1).unwrap();
            let inbox = MailboxId(phone.inbox);
            phone.store.lock().remove_messages(inbox, &[gone]).unwrap();
            phone.arrive(2, "Hello");
            phone.judge();
            reports.send(watching(&phone)).unwrap();
            until_over(&reports);
        });
        let second = second.unwrap();
        assert_eq!(second.withdraw, [first]);
        assert_eq!(titles(&second), ["Inès Laurent"]);
        assert_ne!(second.raise[0].id, first);
    }

    #[test]
    fn mail_that_waits_to_be_filed_is_told_in_the_same_check() {
        let phone = listening();
        phone
            .store
            .set_notice_mail(phone.account(), NotifyMail::Primary)
            .unwrap();
        let checked = check(&phone, LIMIT, |reports| {
            let mail = phone.arrive(1, "Hello");
            reports.send(arrived(mail.clone())).unwrap();
            reports.send(watching(&phone)).unwrap();
            std::thread::sleep(QUIET * 3);
            assert!(!reports.is_closed());
            file(&phone, &mail);
            until_over(&reports);
        });
        assert_eq!(titles(&checked.unwrap()), ["Inès Laurent"]);
    }

    #[test]
    fn a_check_ends_in_time_and_mail_still_to_be_filed_is_told_by_the_next() {
        let phone = listening();
        phone
            .store
            .set_notice_mail(phone.account(), NotifyMail::Primary)
            .unwrap();
        let mail = phone.arrive(1, "Hello");
        // The server goes on for longer than the check may.
        let checked = check(&phone, QUIET, |reports| {
            reports.send(arrived(mail.clone())).unwrap();
            reports.send(watching(&phone)).unwrap();
            until_over(&reports);
        });
        assert_eq!(checked.unwrap(), Checked::default());
        file(&phone, &mail);
        assert_eq!(titles(&check_again(&phone).unwrap()), ["Inès Laurent"]);
        assert_eq!(check_again(&phone).unwrap(), Checked::default());
    }

    #[test]
    fn mail_the_junk_filter_had_no_time_for_is_told_and_only_once() {
        let phone = listening();
        let cut_short = check(&phone, QUIET, |reports| {
            phone.arrive(1, "Hello");
            reports.send(watching(&phone)).unwrap();
            until_over(&reports);
        });
        assert_eq!(titles(&cut_short.unwrap()), ["Inès Laurent"]);
        assert_eq!(check_again(&phone).unwrap(), Checked::default());
    }

    #[test]
    fn mail_held_in_quiet_hours_is_told_even_when_the_server_cannot_be_reached() {
        let phone = listening();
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
        phone.arrive(1, "Hello");
        phone.judge();
        assert_eq!(check_again(&phone).unwrap(), Checked::default());
        all_day(false);
        let told = check(&phone, LIMIT, away);
        assert_eq!(titles(&told.unwrap()), ["1 new message in bea@example.org"]);
        let nothing = check(&phone, LIMIT, away);
        assert!(matches!(nothing, Err(MailError::Server { .. })), "{nothing:?}");
    }

    #[test]
    fn nothing_is_told_while_the_app_is_in_front_or_once_it_turned_notices_off() {
        let mut phone = listening();
        let app = phone.beside();
        app.set_in_front(true, "UTC").unwrap();
        phone.arrive(1, "In front");
        assert_eq!(check_again(&phone).unwrap(), Checked::default());
        app.set_in_front(false, "UTC").unwrap();
        assert_eq!(check_again(&phone).unwrap(), Checked::default());

        let checked = check(&phone, LIMIT, |reports| {
            let mail = phone.arrive(2, "Turned off as it came");
            app.set_notices_on(false).unwrap();
            reports.send(arrived(mail)).unwrap();
            reports.send(watching(&phone)).unwrap();
            until_over(&reports);
        });
        assert_eq!(checked.unwrap(), Checked::default());
        assert!(!app.notice_settings().unwrap().on);
        drop(app);
        phone.restart();
        assert!(!phone.store.notice_settings().unwrap().on);
    }

    #[test]
    fn a_message_on_its_way_out_is_waited_for() {
        let phone = listening();
        let checked = check(&phone, LIMIT, |reports| {
            reports.send(watching(&phone)).unwrap();
            reports.send(Report::Delivering).unwrap();
            std::thread::sleep(QUIET * 3);
            let sent = vec![(7, Sending::Sent)];
            reports
                .send(Report::Sending(AccountId(phone.account()), sent))
                .unwrap();
            until_over(&reports);
        });
        assert_eq!(checked.unwrap().sending, [SyncNews::Sent { draft: 7 }]);
    }

    #[test]
    fn a_check_without_a_password_says_so() {
        let phone = listening();
        let checked = phone.store.check_mail(phone.account(), None, 20, "UTC");
        assert!(
            matches!(checked, Err(MailError::NoPassword { .. })),
            "{checked:?}"
        );
    }

    #[test]
    fn a_check_keeps_to_its_seconds_and_to_the_clock_of_its_zone() {
        let phone = listening();
        let _server = silent_server(&phone);
        quiet_now(&phone);
        phone.arrive(1, "Held");
        let check = |zone| {
            let password = Some("correct-horse-battery".to_owned());
            phone
                .store
                .check_mail(phone.account(), password, 1, zone)
                .unwrap()
        };
        let started = Instant::now();
        assert_eq!(check("UTC"), Checked::default());
        // By itself it gives up on such a server only then.
        assert!(started.elapsed() < imap::CONNECT_TIMEOUT);
        assert_eq!(titles(&check(FAR_AWAY)), ["1 new message in bea@example.org"]);
    }

    #[test]
    fn a_check_beside_a_running_sync_leaves_the_new_mail_to_it() {
        let phone = listening();
        let server = silent_server(&phone);
        quiet_now(&phone);
        let read = phone.arrive(1, "Told, then deleted");
        let check = |zone| {
            let password = Some("correct-horse-battery".to_owned());
            phone
                .store
                .check_mail(phone.account(), password, 1, zone)
                .unwrap()
        };
        let told = check(FAR_AWAY).raise[0].id;
        phone.arrive(2, "Held");
        assert_eq!(check("UTC"), Checked::default());
        server.set_nonblocking(true).unwrap();
        while server.accept().is_ok() {}

        let account = AccountId(phone.account());
        let running = Busy::with(&phone.beside().shared.telling, account);
        phone.arrive(3, "For the running sync to tell of");
        let mut store = phone.store.lock();
        store
            .remove_messages(MailboxId(phone.inbox), &[read.key.uid])
            .unwrap();
        drop(store);
        let beside = check(FAR_AWAY);
        assert_eq!(titles(&beside), ["1 new message in bea@example.org"]);
        assert_eq!(beside.withdraw, [told]);
        assert!(server.accept().is_err(), "it signed in beside the running sync");
        drop(running);
        assert_eq!(titles(&check(FAR_AWAY)), ["Inès Laurent"]);
    }

    #[test]
    fn a_sync_that_runs_is_known_until_it_is_stopped() {
        struct Deaf;
        impl crate::SyncWatcher for Deaf {
            fn heard(&self, _news: SyncNews) {}
        }
        let phone = listening();
        let _server = silent_server(&phone);
        let password = Some("correct-horse-battery".to_owned());
        let syncing = phone
            .store
            .start_sync(phone.account(), password, Arc::new(Deaf))
            .unwrap();
        let account = AccountId(phone.account());
        let telling = &phone.store.shared.telling;
        assert!(telling.lock().contains(&account));
        syncing.stop();
        assert!(!telling.lock().contains(&account));
    }
}
