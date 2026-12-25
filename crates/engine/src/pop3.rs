use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::pin;
use std::time::{Duration, Instant, SystemTime};

use crate::sync::{INBOX, POLL_INTERVAL, first_of, wait_out};
use crate::{AccountId, Check, Error, NewMail, Pacing, Result, SyncEvent};

/// POP3 servers lock the maildrop for a session (RFC 1939 §8), so one session does at most this
/// much, and the next takes up the rest after [`NEXT_SESSION`].
const LIMITS: Limits = Limits {
    downloads: 250,
    removals: 500,
    time: Duration::from_secs(90),
};
const NEXT_SESSION: Duration = Duration::from_secs(15);
/// The longest LOGIN-DELAY obeyed, so a server asking for more can't stop the polls.
const MAX_LOGIN_DELAY: Duration = Duration::from_secs(60 * 60);
const MAX_DOWNLOAD_SIZE: u64 = 64 * 1024 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

struct Limits {
    downloads: usize,
    removals: usize,
    time: Duration,
}

/// A message in a POP3 maildrop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its number in this session (RFC 1939 §5).
    pub number: u32,
    /// Its unique-id, the same in every session (RFC 1939 §7 UIDL).
    pub uidl: String,
    /// Its size in octets, as LIST reports it.
    pub size: u64,
}

/// A message downloaded from a POP3 maildrop that the server still listed at the last poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub uidl: String,
    /// The size the server listed it with when it was downloaded.
    pub size: u64,
    pub at: SystemTime,
}

/// One logged-in POP3 session. Implementations sit behind this trait like
/// [`ImapSession`](crate::ImapSession).
pub trait Pop3Session: Send {
    /// Every message in the maildrop (UIDL and LIST).
    fn list(&mut self) -> impl Future<Output = Result<Vec<Listed>>> + Send;

    /// The raw message (RETR).
    fn retrieve(&mut self, number: u32) -> impl Future<Output = Result<Vec<u8>>> + Send;

    /// Marks the message deleted (DELE). The server removes it only at [`quit`](Self::quit)
    /// (RFC 1939 §6).
    fn delete(&mut self, number: u32) -> impl Future<Output = Result<()>> + Send;

    /// Ends the session, and the server removes the messages marked deleted. A session dropped
    /// without it removes none.
    fn quit(&mut self) -> impl Future<Output = Result<()>> + Send;

    /// How long the server wants between logins (LOGIN-DELAY, RFC 2449 §6.5).
    fn login_delay(&self) -> Option<Duration>;
}

/// The local side of a POP3 account, kept beside [`LocalStore`](crate::LocalStore).
pub trait Pop3Store {
    /// The messages downloaded for `account` that the server still listed at the last poll.
    fn downloads(&self, account: AccountId) -> Result<Vec<Download>>;

    /// Stores `raw` in the local Inbox of `account` and records `listed` as downloaded now, in
    /// one transaction that is on disk when this returns.
    fn save_download(&mut self, account: AccountId, listed: &Listed, raw: &[u8]) -> Result<NewMail>;

    /// Hears of the `mail` a poll just stored, without the history: what the maildrop held when it
    /// was first polled.
    fn arrived(&mut self, _mail: Vec<NewMail>) {}

    /// Drops the download records of `uidls`, which the server no longer lists.
    fn forget_downloads(&mut self, account: AccountId, uidls: &[String]) -> Result<()>;

    /// Files a copy of `message`, which was just sent, in the local Sent mailbox of `account`.
    fn file_sent(&mut self, account: AccountId, message: &[u8]) -> Result<()>;
}

/// Downloads the new messages of a POP3 maildrop into the local Inbox of `account`, newest first,
/// deletes from the server those that `delete_after_days` (see
/// [`Protocol::Pop3`](crate::Protocol::Pop3)) says are due, and ends the session with QUIT. A
/// message is new when the store has no record of its UIDL, so nothing downloads twice.
///
/// Each message is stored before the next is retrieved, and QUIT, which commits the deletions,
/// comes only after all of them: an error ends the session without it, leaving the maildrop as
/// it was. A message the server refuses to hand over is left for the next poll, and the session
/// goes on with the rest. Only a message whose UIDL and size both match its download is deleted.
/// A message over 64 MiB is never downloaded; each poll reports it as [`SyncEvent::TooLarge`].
///
/// One session does a bounded amount of work; `true` means it left some for the next.
pub async fn poll_pop3(
    pop3: &mut impl Pop3Session,
    store: &mut impl Pop3Store,
    account: AccountId,
    delete_after_days: Option<u32>,
    mut on_event: impl FnMut(SyncEvent),
) -> Result<bool> {
    poll(
        pop3,
        store,
        account,
        delete_after_days,
        &LIMITS,
        false,
        &mut on_event,
    )
    .await
}

