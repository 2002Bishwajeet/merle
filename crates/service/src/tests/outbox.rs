use std::collections::VecDeque;
use std::time::SystemTime;

use engine::{Error, Transport};
use mail_store::Departure;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;

use super::*;
use crate::outbox::{SEND_TRIES, Sender, not_sent, send_drafts};
use crate::{NotSent, Report, Sending, Unprotected, approval, wait_for_rounds};

/// Answers each message with the next of its answers, then takes them all, keeping the
/// messages it was given.
#[derive(Default)]
struct FakeSmtp {
    answers: VecDeque<engine::Result<()>>,
    given: Vec<Vec<u8>>,
}

impl Transport for FakeSmtp {
    async fn send(
        &mut self,
        message: &engine::Outgoing,
        point_of_no_return: &mut (dyn FnMut() + Send),
    ) -> engine::Result<()> {
        self.given.push(message.message.clone());
        let answer = self.answers.pop_front().unwrap_or(Ok(()));
        if matches!(answer, Ok(()) | Err(Error::Uncertain(_))) {
            point_of_no_return();
        }
        answer
    }
}

/// Reports nobody listens to.
fn unheard() -> UnboundedSender<Report> {
    unbounded_channel().0
}

/// What became of the [`handed_over`] draft in a round for each of `answers` from the SMTP
/// server, the store afterwards, and the Message-IDs the server was given.
pub(super) fn delivered(answers: Vec<engine::Result<()>>) -> (TempDir, Store, Vec<Sending>, Vec<String>) {
    let (directory, _profile, store, submission) = handed_over();
    let (directory, store, outcomes, given) = delivered_by(directory, store, &submission, answers);
    let ids = given
        .iter()
        .map(|message| engine::message_id(message).unwrap_or_default())
        .collect();
    (directory, store, outcomes, ids)
}

/// [`delivered`], submitting as `submission` says, with the messages the server was given.
fn delivered_by(
    directory: TempDir,
    mut store: Store,
    submission: &Submission,
    answers: Vec<engine::Result<()>>,
) -> (TempDir, Store, Vec<Sending>, Vec<Vec<u8>>) {
    let server = FakeServer::new("demo1@example.org", "secret");
    server.add_mailbox("Sent", Some(MailboxRole::Sent));
    let rounds = answers.len();
    let mut smtp = FakeSmtp {
        answers: answers.into(),
        ..FakeSmtp::default()
    };
    let mut sender = Sender::default();
    let outcomes = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(async {
            let mut imap = server.session();
            imap.login("demo1@example.org", "secret").await.unwrap();
            let mut outcomes = Vec::new();
            for _ in 0..rounds {
                let drafts = store.drafts_to_send(submission.account.id).unwrap();
                let round = sender
                    .deliver(&mut store, submission, &mut imap, &mut smtp, drafts, &unheard())
                    .await;
                outcomes.extend(round.into_iter().map(|(_, outcome)| outcome));
            }
            outcomes
        });
    (directory, store, outcomes, smtp.given)
}

