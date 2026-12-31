use std::time::SystemTime;

use engine::{Error, Pacing, Query, ServerSearch, SyncEvent, Wake};
use tokio::sync::Notify;
use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::download::{Downloads, download_files, download_inline_images};
use crate::fetch::{BodyRequest, fetch_bodies};
use crate::inbox::{file_inbox, filter_inbox};
use crate::outbox::send_drafts;
use crate::senders::{SystemDns, check_senders};
use crate::worker::{IDLE_STORE, WAKE_CHECK, Wakes, next_check, next_wake, stopped};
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
        [Status::LoginRefused, Status::Stopped(other.clone().into())]
    );
}

#[test]
fn a_mailbox_another_app_reads_is_in_use_over_pop3_and_offline_over_imap() {
    let after = |error, pop3| {
        let after = Duration::from_secs(1);
        Status::after(&SyncEvent::Retrying { after, error }, pop3)
    };
    let busy = || Error::Busy {
        reason: "IN-USE".into(),
        wait: None,
    };
    assert_eq!(
        [
            after(busy(), true),
            after(busy(), false),
            after(Error::Certificate("expired".into()), true),
            Status::after(&SyncEvent::Watching, false),
            Status::after(
                &SyncEvent::TooLarge {
                    uidl: "1".into(),
                    size: 9
                },
                true
            ),
        ],
        [
            Some(Status::InUse),
            Some(Status::Offline),
            Some(Status::Untrusted),
            Some(Status::UpToDate),
            None,
        ]
    );
}

#[test]
fn an_account_syncs_until_its_older_mail_is_here() {
    let older = SyncEvent::HistoryProgress {
        mailbox: "INBOX".into(),
        stored: 12_000,
        total: 80_000,
    };
    assert_eq!(
        [SyncEvent::Live, older, SyncEvent::Watching].map(|event| Status::after(&event, false)),
        [Status::Syncing, Status::Syncing, Status::UpToDate].map(Some)
    );
}

#[test]
fn an_account_fails_since_its_first_failure_until_it_is_up_to_date() {
    let first = Some(SystemTime::now() - Duration::from_secs(60));
    assert_eq!(
        [Status::Offline, Status::Syncing, Status::UpToDate].map(|status| status.failing_since(first)),
        [first, first, None]
    );
    assert!(Status::Offline.failing_since(None).is_some());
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

/// SQLite deletes a database's log once its last connection closes, so the log tells whether any is open.
#[test]
fn idle_jobs_close_their_store_connections() {
    let (directory, profile, store, submission) = handed_over();
    drop(store);
    let account = submission.account.id;
    let login = login(&out_of_reach(submission.account.clone()), &profile);
    let keys = (profile.database.as_path(), &profile.key);
    let log = directory.path().join("mail.db-wal");
    let (reports, _reported) = unbounded_channel();
    let (_changes, changed) = unbounded_channel();
    let (_rounds, asked) = unbounded_channel();
    let (bodies, body_requests) = unbounded_channel();
    let (files, files_wanted) = unbounded_channel();
    let (inline, inline_wanted) = unbounded_channel();
    let (_senders, opened_messages) = unbounded_channel();
    let (due, wake, arrived) = (Notify::new(), Notify::new(), Notify::new());
    let downloads = Downloads { files, inline };
    let request = BodyRequest {
        message: MessageId(1),
        up_to: 1,
    };
    bodies.send(request).unwrap();
    let download = Download {
        account,
        message: MessageId(1),
        attachment: agenda(),
        to: directory.path().join("agenda.csv"),
        transfer: Arc::default(),
    };
    let jobs = async {
        tokio::join!(
            filter_inbox(account, Some(|| login.connect()), keys, changed, &wake, &reports),
            file_inbox(account, &login, keys, &due, &wake, &reports),
            fetch_bodies(account, &login, keys.0, keys.1, body_requests, &reports),
            check_senders(
                &login.account,
                keys,
                &SystemDns,
                opened_messages,
                &arrived,
                &reports
            ),
            download_files(&login, keys, files_wanted),
            download_inline_images(&login, keys, inline_wanted),
            send_drafts(&login, &submission, keys.0, keys.1, (&wake, asked), &reports),
        );
    };
    let clock = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    let open = clock.block_on(async {
        let watching = async {
            let images = vec![(0, agenda())];
            tokio::join!(downloads.file(download), downloads.inline(MessageId(1), images));
            let while_busy = log.exists();
            tokio::time::sleep(2 * IDLE_STORE).await;
            (while_busy, log.exists())
        };
        tokio::select! {
            _ = jobs => unreachable!("the jobs wait for more until their channels close"),
            open = watching => open,
        }
    });
    assert_eq!(open, (true, false));
}