/// [`poll_pop3`] within `limits`; `caught_up` says an earlier poll left nothing to download.
async fn poll(
    pop3: &mut impl Pop3Session,
    store: &mut impl Pop3Store,
    account: AccountId,
    delete_after_days: Option<u32>,
    limits: &Limits,
    caught_up: bool,
    on_event: &mut impl FnMut(SyncEvent),
) -> Result<bool> {
    let started = Instant::now();
    let out_of_time = || started.elapsed() >= limits.time;
    let listing = pop3.list().await?;
    let downloads = store.downloads(account)?;
    let listed: HashSet<&str> = listing.iter().map(|l| l.uidl.as_str()).collect();
    let gone: Vec<String> = downloads
        .iter()
        .filter(|d| !listed.contains(d.uidl.as_str()))
        .map(|d| d.uidl.clone())
        .collect();
    store.forget_downloads(account, &gone)?;

    let (new, too_large): (Vec<&Listed>, Vec<&Listed>) = new_messages(&listing, &downloads)
        .into_iter()
        .partition(|l| l.size <= MAX_DOWNLOAD_SIZE);
    for message in too_large {
        on_event(SyncEvent::TooLarge {
            uidl: message.uidl.clone(),
            size: message.size,
        });
    }
    let newest_known = newest_downloaded(&listing, &downloads);
    let mut more = new.len() > limits.downloads;
    let mut saved = Vec::new();
    let mut failure = None;
    for message in new.iter().take(limits.downloads) {
        if out_of_time() {
            more = true;
            break;
        }
        let raw = match pop3.retrieve(message.number).await {
            Ok(raw) => raw,
            Err(error @ Error::Network(_)) => {
                failure = Some(error);
                break;
            }
            Err(_) => continue,
        };
        match store.save_download(account, message, &raw) {
            Ok(mail) => saved.push((message.number, mail)),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
        on_event(SyncEvent::Progress {
            mailbox: INBOX.to_owned(),
            done: saved.len(),
            total: new.len(),
        });
    }
    let arrived = without_history(saved, newest_known, caught_up);
    if !arrived.is_empty() {
        store.arrived(arrived);
    }
    if let Some(error) = failure {
        return Err(error);
    }
    if let Some(days) = delete_after_days {
        let due = due_for_removal(&listing, &store.downloads(account)?, days, SystemTime::now());
        more |= due.len() > limits.removals;
        for number in due.into_iter().take(limits.removals) {
            if out_of_time() {
                more = true;
                break;
            }
            pop3.delete(number).await?;
        }
    }
    pop3.quit().await?;
    Ok(more)
}

/// The listed messages not downloaded before, newest first. Of messages sharing a UIDL, which a
/// server must not list (RFC 1939 §7), only the newest.
fn new_messages<'a>(listing: &'a [Listed], downloads: &[Download]) -> Vec<&'a Listed> {
    let known: HashSet<&str> = downloads.iter().map(|d| d.uidl.as_str()).collect();
    let mut seen = HashSet::new();
    let mut newest_first: Vec<&Listed> = listing.iter().collect();
    newest_first.sort_by_key(|l| std::cmp::Reverse(l.number));
    newest_first
        .into_iter()
        .filter(|l| !known.contains(l.uidl.as_str()) && seen.insert(l.uidl.as_str()))
        .collect()
}

/// The highest number of a listed message downloaded before.
fn newest_downloaded(listing: &[Listed], downloads: &[Download]) -> Option<u32> {
    let known: HashSet<&str> = downloads.iter().map(|d| d.uidl.as_str()).collect();
    listing
        .iter()
        .filter(|l| known.contains(l.uidl.as_str()))
        .map(|l| l.number)
        .max()
}

/// The messages `saved` by a poll, by number, that came after the first one. The history downloads
/// newest first, so what is older than a download known before is still history. With none listed,
/// it is history unless an earlier poll `caught_up` or the local Inbox held mail before.
fn without_history(saved: Vec<(u32, NewMail)>, newest_known: Option<u32>, caught_up: bool) -> Vec<NewMail> {
    let inbox_was_empty = saved.first().is_none_or(|(_, mail)| mail.key.uid.get() == 1);
    saved
        .into_iter()
        .filter(|(number, _)| match newest_known {
            Some(known) => *number > known,
            None => caught_up || !inbox_was_empty,
        })
        .map(|(_, mail)| mail)
        .collect()
}

/// The numbers of the listed messages downloaded at least `days` before `now`. A message whose
/// size differs from its download's, or whose UIDL is listed twice, may not be the one that was
/// downloaded, so it stays.
fn due_for_removal(listing: &[Listed], downloads: &[Download], days: u32, now: SystemTime) -> Vec<u32> {
    let age = DAY * days;
    let downloaded: HashMap<&str, &Download> = downloads.iter().map(|d| (d.uidl.as_str(), d)).collect();
    let mut listed: HashMap<&str, usize> = HashMap::new();
    for l in listing {
        *listed.entry(&l.uidl).or_default() += 1;
    }
    listing
        .iter()
        .filter(|l| listed[l.uidl.as_str()] == 1)
        .filter(|l| {
            downloaded
                .get(l.uidl.as_str())
                .is_some_and(|d| d.size == l.size && now.duration_since(d.at).unwrap_or_default() >= age)
        })
        .map(|l| l.number)
        .collect()
}

