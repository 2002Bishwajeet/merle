use std::time::SystemTime;

use engine::{Error, Pacing, Query, ServerSearch, Wake};

use super::*;
use crate::worker::{WAKE_CHECK, Wakes, next_check, next_wake, stopped};
use crate::{Download, Report, Status, Worker, wait_for};

#[test]
fn a_far_off_time_is_waited_for_a_little_at_a_time() {
    let tomorrow = SystemTime::now() + Duration::from_secs(9 * 3600);
    assert_eq!(wait_for(tomorrow), WAKE_CHECK);
    assert_eq!(
        wait_for(SystemTime::now() - Duration::from_secs(1)),
        Duration::ZERO
    );
}

#[test]
fn sync_stopped_by_a_refused_password_asks_for_the_password_again() {
    let refused = Error::Auth("NO [AUTHENTICATIONFAILED]".into());
    let mut pacing = Pacing::default();
    pacing.failed(&refused, std::time::Instant::now());
    let other = Error::Store("disk full".into());
    assert_eq!(
        [stopped(&refused, &pacing), stopped(&other, &Pacing::default())],
        [Status::LoginRefused, Status::Stopped("store: disk full".into())]
    );
}

#[test]
fn a_sync_is_asked_for_everything_first_then_each_mailbox_once() {
    let mailbox = |name: &str| Wake::Mailbox(name.into());
    let wakes = Wakes::default();
    for wake in [
        Wake::Replay,
        mailbox("Sent"),
        mailbox("Junk"),
        Wake::Everything,
        mailbox("Sent"),
        Wake::Replay,
    ] {
        wakes.ask(wake);
    }
    let busy = wakes.taken();
    wakes.ask(mailbox("Sent"));
    assert_eq!(
        (busy, wakes.taken()),
        (
            vec![Wake::Everything, mailbox("Sent"), mailbox("Junk")],
            vec![mailbox("Sent")]
        )
    );
}

#[test]
fn only_a_check_for_new_mail_is_reported_when_the_sync_gets_to_it() {
    let wakes = Wakes::default();
    let runtime = runtime();
    let (reports, mut reported) = tokio::sync::mpsc::unbounded_channel();
    let mut next = |wake: Wake| {
        wakes.ask(wake);
        let next = runtime.block_on(next_wake(&wakes, AccountId(1), &reports));
        (
            next,
            matches!(reported.try_recv(), Ok(Report::Checking(AccountId(1)))),
        )
    };
    let sent = Wake::Mailbox("Sent".into());
    assert_eq!(
        [next(Wake::Replay), next(sent.clone()), next(Wake::Everything)],
        [(Wake::Replay, false), (sent, false), (Wake::Everything, true)]
    );
}

#[test]
fn only_a_check_for_new_mail_ends_a_pop3_wait() {
    let wakes = Wakes::default();
    let (reports, _reported) = tokio::sync::mpsc::unbounded_channel();
    let ended = |wake: Wake| {
        wakes.ask(wake);
        let waiting = next_check(&wakes, AccountId(1), &reports);
        runtime().block_on(async {
            tokio::time::timeout(Duration::from_millis(50), waiting)
                .await
                .is_ok()
        })
    };
    assert_eq!(
        [Wake::Replay, Wake::Mailbox("Sent".into()), Wake::Everything].map(ended),
        [false, false, true]
    );
}

#[test]
fn a_stopped_worker_is_gone_and_answers_no_downloads() {
    let (directory, profile, _store, submission) = handed_over();
    let runtime = runtime();
    let (reports, _reported) = tokio::sync::mpsc::unbounded_channel();
    let login = login(&out_of_reach(submission.account), &profile);
    let worker = Worker::start(
        &runtime,
        login,
        Smtp::new,
        (profile.database, profile.key),
        reports,
    );
    let downloads = worker.downloads();
    let download = Download {
        account: AccountId(1),
        message: MessageId(1),
        attachment: agenda(),
        to: directory.path().join("agenda.csv"),
        transfer: Arc::default(),
    };
    let answer = runtime.block_on(async {
        worker.stop().await;
        downloads.file(download).await
    });
    assert!(answer.is_none(), "{answer:?}");
}

#[test]
fn a_server_search_out_of_reach_ends_in_a_network_error() {
    let (_directory, profile, _store, submission) = handed_over();
    let login = login(&out_of_reach(submission.account), &profile);
    let search = ServerSearch::new(login.account.id, &Query::parse("invoice"), &[]);
    let (_search, page) = runtime().block_on(login.next_page(search));
    assert!(matches!(page, Err(Error::Network(_))), "{page:?}");
}