#[test]
fn an_agent_kept_attachment_is_sent_byte_for_byte() {
    let (directory, _profile, mut store, submission) = handed_over();
    let data: Vec<u8> = b"%PDF-1.7\n"
        .iter()
        .copied()
        .chain((0..=255).cycle().take(3 << 20))
        .collect();
    let mut draft = store.draft(41).unwrap().unwrap();
    draft.attachments = vec![engine::AttachedFile {
        path: String::new(),
        name: "q1.pdf".into(),
        size: data.len() as u64,
        kept: Some(store.keep_file("application/pdf", data.as_slice()).unwrap()),
    }];
    store.put_draft(&draft).unwrap();
    let (_directory, _store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
    let sent = mail_mime::parse(&given[0]);
    let files: Vec<_> = sent
        .attachments
        .iter()
        .map(|file| {
            (
                file.name.clone(),
                mail_mime::part_content(&given[0], &file.part) == Some(data.clone()),
            )
        })
        .collect();
    assert_eq!(
        (outcomes, files),
        (vec![Sending::Sent], vec![(Some("q1.pdf".to_owned()), true)])
    );
}

#[test]
fn an_answer_to_an_invitation_leaves_as_an_itip_reply() {
    let (directory, _profile, mut store, submission) = handed_over();
    let asked = mail_mime::parse(include_bytes!(
        "../../../mime/tests/corpus/34-invitation-google.eml"
    ));
    let identity = submission.account.identities.default_identity();
    let answer = mail_mime::Draft::attendance(
        asked.invitation.as_deref().unwrap(),
        &asked.envelope,
        false,
        &identity,
        engine::Attendance::Accepted,
        SystemTime::now(),
    )
    .unwrap();
    let [reply] = answer.attachments.as_slice() else {
        panic!("one calendar: {:?}", answer.attachments);
    };
    let mut draft = store.draft(41).unwrap().unwrap();
    draft.to = answer.to;
    draft.text = answer.text;
    draft.attachments = vec![engine::AttachedFile {
        path: String::new(),
        name: reply.name.clone(),
        size: reply.data.len() as u64,
        kept: Some(
            store
                .keep_file(&reply.content_type, reply.data.as_slice())
                .unwrap(),
        ),
    }];
    store.put_draft(&draft).unwrap();
    let (_directory, _store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
    let written = String::from_utf8_lossy(&given[0]);
    assert!(
        written.contains("Content-Type: text/calendar; method=REPLY"),
        "{written}"
    );
    assert!(!written.contains("multipart/mixed"), "{written}");
    let sent = mail_mime::parse(&given[0]);
    let part = mail_mime::part_content(&given[0], &sent.attachments[0].part);
    assert_eq!(
        (outcomes, sent.envelope.to, part),
        (vec![Sending::Sent], draft.to, Some(reply.data.clone()))
    );
}

#[test]
fn a_send_that_fails_is_given_back() {
    let (_directory, _profile, mut store, submission) = handed_over();
    let mut draft = LocalDraft {
        to: vec![person("grace@example.org")],
        ..LocalDraft::new(0, submission.account.id, person("demo1@example.org"))
    };
    let send = store
        .ask_to_send(&mut draft, "claude-code", SystemTime::now())
        .unwrap()
        .unwrap();
    store.decide_agent_send(send, true).unwrap();
    let draft = store.draft(draft.id).unwrap().unwrap();
    not_sent(&mut store, draft, Error::Rejected("no".into()).into());
    assert_eq!(
        store.agent_send(send).unwrap().map(|send| send.state),
        Some(mail_store::AgentSendState::Returned)
    );
}

/// The [`handed_over`] store with nothing in it to send but an agent's send with an attachment, which the owner
/// approved, and the send.
fn approved() -> (TempDir, Store, Submission, u64) {
    let (directory, _profile, mut store, submission) = handed_over();
    store.remove_draft(41).unwrap();
    let key = mail_store::TokenKey::new(Key::from_bytes([7; 32]));
    let now = SystemTime::now();
    let (grant, _) = store.create_local_token("notes", &["send"], &key, now).unwrap();
    let kept = store.keep_file("text/csv", &b"a,b"[..]).unwrap();
    let mut draft = LocalDraft {
        to: vec![person("grace@example.org")],
        bcc: vec![person("joan@example.org")],
        subject: "Lunch".into(),
        attachments: vec![engine::AttachedFile {
            path: String::new(),
            name: "menu.csv".into(),
            size: 3,
            kept: Some(kept),
        }],
        ..LocalDraft::new(0, submission.account.id, person("demo1@example.org"))
    };
    let digest = approval::digest(&approval::built(&store, &draft).unwrap(), &draft);
    let by = mail_store::AskedBy {
        grant,
        client: "claude-code",
        source: "192.0.2.1",
    };
    let send = store.queue_send(&mut draft, by, &digest, now).unwrap().unwrap();
    assert!(store.approve_send(send, &digest, now).unwrap());
    (directory, store, submission, send)
}

#[test]
fn an_approved_send_leaves_as_it_was_approved() {
    let (directory, store, submission, send) = approved();
    let (_directory, store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
    assert_eq!((outcomes, given.len()), (vec![Sending::Sent], 1));
    let send = store.queued_send(send, SystemTime::now()).unwrap().unwrap();
    assert_eq!(send.state, mail_store::AgentSendState::Sent);
}

#[test]
fn a_send_the_server_does_not_confirm_is_not_told_as_sent() {
    let (directory, store, submission, send) = approved();
    let lost = Err(Error::Uncertain("gone".into()));
    let (_directory, store, _, _) = delivered_by(directory, store, &submission, vec![lost]);
    let send = store.queued_send(send, SystemTime::now()).unwrap().unwrap();
    assert_eq!(send.state, mail_store::AgentSendState::Unconfirmed);
}

#[test]
fn a_send_changed_after_its_approval_is_refused() {
    let changes: [fn(&mut Store, &mut LocalDraft); 3] = [
        |_, draft| draft.text.replace(0..0, &"!".into()),
        |_, draft| draft.bcc = vec![person("eve@example.org")],
        |store, draft| {
            let other = store.keep_file("text/csv", &b"a,c"[..]).unwrap();
            draft.attachments[0].kept = Some(other);
        },
    ];
    for change in changes {
        let (directory, mut store, submission, send) = approved();
        let id = store.queued_send(send, SystemTime::now()).unwrap().unwrap().draft;
        let mut draft = store.draft(id).unwrap().unwrap();
        change(&mut store, &mut draft);
        store.put_draft(&draft).unwrap();
        store.hand_over(id, None).unwrap();
        let (_directory, store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
        assert!(given.is_empty());
        assert!(
            matches!(
                &*outcomes,
                [Sending::Failed {
                    why: NotSent::NotApproved,
                    ..
                }]
            ),
            "{outcomes:?}"
        );
        let send = store.queued_send(send, SystemTime::now()).unwrap().unwrap();
        assert_eq!(send.state, mail_store::AgentSendState::Returned);
    }
}

#[test]
fn a_changed_send_that_can_not_go_back_in_the_drafts_is_still_refused() {
    let (directory, mut store, submission, send) = approved();
    let queued = |store: &Store| store.queued_send(send, SystemTime::now()).unwrap().unwrap();
    let mut draft = store.draft(queued(&store).draft).unwrap().unwrap();
    draft.text.replace(0..0, &"!".into());
    store.put_draft(&draft).unwrap();
    store.hand_over(draft.id, None).unwrap();
    draft.account = engine::AccountId(99);
    not_sent(&mut store, draft, NotSent::NotApproved);
    assert_eq!(queued(&store).state, mail_store::AgentSendState::Approved);

    let (_directory, store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
    assert!(given.is_empty());
    assert!(matches!(&*outcomes, [Sending::Failed { .. }]), "{outcomes:?}");
    assert_eq!(queued(&store).state, mail_store::AgentSendState::Returned);
}

/// Whether the draft is still in the store and handed over, and who is suggested.
fn afterwards(store: &Store) -> (Option<bool>, Vec<String>) {
    let draft = store.draft(41).unwrap().map(|draft| draft.sending);
    let suggested = ["tess", "bea"]
        .into_iter()
        .flat_map(|prefix| store.suggest(prefix, 1).unwrap())
        .map(|address| address.email)
        .collect();
    (draft, suggested)
}

#[test]
fn sent_mail_leaves_the_drafts_and_its_recipients_bcc_included_are_suggested() {
    let (_directory, store, outcomes, _) = delivered(vec![Ok(())]);
    assert_eq!(
        (outcomes, afterwards(&store)),
        (
            vec![Sending::Sent],
            (None, vec!["tess@example.net".into(), "bea@example.net".into()])
        )
    );
}

#[test]
fn refused_mail_goes_back_to_the_drafts_and_suggests_nobody() {
    let refused = Err(Error::Rejected("550 no such user".into()));
    let (_directory, store, outcomes, _) = delivered(vec![refused]);
    assert_eq!(
        (outcomes, afterwards(&store)),
        (
            vec![notes_failed(Error::Rejected("550 no such user".into()).into())],
            (Some(false), Vec::new())
        )
    );
}

fn notes_failed(why: NotSent) -> Sending {
    let subject = "Notes".into();
    Sending::Failed { subject, why }
}

fn notes_unconfirmed() -> Sending {
    let subject = "Notes".into();
    Sending::Unconfirmed { subject }
}

#[test]
fn mail_whose_answer_was_lost_goes_back_to_the_drafts_and_is_not_sent_again() {
    let lost = Err(Error::Uncertain("connection reset".into()));
    let (_directory, store, outcomes, given) = delivered(vec![lost, Ok(())]);
    assert_eq!(
        (outcomes, given.len(), afterwards(&store).0),
        (vec![notes_unconfirmed()], 1, Some(false))
    );
}

#[test]
fn mail_the_sender_stopped_on_after_its_data_ended_is_reported_and_not_sent_again() {
    let (_directory, profile, mut store, submission) = handed_over();
    store
        .take_drafts_due(submission.account.id, SystemTime::now())
        .unwrap();
    store.set_uncertain(41, true).unwrap();
    let login = login(&submission.account, &profile);
    let outcomes = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(Sender::default().round(
            &mut store,
            (&profile.database, &profile.key),
            &login,
            &submission,
            &unheard(),
        ));
    assert_eq!(
        (outcomes, afterwards(&store).0),
        (vec![(41, notes_unconfirmed())], Some(false))
    );
}

#[test]
fn perf_quitting_stops_waiting_once_a_worker_without_a_store_ends_its_round_or_a_worker_is_gone() {
    let (directory, profile, _store, submission) = handed_over();
    let login = login(&submission.account, &profile);
    let wake = Notify::new();
    let (reports, _heard) = unbounded_channel();
    let (rounds, asked) = unbounded_channel();
    let (done, round) = oneshot::channel();
    rounds.send(done).unwrap();
    let (gone, never) = oneshot::channel();
    drop(gone);
    let no_store = directory.path().join("missing").join("mail.db");
    let waited = runtime().block_on(async {
        let started = Instant::now();
        tokio::select! {
            () = send_drafts(&login, &submission, &no_store, &profile.key, (&wake, asked), &reports) => {
                unreachable!("the sender runs until dropped")
            }
            () = wait_for_rounds(vec![round, never], Duration::from_secs(30)) => started.elapsed(),
        }
    });
    assert!(waited < Duration::from_secs(5), "{waited:?}");
}

#[test]
fn mail_due_while_the_store_cant_be_opened_is_tried_once_it_can() {
    let (directory, profile, store, submission) = handed_over();
    drop(store);
    let login = login(&out_of_reach(submission.account.clone()), &profile);
    let wake = Notify::new();
    let (reports, mut reported) = unbounded_channel();
    let (rounds, asked) = unbounded_channel();
    let (done, failed_round) = oneshot::channel();
    rounds.send(done).unwrap();
    let missing = directory.path().join("missing");
    let database = missing.join("mail.db");
    let clock = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    let outcomes = clock.block_on(async {
        let tried = async {
            failed_round.await.unwrap();
            std::fs::create_dir(&missing).unwrap();
            std::fs::rename(&profile.database, &database).unwrap();
            loop {
                if let Report::Sending(_, outcomes) = reported.recv().await.unwrap() {
                    return outcomes;
                }
            }
        };
        tokio::select! {
            () = send_drafts(&login, &submission, &database, &profile.key, (&wake, asked), &reports) => {
                unreachable!("the sender runs until dropped")
            }
            outcomes = tokio::time::timeout(Duration::from_secs(3600), tried) => outcomes,
        }
    });
    assert_eq!(outcomes, Ok(vec![(41, Sending::Waiting)]));
}

#[test]
fn mail_goes_to_the_accounts_stored_smtp_server() {
    let (directory, _profile, mut store, submission) = handed_over();
    let account = Account {
        smtp: SmtpServer {
            host: "outgoing.example.net".into(),
            port: 2525,
            tls: TlsMode::StartTls,
            username: "demo1".into(),
        },
        ..submission.account
    };
    store.save_account(&account).unwrap();
    let account = store
        .accounts()
        .unwrap()
        .into_iter()
        .find(|found| found.id == account.id);
    let submission = Submission {
        account: account.unwrap(),
        ..submission
    };
    let deferred = Err(Error::Deferred("452 too many recipients".into()));
    let (_directory, _store, outcomes, _) =
        delivered_by(directory, store, &submission, vec![deferred; SEND_TRIES as usize]);
    assert_eq!(
        outcomes.last(),
        Some(&notes_failed(NotSent::NotTaken {
            host: "outgoing.example.net".into(),
            port: 2525,
            tries: SEND_TRIES,
        }))
    );
}

#[test]
fn mail_the_smtp_server_keeps_not_taking_waits_counted_then_goes_back_to_the_drafts() {
    let deferred = Err(Error::Deferred("452 too many recipients".into()));
    let (_directory, store, outcomes, _) = delivered(vec![deferred; SEND_TRIES as usize]);
    let mut expected = vec![Sending::Waiting; SEND_TRIES as usize - 1];
    expected.push(notes_failed(NotSent::NotTaken {
        host: "smtp.example.org".into(),
        port: 465,
        tries: SEND_TRIES,
    }));
    assert_eq!(
        (outcomes, afterwards(&store)),
        (
            expected,
            (
                Some(false),
                vec!["tess@example.net".into(), "bea@example.net".into()]
            )
        )
    );
}

#[test]
fn mail_sent_after_waiting_goes_out_as_the_message_whose_recipients_were_counted() {
    let deferred = Err(Error::Deferred("451 try again later".into()));
    let (_directory, mut store, outcomes, given) = delivered(vec![deferred, Ok(())]);
    let counted_again = store.record_sent(&given[1], &[person("late@example.net")], SystemTime::now());
    assert_eq!(
        (
            outcomes,
            given[0] == given[1],
            counted_again.is_ok(),
            store.suggest("late", 1).unwrap()
        ),
        (vec![Sending::Waiting, Sending::Sent], true, true, Vec::new())
    );
}

#[test]
fn mail_sent_while_the_server_is_out_of_reach_waits_with_its_recipients_suggested() {
    let (_directory, profile, mut store, submission) = handed_over();
    let login = login(&out_of_reach(submission.account.clone()), &profile);
    let mut sender = Sender::default();
    let outcomes = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(sender.round(
            &mut store,
            (&profile.database, &profile.key),
            &login,
            &submission,
            &unheard(),
        ));
    assert_eq!(
        (outcomes, afterwards(&store)),
        (
            vec![(41, Sending::Waiting)],
            (
                Some(true),
                vec!["tess@example.net".into(), "bea@example.net".into()]
            )
        )
    );
    assert_eq!(store.known_senders().unwrap(), []);
}

/// What a round with the server out of reach makes of the drafts handed over.
fn offline_round(
    sender: &mut Sender,
    store: &mut Store,
    submission: &Submission,
    profile: &Profile,
) -> Vec<(u64, Sending)> {
    let login = login(&out_of_reach(submission.account.clone()), profile);
    runtime().block_on(sender.round(
        store,
        (&profile.database, &profile.key),
        &login,
        submission,
        &unheard(),
    ))
}

/// Delivers the drafts handed over through `smtp`, as a round that reached both servers does.
fn online_round(sender: &mut Sender, store: &mut Store, submission: &Submission, smtp: &mut FakeSmtp) {
    let server = FakeServer::new("demo1@example.org", "secret");
    server.add_mailbox("Sent", Some(MailboxRole::Sent));
    let drafts = store.drafts_to_send(submission.account.id).unwrap();
    on_server(&server, async |imap| {
        sender
            .deliver(store, submission, imap, smtp, drafts, &unheard())
            .await
    });
}

fn departures(store: &Store) -> Vec<(u64, Departure)> {
    let listed = store.scheduled_drafts().unwrap();
    listed.into_iter().map(|(draft, goes)| (draft.id, goes)).collect()
}

#[test]
fn mail_sent_out_of_reach_of_the_server_is_listed_until_it_is_sent() {
    let (_directory, profile, mut store, submission) = handed_over();
    let mut sender = Sender::default();
    offline_round(&mut sender, &mut store, &submission, &profile);
    let waiting = departures(&store);
    online_round(&mut sender, &mut store, &submission, &mut FakeSmtp::default());
    assert_eq!(
        (waiting, departures(&store)),
        (vec![(41, Departure::WhenOnline)], vec![])
    );
}

#[test]
fn mail_goes_out_with_the_signature_saved_after_the_worker_started() {
    let (directory, _profile, mut store, submission) = handed_over();
    let mut account = submission.account.clone();
    let signed = Identity {
        signature: "Ada".into(),
        ..account.identities.default_identity()
    };
    assert!(account.identities.replace("demo1@example.org", signed));
    store.save_account(&account).unwrap();
    let (_directory, _store, _, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
    let text = mail_mime::parse(&given[0]).text.unwrap_or_default();
    assert_eq!(text.replace("\r\n", "\n").trim_end(), "Here they are.\n-- \nAda");
}

#[test]
fn waiting_mail_edited_and_sent_again_goes_out_as_edited() {
    let (_directory, profile, mut store, submission) = handed_over();
    let mut edited = LocalDraft {
        id: 42,
        ..store.draft(41).unwrap().unwrap()
    };
    let mut sender = Sender::default();
    let mut smtp = FakeSmtp {
        answers: [Err(Error::Deferred("451 try again later".into()))].into(),
        ..FakeSmtp::default()
    };
    offline_round(&mut sender, &mut store, &submission, &profile);
    online_round(&mut sender, &mut store, &submission, &mut smtp);
    store.put_draft(&edited).unwrap();
    offline_round(&mut sender, &mut store, &submission, &profile);
    assert!(store.unsend(42).unwrap());
    edited.subject = "Better notes".into();
    edited.sending = false;
    store.put_draft(&edited).unwrap();
    store.hand_over(42, None).unwrap();
    offline_round(&mut sender, &mut store, &submission, &profile);
    online_round(&mut sender, &mut store, &submission, &mut smtp);
    let [first, untouched, changed] = smtp.given.as_slice() else {
        panic!("{} messages went out", smtp.given.len());
    };
    assert_eq!(
        (first == untouched, mail_mime::parse(changed).envelope.subject),
        (true, Some("Better notes".into()))
    );
}

/// Takes each message, noting whether its sending was reported before it came.
struct Announced {
    reports: UnboundedReceiver<Report>,
    announced: Vec<bool>,
}

impl Transport for Announced {
    async fn send(
        &mut self,
        _: &engine::Outgoing,
        point_of_no_return: &mut (dyn FnMut() + Send),
    ) -> engine::Result<()> {
        let report = self.reports.try_recv();
        self.announced.push(matches!(report, Ok(Report::Delivering)));
        point_of_no_return();
        Ok(())
    }
}

#[test]
fn mail_is_reported_on_its_way_before_the_server_is_given_it() {
    let (_directory, _profile, mut store, submission) = handed_over();
    let (reports, heard) = unbounded_channel();
    let mut smtp = Announced {
        reports: heard,
        announced: Vec::new(),
    };
    let server = FakeServer::new("demo1@example.org", "secret");
    let drafts = store.drafts_to_send(submission.account.id).unwrap();
    on_server(&server, async |imap| {
        Sender::default()
            .deliver(&mut store, &submission, imap, &mut smtp, drafts, &reports)
            .await
    });
    assert_eq!(smtp.announced, [true]);
}

#[test]
fn mail_can_be_taken_back_while_the_server_does_not_answer() {
    let (_directory, profile, mut store, submission) = handed_over();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let account = Account {
        host: "127.0.0.1".into(),
        port: silent.local_addr().unwrap().port(),
        ..submission.account.clone()
    };
    let login = login(&account, &profile);
    let (mut sender, reports) = (Sender::default(), unheard());
    let over = runtime().block_on(async {
        let round = sender.round(
            &mut store,
            (&profile.database, &profile.key),
            &login,
            &submission,
            &reports,
        );
        tokio::time::timeout(Duration::from_millis(200), round)
            .await
            .is_ok()
    });
    assert_eq!((over, store.unsend(41).unwrap()), (false, true));
}

#[test]
fn mail_that_cannot_be_encrypted_goes_back_to_the_drafts_and_nothing_is_sent() {
    let (directory, _profile, mut store, submission) = handed_over();
    let mut draft = store.draft(41).unwrap().unwrap();
    draft.encrypt = true;
    store.put_draft(&draft).unwrap();
    let (_directory, store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
    let no_key = Unprotected::NoSecretKey("demo1@example.org".into());
    assert_eq!(outcomes, [notes_failed(no_key.into())]);
    assert_eq!((given.len(), afterwards(&store)), (0, (Some(false), vec![])));
}

#[test]
fn mail_whose_file_is_gone_goes_back_to_the_drafts_and_nothing_is_sent() {
    let (directory, _profile, mut store, submission) = handed_over();
    let mut draft = store.draft(41).unwrap().unwrap();
    draft.attachments = vec![engine::AttachedFile {
        path: directory.path().join("gone").display().to_string(),
        name: "menu.pdf".into(),
        size: 8,
        kept: None,
    }];
    store.put_draft(&draft).unwrap();
    let (_directory, store, outcomes, given) = delivered_by(directory, store, &submission, vec![Ok(())]);
    let detail = std::io::Error::from_raw_os_error(2).to_string();
    let name = "menu.pdf".into();
    assert_eq!(
        (outcomes, given.len(), afterwards(&store).0),
        (
            vec![notes_failed(NotSent::FileUnread { name, detail })],
            0,
            Some(false)
        )
    );
}