/// Keeps the local Inbox of the POP3 `account` in step on sessions opened by `connect`, each
/// logged in: polls with [`poll_pop3`], waits 5 min or until the future from `wake` completes,
/// and polls again. A poll that left work is followed by the next after 15 s. No wait is shorter
/// than the server's LOGIN-DELAY, even when woken.
///
/// A failed session is retried after the pause `pacing` sets for the failure, such as for a
/// maildrop in use ([`Error::Busy`]), and never sooner than the LOGIN-DELAY of the last session
/// that logged in. A wake during a pause is a manual check ([`Check::Manual`]); while the server
/// must still be left alone, each is answered with the state again, [`SyncEvent::Watching`] or
/// [`SyncEvent::Retrying`] with the time left. Called again, it first waits out the pause `pacing`
/// still holds.
///
/// Returns only when the server refuses the login with `[AUTH]` (RFC 3206 §4), or twice in a row
/// without a response code, with [`Pacing::needs_password`] on: retrying a refused password risks
/// a lockout. A first refusal without one is put off like a maildrop in use, since that is how
/// servers without RFC 2449 response codes say so (`-ERR unable to lock maildrop`, RFC 1939 §7).
#[allow(clippy::too_many_arguments)] // guard: watch_inbox's seams plus the removal rule
pub async fn watch_pop3<S, C, Z, W>(
    mut connect: impl FnMut() -> C,
    mut sleep: impl FnMut(Duration) -> Z,
    mut wake: impl FnMut() -> W,
    pacing: &mut Pacing,
    store: &mut impl Pop3Store,
    account: AccountId,
    delete_after_days: Option<u32>,
    mut on_event: impl FnMut(SyncEvent),
) -> Error
where
    S: Pop3Session,
    C: Future<Output = Result<S>>,
    Z: Future<Output = ()>,
    W: Future<Output = ()>,
{
    if let Some(pause) = pacing.wait(Instant::now(), Check::Background) {
        wait_out(pause, pacing, &mut sleep, &mut wake).await;
    }
    let mut login_delay = Duration::ZERO;
    let mut refused_without_code = false;
    let mut caught_up = false;
    loop {
        let polled = match connect().await {
            Ok(mut pop3) => {
                pacing.signed_in();
                login_delay = pop3.login_delay().unwrap_or_default().min(MAX_LOGIN_DELAY);
                poll(
                    &mut pop3,
                    store,
                    account,
                    delete_after_days,
                    &LIMITS,
                    caught_up,
                    &mut on_event,
                )
                .await
            }
            Err(error) => Err(error),
        };
        match polled {
            Ok(more) => {
                pacing.succeeded();
                refused_without_code = false;
                if more {
                    sleep(NEXT_SESSION.max(login_delay)).await;
                    continue;
                }
                caught_up = true;
                on_event(SyncEvent::Watching);
                let asked = !login_delay.is_zero()
                    && sleep_through(sleep(login_delay), &mut wake, || on_event(SyncEvent::Watching)).await;
                if !asked {
                    first_of(sleep(POLL_INTERVAL.saturating_sub(login_delay)), wake()).await;
                }
            }
            Err(Error::Auth(text)) if refused_without_code || text.starts_with("[AUTH]") => {
                let refused = Error::Auth(text);
                pacing.failed(&refused, Instant::now());
                return refused;
            }
            Err(error) => {
                refused_without_code = matches!(error, Error::Auth(_));
                let error = match error {
                    Error::Auth(reason) => Error::Busy { reason, wait: None },
                    other => other,
                };
                let failed = Instant::now();
                let after = pacing.failed(&error, failed).max(login_delay);
                let mut report = |after| {
                    let error = error.clone();
                    on_event(SyncEvent::Retrying { after, error });
                };
                report(after);
                let mut answer = || report(after.saturating_sub(failed.elapsed()));
                let asked =
                    !login_delay.is_zero() && sleep_through(sleep(login_delay), &mut wake, &mut answer).await;
                let rest = after.saturating_sub(login_delay);
                if !rest.is_zero()
                    && (asked || first_of(slept(sleep(rest)), woken(&mut wake)).await)
                    && let Some(left) = pacing.wait(Instant::now(), Check::Manual)
                {
                    answer();
                    sleep_through(sleep(left), &mut wake, answer).await;
                }
            }
        }
    }
}

/// Waits until `sleeping` ends, which no wake cuts short, calls `answer` at each wake and says
/// whether there was one.
async fn sleep_through<W: Future<Output = ()>>(
    sleeping: impl Future<Output = ()>,
    wake: &mut impl FnMut() -> W,
    mut answer: impl FnMut(),
) -> bool {
    let mut sleeping = pin!(slept(sleeping));
    let mut asked = false;
    while first_of(sleeping.as_mut(), woken(wake)).await {
        asked = true;
        answer();
    }
    asked
}

async fn slept(sleeping: impl Future<Output = ()>) -> bool {
    sleeping.await;
    false
}

