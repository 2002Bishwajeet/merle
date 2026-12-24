use std::time::SystemTime;

use engine::{Error, Pacing, Query, ServerSearch};

use super::*;
use crate::worker::{WAKE_CHECK, stopped};
use crate::{Download, Status, Worker, wait_for};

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