async fn woken<W: Future<Output = ()>>(wake: &mut impl FnMut() -> W) -> bool {
    wake().await;
    true
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{MailKey, MailboxId, Uid};

    const ACCOUNT: AccountId = AccountId(1);

    type Log = Arc<Mutex<Vec<String>>>;

    fn listed(number: u32, uidl: &str, size: u64) -> Listed {
        Listed {
            number,
            uidl: uidl.into(),
            size,
        }
    }

    fn download(uidl: &str, size: u64, days_ago: u32) -> Download {
        Download {
            uidl: uidl.into(),
            size,
            at: SystemTime::UNIX_EPOCH + DAY * (100 - days_ago),
        }
    }

    fn day_100() -> SystemTime {
        SystemTime::UNIX_EPOCH + DAY * 100
    }

    fn numbers(messages: Vec<&Listed>) -> Vec<u32> {
        messages.into_iter().map(|l| l.number).collect()
    }

    #[test]
    fn new_messages_are_the_undownloaded_ones_newest_first() {
        let listing = [listed(1, "a", 10), listed(2, "b", 10), listed(3, "c", 10)];
        assert_eq!(numbers(new_messages(&listing, &[download("b", 10, 0)])), [3, 1]);
    }

    #[test]
    fn a_uidl_listed_twice_downloads_only_its_newest_message() {
        let listing = [listed(1, "a", 10), listed(2, "a", 20)];
        assert_eq!(numbers(new_messages(&listing, &[])), [2]);
    }

    #[test]
    fn a_downloaded_uidl_listed_with_another_size_is_not_downloaded_again() {
        let listing = [listed(1, "a", 99)];
        assert!(new_messages(&listing, &[download("a", 10, 0)]).is_empty());
    }

    #[test]
    fn a_download_as_old_as_the_rule_is_due_for_removal() {
        let listing = [listed(1, "old", 10), listed(2, "young", 10)];
        let downloads = [download("old", 10, 7), download("young", 10, 6)];
        assert_eq!(due_for_removal(&listing, &downloads, 7, day_100()), [1]);
    }

    #[test]
    fn zero_days_removes_a_download_at_once() {
        let listing = [listed(1, "a", 10)];
        assert_eq!(
            due_for_removal(&listing, &[download("a", 10, 0)], 0, day_100()),
            [1]
        );
    }

    #[test]
    fn an_undownloaded_message_is_never_due() {
        assert!(due_for_removal(&[listed(1, "a", 10)], &[], 0, day_100()).is_empty());
    }

    #[test]
    fn a_message_listed_with_another_size_than_its_download_stays() {
        let listing = [listed(1, "a", 11)];
        assert!(due_for_removal(&listing, &[download("a", 10, 30)], 0, day_100()).is_empty());
    }

    #[test]
    fn messages_sharing_a_uidl_stay() {
        let listing = [listed(1, "a", 10), listed(2, "a", 10)];
        assert!(due_for_removal(&listing, &[download("a", 10, 30)], 0, day_100()).is_empty());
    }

    #[test]
    fn a_download_dated_after_now_is_due_only_at_zero_days() {
        let future = [download("a", 10, 0)];
        let listing = [listed(1, "a", 10)];
        let before = day_100() - DAY;
        assert_eq!(
            (
                due_for_removal(&listing, &future, 0, before),
                due_for_removal(&listing, &future, 1, before)
            ),
            (vec![1], vec![])
        );
    }

    struct FakePop3 {
        maildrop: Vec<(String, Vec<u8>)>,
        log: Log,
        fail_retrieve: Option<(u32, Error)>,
        login_delay: Option<Duration>,
        listed_size: HashMap<u32, u64>,
    }

    impl FakePop3 {
        fn new(log: &Log, uidls: &[&str]) -> Self {
            Self {
                maildrop: uidls
                    .iter()
                    .map(|u| (u.to_string(), format!("Subject: {u}\r\n\r\n").into_bytes()))
                    .collect(),
                log: log.clone(),
                fail_retrieve: None,
                login_delay: None,
                listed_size: HashMap::new(),
            }
        }

        fn note(&self, entry: String) {
            self.log.lock().unwrap().push(entry);
        }
    }

    impl Pop3Session for FakePop3 {
        async fn list(&mut self) -> Result<Vec<Listed>> {
            Ok((1..)
                .zip(&self.maildrop)
                .map(|(number, (uidl, raw))| {
                    let size = self.listed_size.get(&number).copied();
                    listed(number, uidl, size.unwrap_or(raw.len() as u64))
                })
                .collect())
        }

        async fn retrieve(&mut self, number: u32) -> Result<Vec<u8>> {
            if let Some((failing, error)) = &self.fail_retrieve
                && *failing == number
            {
                return Err(error.clone());
            }
            self.note(format!("RETR {number}"));
            Ok(self.maildrop[number as usize - 1].1.clone())
        }

        async fn delete(&mut self, number: u32) -> Result<()> {
            self.note(format!("DELE {number}"));
            Ok(())
        }

        async fn quit(&mut self) -> Result<()> {
            self.note("QUIT".into());
            Ok(())
        }

        fn login_delay(&self) -> Option<Duration> {
            self.login_delay
        }
    }

    #[derive(Default)]
    struct FakeStore {
        downloads: Vec<Download>,
        inbox: Vec<Vec<u8>>,
        arrived: Vec<Vec<String>>,
        log: Log,
        full: bool,
    }

    impl Pop3Store for FakeStore {
        fn downloads(&self, _: AccountId) -> Result<Vec<Download>> {
            Ok(self.downloads.clone())
        }

        fn save_download(&mut self, account: AccountId, listed: &Listed, raw: &[u8]) -> Result<NewMail> {
            if self.full {
                return Err(Error::Store("disk full".into()));
            }
            let mut log = self.log.lock().map_err(|e| Error::Store(e.to_string()))?;
            log.push(format!("stored {}", listed.uidl));
            self.inbox.push(raw.to_vec());
            self.downloads.push(Download {
                uidl: listed.uidl.clone(),
                size: listed.size,
                at: SystemTime::now(),
            });
            let uid = u32::try_from(self.inbox.len()).ok().and_then(Uid::new);
            Ok(NewMail {
                key: MailKey {
                    account,
                    mailbox: MailboxId(1),
                    uid: uid.ok_or_else(|| Error::Store("out of UIDs".into()))?,
                },
                from: None,
                subject: Some(listed.uidl.clone()),
                encrypted: false,
                seen: false,
            })
        }

        fn arrived(&mut self, mail: Vec<NewMail>) {
            self.arrived
                .push(mail.into_iter().filter_map(|mail| mail.subject).collect());
        }

        fn forget_downloads(&mut self, _: AccountId, uidls: &[String]) -> Result<()> {
            self.downloads.retain(|d| !uidls.contains(&d.uidl));
            Ok(())
        }

        fn file_sent(&mut self, _: AccountId, _: &[u8]) -> Result<()> {
            Ok(())
        }
    }

    fn store(log: &Log) -> FakeStore {
        FakeStore {
            log: log.clone(),
            ..FakeStore::default()
        }
    }

    fn entries(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }

    async fn poll_limited(
        pop3: &mut FakePop3,
        store: &mut FakeStore,
        days: Option<u32>,
        limits: &Limits,
    ) -> bool {
        poll(pop3, store, ACCOUNT, days, limits, false, &mut drop)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn each_message_is_stored_before_the_next_is_retrieved_and_quit_comes_last() {
        let log = Log::default();
        let mut store = store(&log);
        poll_pop3(
            &mut FakePop3::new(&log, &["a", "b"]),
            &mut store,
            ACCOUNT,
            Some(0),
            drop,
        )
        .await
        .unwrap();
        assert_eq!(
            entries(&log),
            [
                "RETR 2", "stored b", "RETR 1", "stored a", "DELE 1", "DELE 2", "QUIT"
            ]
        );
    }

    #[tokio::test]
    async fn messages_stay_on_the_server_by_default() {
        let log = Log::default();
        let mut store = store(&log);
        poll_pop3(&mut FakePop3::new(&log, &["a"]), &mut store, ACCOUNT, None, drop)
            .await
            .unwrap();
        assert_eq!(entries(&log), ["RETR 1", "stored a", "QUIT"]);
    }

    #[tokio::test]
    async fn a_second_poll_downloads_nothing() {
        let log = Log::default();
        let mut store = store(&log);
        let mut pop3 = FakePop3::new(&log, &["a", "b"]);
        poll_pop3(&mut pop3, &mut store, ACCOUNT, None, drop)
            .await
            .unwrap();
        poll_pop3(&mut pop3, &mut store, ACCOUNT, None, drop)
            .await
            .unwrap();
        assert_eq!(store.inbox.len(), 2);
    }

    #[tokio::test]
    async fn mail_arrives_only_after_the_history_the_maildrop_held_at_first() {
        let log = Log::default();
        let mut store = store(&log);
        let limits = Limits {
            downloads: 2,
            ..LIMITS
        };
        let history = ["a", "b", "c", "d"];
        poll_limited(&mut FakePop3::new(&log, &history), &mut store, None, &limits).await;
        let with_news = ["a", "b", "c", "d", "e"];
        for _ in 0..2 {
            poll_limited(&mut FakePop3::new(&log, &with_news), &mut store, None, &limits).await;
        }
        assert_eq!(
            (store.inbox.len(), store.arrived),
            (5, vec![vec!["e".to_owned()]])
        );
    }

    #[tokio::test]
    async fn mail_arrives_in_a_maildrop_emptied_since_the_last_poll() {
        let log = Log::default();
        let mut store = store(&log);
        for uidl in ["a", "b"] {
            poll_limited(&mut FakePop3::new(&log, &[uidl]), &mut store, None, &LIMITS).await;
        }
        assert_eq!(store.arrived, [["b"]]);
    }

    #[tokio::test]
    async fn mail_stored_before_a_lost_connection_still_arrives() {
        let log = Log::default();
        let mut store = store(&log);
        poll_limited(&mut FakePop3::new(&log, &["a"]), &mut store, None, &LIMITS).await;
        let mut pop3 = FakePop3::new(&log, &["a", "b", "c"]);
        pop3.fail_retrieve = Some((2, Error::Network("connection reset".into())));
        poll_pop3(&mut pop3, &mut store, ACCOUNT, None, drop)
            .await
            .unwrap_err();
        assert_eq!(store.arrived, [["c"]]);
    }

    #[tokio::test]
    async fn a_failed_retrieve_ends_the_session_without_quit_keeping_what_was_stored() {
        let log = Log::default();
        let mut store = store(&log);
        let mut pop3 = FakePop3::new(&log, &["a", "b", "c"]);
        pop3.fail_retrieve = Some((2, Error::Network("connection reset".into())));
        let result = poll_pop3(&mut pop3, &mut store, ACCOUNT, Some(0), drop).await;
        assert_eq!(
            (result.is_err(), entries(&log)),
            (true, vec!["RETR 3".to_owned(), "stored c".to_owned()])
        );
    }

    #[tokio::test]
    async fn a_message_the_server_refuses_is_skipped_and_the_session_goes_on() {
        let log = Log::default();
        let mut store = store(&log);
        let mut pop3 = FakePop3::new(&log, &["a", "b", "c"]);
        pop3.fail_retrieve = Some((2, Error::Protocol("message is damaged".into())));
        poll_pop3(&mut pop3, &mut store, ACCOUNT, Some(0), drop)
            .await
            .unwrap();
        assert_eq!(
            entries(&log),
            [
                "RETR 3", "stored c", "RETR 1", "stored a", "DELE 1", "DELE 3", "QUIT"
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_store_ends_the_session_without_deleting_or_quitting() {
        let log = Log::default();
        let mut store = FakeStore {
            full: true,
            ..store(&log)
        };
        let result = poll_pop3(
            &mut FakePop3::new(&log, &["a"]),
            &mut store,
            ACCOUNT,
            Some(0),
            drop,
        )
        .await;
        assert_eq!(
            (result.is_err(), entries(&log)),
            (true, vec!["RETR 1".to_owned()])
        );
    }

    #[tokio::test]
    async fn the_download_limit_leaves_the_oldest_for_the_next_session() {
        let log = Log::default();
        let mut store = store(&log);
        let mut pop3 = FakePop3::new(&log, &["a", "b", "c"]);
        let limits = Limits {
            downloads: 2,
            ..LIMITS
        };
        let first = poll_limited(&mut pop3, &mut store, None, &limits).await;
        let second = poll_limited(&mut pop3, &mut store, None, &limits).await;
        assert_eq!(
            (first, second, entries(&log)),
            (
                true,
                false,
                [
                    "RETR 3", "stored c", "RETR 2", "stored b", "QUIT", "RETR 1", "stored a", "QUIT"
                ]
                .map(String::from)
                .to_vec()
            )
        );
    }

    #[tokio::test]
    async fn the_removal_limit_leaves_the_rest_for_the_next_session() {
        let log = Log::default();
        let mut store = store(&log);
        let mut pop3 = FakePop3::new(&log, &["a", "b"]);
        let limits = Limits {
            removals: 1,
            ..LIMITS
        };
        let more = poll_limited(&mut pop3, &mut store, Some(0), &limits).await;
        let deletes = entries(&log).iter().filter(|e| e.starts_with("DELE")).count();
        assert_eq!((more, deletes), (true, 1));
    }

    #[tokio::test]
    async fn a_spent_session_time_downloads_nothing_but_still_quits() {
        let log = Log::default();
        let mut store = store(&log);
        let limits = Limits {
            time: Duration::ZERO,
            ..LIMITS
        };
        let more = poll_limited(&mut FakePop3::new(&log, &["a"]), &mut store, Some(0), &limits).await;
        assert_eq!((more, entries(&log)), (true, vec!["QUIT".to_owned()]));
    }

    #[tokio::test]
    async fn downloads_the_server_no_longer_lists_are_forgotten() {
        let log = Log::default();
        let mut store = FakeStore {
            downloads: vec![download("gone", 10, 1), download("a", 18, 1)],
            ..store(&log)
        };
        poll_pop3(&mut FakePop3::new(&log, &["a"]), &mut store, ACCOUNT, None, drop)
            .await
            .unwrap();
        let uidls: Vec<String> = store.downloads.into_iter().map(|d| d.uidl).collect();
        assert_eq!(uidls, ["a"]);
    }

    #[tokio::test]
    async fn progress_counts_the_new_messages() {
        let log = Log::default();
        let mut events = Vec::new();
        poll_pop3(
            &mut FakePop3::new(&log, &["a", "b"]),
            &mut store(&log),
            ACCOUNT,
            None,
            |e| events.push(e),
        )
        .await
        .unwrap();
        let progress = |done| SyncEvent::Progress {
            mailbox: "INBOX".into(),
            done,
            total: 2,
        };
        assert_eq!(events, [progress(1), progress(2)]);
    }

    #[tokio::test]
    async fn an_oversized_message_is_reported_on_every_poll_and_never_retrieved_or_deleted() {
        let log = Log::default();
        let mut store = store(&log);
        let mut pop3 = FakePop3::new(&log, &["big", "small"]);
        pop3.listed_size.insert(1, MAX_DOWNLOAD_SIZE + 1);
        let mut events = Vec::new();
        for _ in 0..2 {
            poll_pop3(&mut pop3, &mut store, ACCOUNT, Some(0), |e| events.push(e))
                .await
                .unwrap();
        }
        let too_large = SyncEvent::TooLarge {
            uidl: "big".into(),
            size: MAX_DOWNLOAD_SIZE + 1,
        };
        let progress = SyncEvent::Progress {
            mailbox: "INBOX".into(),
            done: 1,
            total: 1,
        };
        assert_eq!(
            (events, entries(&log)),
            (
                vec![too_large.clone(), progress, too_large],
                ["RETR 2", "stored small", "DELE 2", "QUIT", "DELE 2", "QUIT"]
                    .map(String::from)
                    .to_vec()
            )
        );
    }

    #[tokio::test]
    async fn a_message_at_the_size_limit_is_downloaded() {
        let log = Log::default();
        let mut store = store(&log);
        let mut pop3 = FakePop3::new(&log, &["a"]);
        pop3.listed_size.insert(1, MAX_DOWNLOAD_SIZE);
        poll_pop3(&mut pop3, &mut store, ACCOUNT, None, drop)
            .await
            .unwrap();
        assert_eq!(entries(&log), ["RETR 1", "stored a", "QUIT"]);
    }

    const SECOND: Duration = Duration::from_secs(1);
    const MINUTE: Duration = Duration::from_secs(60);

    struct Watched {
        sleeps: Vec<Duration>,
        events: Vec<SyncEvent>,
        error: Error,
        pacing: Pacing,
    }

    async fn watch_paced(sessions: Vec<Result<FakePop3>>, woken: bool, mut pacing: Pacing) -> Watched {
        let mut sessions = sessions.into_iter();
        let mut sleeps = Vec::new();
        let mut events = Vec::new();
        let log = Log::default();
        let error = watch_pop3(
            || {
                ready(
                    sessions
                        .next()
                        .unwrap_or(Err(Error::Auth("[AUTH] refused".into()))),
                )
            },
            |d| {
                sleeps.push(d);
                ready(())
            },
            || async move {
                if !woken {
                    pending::<()>().await;
                }
            },
            &mut pacing,
            &mut store(&log),
            ACCOUNT,
            None,
            |e| events.push(e),
        )
        .await;
        Watched {
            sleeps,
            events,
            error,
            pacing,
        }
    }

    /// The events and the number of sleeps of a watcher that is woken once, during its first sleep.
    async fn watch_woken_in_first_sleep(sessions: Vec<Result<FakePop3>>) -> (Vec<SyncEvent>, usize) {
        let mut sessions = sessions.into_iter();
        let (mut sleeps, mut events, mut wakes) = (0, Vec::new(), 0);
        let log = Log::default();
        watch_pop3(
            || {
                let refused = Err(Error::Auth("[AUTH] refused".into()));
                ready(sessions.next().unwrap_or(refused))
            },
            |_| {
                sleeps += 1;
                let first = sleeps == 1;
                async move {
                    if first {
                        tokio::task::yield_now().await;
                    }
                }
            },
            || {
                wakes += 1;
                let first = wakes == 1;
                async move {
                    if !first {
                        pending::<()>().await;
                    }
                }
            },
            &mut Pacing::default(),
            &mut store(&log),
            ACCOUNT,
            None,
            |e| events.push(e),
        )
        .await;
        (events, sleeps)
    }

    #[tokio::test]
    async fn a_check_asked_for_while_the_maildrop_is_in_use_is_told_so_again() {
        let (events, sleeps) = watch_woken_in_first_sleep(vec![busy("[IN-USE] locked")]).await;
        let told = |event: &SyncEvent| matches!(event, SyncEvent::Retrying { after, error: Error::Busy { .. } } if *after > 50 * SECOND);
        assert!(
            events.len() == 2 && events.iter().all(told) && sleeps == 2,
            "{events:?}, {sleeps} sleeps"
        );
    }

    #[tokio::test]
    async fn a_check_asked_for_during_the_login_delay_is_answered_and_made_right_after_it() {
        let log = Log::default();
        let mut pop3 = FakePop3::new(&log, &[]);
        pop3.login_delay = Some(MINUTE);
        let watched = watch_woken_in_first_sleep(vec![Ok(pop3)]).await;
        assert_eq!(watched, (vec![SyncEvent::Watching, SyncEvent::Watching], 1));
    }

    #[tokio::test]
    async fn mail_arrives_in_a_maildrop_first_polled_empty() {
        let log = Log::default();
        let mut store = store(&log);
        let mut sessions = [FakePop3::new(&log, &[]), FakePop3::new(&log, &["a"])].into_iter();
        watch_pop3(
            || ready(sessions.next().ok_or(Error::Auth("[AUTH] refused".into()))),
            |_| ready(()),
            pending::<()>,
            &mut Pacing::default(),
            &mut store,
            ACCOUNT,
            None,
            drop,
        )
        .await;
        assert_eq!(store.arrived, [["a"]]);
    }

    async fn watch(sessions: Vec<Result<FakePop3>>, woken: bool) -> Watched {
        watch_paced(sessions, woken, Pacing::default()).await
    }

    /// Whether each pause is its base plus at most the quarter [`Pacing`] adds at random.
    fn within_jitter(pauses: &[Duration], bases: &[Duration]) -> bool {
        pauses.len() == bases.len()
            && pauses
                .iter()
                .zip(bases)
                .all(|(pause, base)| pause >= base && *pause <= base.mul_f64(1.25))
    }

    fn busy(reason: &str) -> Result<FakePop3> {
        Err(Error::Busy {
            reason: reason.into(),
            wait: None,
        })
    }

    #[tokio::test]
    async fn the_watcher_polls_every_five_minutes() {
        let log = Log::default();
        let watched = watch(vec![Ok(FakePop3::new(&log, &["a"]))], false).await;
        assert_eq!(watched.sleeps, [POLL_INTERVAL]);
    }

    #[tokio::test]
    async fn waking_the_watcher_does_not_cut_the_login_delay_short() {
        let log = Log::default();
        let mut pop3 = FakePop3::new(&log, &["a"]);
        pop3.login_delay = Some(Duration::from_secs(120));
        let watched = watch(vec![Ok(pop3)], true).await;
        assert_eq!(
            watched.sleeps,
            [Duration::from_secs(120), Duration::from_secs(180)]
        );
    }

    #[tokio::test]
    async fn a_huge_login_delay_is_clamped_to_an_hour() {
        let log = Log::default();
        let mut pop3 = FakePop3::new(&log, &["a"]);
        pop3.login_delay = Some(Duration::from_secs(u64::MAX));
        let watched = watch(vec![Ok(pop3)], true).await;
        assert_eq!(watched.sleeps, [MAX_LOGIN_DELAY, Duration::ZERO]);
    }

    #[tokio::test]
    async fn a_session_that_fails_after_login_is_retried_no_sooner_than_its_login_delay() {
        let log = Log::default();
        let mut pop3 = FakePop3::new(&log, &["a"]);
        pop3.login_delay = Some(Duration::from_secs(120));
        pop3.fail_retrieve = Some((1, Error::Network("connection reset".into())));
        let watched = watch(vec![Ok(pop3), busy("[LOGIN-DELAY] too soon")], true).await;
        assert_eq!(
            watched.sleeps,
            [Duration::from_secs(120), Duration::from_secs(120)]
        );
    }

    #[tokio::test]
    async fn a_maildrop_in_use_is_retried_after_a_minute_then_two() {
        let watched = watch(vec![busy("[IN-USE] locked"), busy("[IN-USE] locked")], false).await;
        assert!(
            within_jitter(&watched.sleeps, &[MINUTE, 2 * MINUTE]),
            "{:?}",
            watched.sleeps
        );
    }

    #[tokio::test]
    async fn a_lost_connection_is_retried_after_a_second() {
        let watched = watch(vec![Err(Error::Network("reset".into()))], false).await;
        let after = watched.sleeps[0];
        assert_eq!(
            (within_jitter(&watched.sleeps, &[SECOND]), watched.events),
            (
                true,
                vec![SyncEvent::Retrying {
                    after,
                    error: Error::Network("reset".into())
                }]
            )
        );
    }

    #[tokio::test]
    async fn a_login_refused_without_a_response_code_is_retried_after_a_minute() {
        let locked = Err(Error::Auth("unable to lock maildrop".into()));
        let watched = watch(vec![locked], false).await;
        assert_eq!(
            (within_jitter(&watched.sleeps, &[MINUTE]), watched.error),
            (true, Error::Auth("[AUTH] refused".into()))
        );
    }

    #[tokio::test]
    async fn a_second_refusal_without_a_response_code_in_a_row_stops_the_watcher() {
        let refused = || Err(Error::Auth("invalid password".into()));
        let watched = watch(vec![refused(), refused()], false).await;
        assert_eq!(
            (
                within_jitter(&watched.sleeps, &[MINUTE]),
                watched.error,
                watched.pacing.needs_password()
            ),
            (true, Error::Auth("invalid password".into()), true)
        );
    }

    #[tokio::test]
    async fn a_refusal_without_a_response_code_after_a_good_poll_is_retried_again() {
        let log = Log::default();
        let refused = || Err(Error::Auth("unable to lock maildrop".into()));
        let sessions = vec![refused(), Ok(FakePop3::new(&log, &["a"])), refused()];
        let watched = watch(sessions, false).await;
        let (first, poll, last) = (watched.sleeps[0], watched.sleeps[1], watched.sleeps[2]);
        assert!(
            watched.sleeps.len() == 3
                && within_jitter(&[first, last], &[MINUTE, MINUTE])
                && poll == POLL_INTERVAL,
            "{:?}",
            watched.sleeps
        );
    }

    #[tokio::test]
    async fn a_pause_held_from_before_is_waited_out_before_connecting() {
        let mut pacing = Pacing::default();
        let held = pacing.failed(
            &Error::Busy {
                reason: "[IN-USE] locked".into(),
                wait: None,
            },
            Instant::now(),
        );
        let log = Log::default();
        let watched = watch_paced(vec![Ok(FakePop3::new(&log, &["a"]))], false, pacing).await;
        assert!(
            watched.sleeps.len() == 2 && watched.sleeps[0] <= held && watched.sleeps[0] > held - SECOND,
            "{:?}",
            watched.sleeps
        );
    }
}
