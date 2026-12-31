//! Who mail is from: the result of checking it, the senders the user knows, and the tiers (#173).

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Fixture, account, address, database, mailbox, message, open};
use engine::trust::{AccountTrust, AuthStatus, Authentication, KnownBy, Tier};
use engine::{AccountId, HeaderMarks, MailboxId, MailboxRole, MessageId, MessageSummary};
use mail_store::{MessageTrust, Store};

const BOB: &str = "bob@example.com";
const RAW: &[u8] = b"From: bob@example.com\r\nSubject: Hi\r\n\r\nHello\r\n";

fn day(n: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(20_000 + n) * 24 * 60 * 60
}

fn passed(domain: &str) -> Authentication {
    Authentication {
        status: AuthStatus::Pass,
        domain: Some(domain.into()),
        selector: Some("one".into()),
        algorithm: Some("rsa-sha256".into()),
    }
}

/// Stores `mail` in `mailbox` with its body, not checked yet.
fn stored(store: &mut Store, mailbox: MailboxId, mail: MessageSummary) -> MessageId {
    let id = store.add_messages(mailbox, &[mail]).unwrap()[0];
    store.save_body(id, RAW).unwrap();
    id
}

/// Mail from Bob that `found` came of, checked on day `n`.
fn from_bob(fixture: &mut Fixture, uid: u32, found: &Authentication) -> MessageId {
    let id = stored(&mut fixture.store, fixture.inbox, message(uid, "Hi"));
    fixture
        .store
        .save_authentication(id, found, day(uid.into()))
        .unwrap();
    id
}

fn known(store: &Store) -> Vec<(String, KnownBy)> {
    let known = store.known_senders().unwrap();
    known
        .into_iter()
        .map(|sender| (sender.address, sender.by))
        .collect()
}

fn sent_mailbox(store: &mut Store) -> MailboxId {
    let mut sent = mailbox("Sent");
    sent.role = Some(MailboxRole::Sent);
    store.save_mailbox(AccountId(1), &sent).unwrap()
}

/// What the user sent Bob as `uid`, an answer to `answers` if given.
fn to_bob(uid: u32, answers: Option<&str>) -> MessageSummary {
    let mut mail = message(uid, "Lunch");
    mail.envelope.from = vec![address("alice1@example.com")];
    mail.envelope.to = vec![address("Bob@Example.com")];
    mail.envelope.in_reply_to = answers.map(str::to_owned);
    mail
}

fn answer(uid: u32, to: u32) -> MessageSummary {
    let mut mail = message(uid, "Re: Lunch");
    mail.envelope.in_reply_to = Some(format!("{to}@example.com"));
    mail
}

#[test]
fn a_result_is_kept_with_its_signature_and_when_it_was_checked() {
    let mut fixture = open();
    let id = stored(&mut fixture.store, fixture.inbox, message(1, "Hi"));
    let store = &mut fixture.store;
    assert_eq!(store.trust(id).unwrap(), MessageTrust::default());
    assert_eq!(store.trust_due(AccountId(1), 9).unwrap(), [id]);

    let nothing = Authentication::default();
    store.save_authentication(id, &nothing, day(1)).unwrap();
    assert_eq!(store.trust_due(AccountId(1), 9).unwrap(), []);
    assert_eq!(store.trust(id).unwrap().checked_at, None);

    store
        .save_authentication(id, &passed("example.com"), day(2))
        .unwrap();
    let forged = Authentication::of(AuthStatus::Forged);
    store.save_authentication(id, &forged, day(3)).unwrap();
    store.save_body(id, RAW).unwrap();
    assert_eq!(store.trust_due(AccountId(1), 9).unwrap(), []);
    let kept = MessageTrust {
        tier: Tier::NewAuthenticated,
        authentication: passed("example.com"),
        checked_at: Some(day(2)),
    };
    assert_eq!(store.trust(id).unwrap(), kept);
}

#[test]
fn a_message_from_before_this_was_kept_can_be_checked() {
    let mut fixture = open();
    let id = stored(&mut fixture.store, fixture.inbox, message(1, "Hi"));
    database(&fixture)
        .execute("DELETE FROM auth_results", [])
        .unwrap();
    fixture
        .store
        .save_authentication(id, &passed("example.com"), day(1))
        .unwrap();
    assert_eq!(fixture.store.trust(id).unwrap().tier, Tier::NewAuthenticated);
}

#[test]
fn mail_from_before_its_header_was_kept_is_a_lists_or_a_machines_too() {
    use Tier::{KnownAuthenticated, NewAuthenticated, NewUnauthenticated, VerifiedKey};
    let from_a_list = "List-Id: Users <users.example.net>";
    let table = [
        ("X-Note: a", true, [KnownAuthenticated, VerifiedKey]),
        (from_a_list, false, [NewAuthenticated, NewAuthenticated]),
        (
            "Auto-Submitted: auto-replied",
            false,
            [NewUnauthenticated, NewUnauthenticated],
        ),
    ];
    for (field, answered, expected) in table {
        let mut fixture = open();
        let sent = sent_mailbox(&mut fixture.store);
        let (inbox, store) = (fixture.inbox, &mut fixture.store);
        store.add_messages(sent, &[to_bob(1, None)]).unwrap();
        let received = [answer(2, 1), message(3, "Hi")];
        let ids = store.add_messages(inbox, &received).unwrap();
        let raw = format!("From: {BOB}\r\n{field}\r\n\r\nHello\r\n");
        for &id in &ids {
            store.save_body(id, raw.as_bytes()).unwrap();
        }
        database(&fixture)
            .execute("UPDATE messages SET header_marks = NULL, list_id = NULL", [])
            .unwrap();
        let store = &mut fixture.store;
        let good = passed("example.com");
        store.save_authentication(ids[0], &good, day(2)).unwrap();
        assert_eq!(store.knows(BOB).unwrap(), answered, "{field}");
        store.know_sender(BOB, KnownBy::Added, day(3)).unwrap();
        store.pin_key(BOB, Some("AAAA")).unwrap();
        store.signed_by(ids[1], Some("AAAA")).unwrap();
        let tiers = [ids[0], ids[1]].map(|id| store.trust(id).unwrap().tier);
        assert_eq!(tiers, expected, "{field}");
    }
}

#[test]
fn mail_from_a_relay_platform_has_the_lowest_tier_whoever_signed_it() {
    let mut fixture = open();
    let mut mail = message(1, "Please sign");
    mail.envelope.from = vec![address("x@docusign.net")];
    let id = stored(&mut fixture.store, fixture.inbox, mail);
    fixture
        .store
        .save_authentication(id, &passed("docusign.net"), day(1))
        .unwrap();
    let kept = fixture.store.trust(id).unwrap();
    assert_eq!(kept.authentication, passed("docusign.net"));
    assert_eq!(kept.tier, Tier::NewUnauthenticated);
}

#[test]
fn a_tier_changes_only_with_the_profile() {
    let mut fixture = open();
    let nothing = Authentication::of(AuthStatus::Unverified);
    let signed = from_bob(&mut fixture, 1, &passed("example.com"));
    let unsigned = from_bob(&mut fixture, 2, &nothing);
    let on_a_list = {
        let mut mail = message(3, "Hi");
        mail.envelope.list_id = Some("users.example.net".into());
        stored(&mut fixture.store, fixture.inbox, mail)
    };
    let automatic = {
        let mut mail = message(4, "Away");
        mail.envelope.marks = HeaderMarks {
            automatic: true,
            ..HeaderMarks::default()
        };
        stored(&mut fixture.store, fixture.inbox, mail)
    };
    let store = &mut fixture.store;
    for id in [on_a_list, automatic] {
        store
            .save_authentication(id, &passed("example.com"), day(4))
            .unwrap();
    }
    let tiers =
        |store: &Store| [signed, unsigned, on_a_list, automatic].map(|id| store.trust(id).unwrap().tier);
    use Tier::{KnownAuthenticated, KnownMismatch, NewAuthenticated, NewUnauthenticated, VerifiedKey};
    let new = [
        NewAuthenticated,
        NewUnauthenticated,
        NewAuthenticated,
        NewUnauthenticated,
    ];
    assert_eq!(tiers(store), new);

    assert!(store.know_sender(BOB, KnownBy::Added, day(5)).unwrap());
    let known = [
        KnownAuthenticated,
        KnownMismatch,
        NewAuthenticated,
        NewUnauthenticated,
    ];
    assert_eq!(tiers(store), known);

    let signed_by = |store: &mut Store, signer| {
        store.signed_by(signed, signer).unwrap();
        store.trust(signed).unwrap().tier
    };
    assert_eq!(signed_by(store, None), KnownAuthenticated, "no key is verified");
    store.pin_key(BOB, Some("AAAA")).unwrap();
    assert_eq!(signed_by(store, None), KnownMismatch);
    assert_eq!(signed_by(store, Some("AAAA")), VerifiedKey);
    assert_eq!(signed_by(store, None), VerifiedKey, "it checked out before");
    assert_eq!(signed_by(store, Some("BBBB")), KnownMismatch);
    signed_by(store, Some("AAAA"));
    store.pin_key(BOB, Some("BBBB")).unwrap();
    assert_eq!(tiers(store), known, "the former key's mail isn't by someone else");
    store.pin_key(BOB, None).unwrap();
    assert_eq!(tiers(store), known);

    store.remove_known_sender(BOB).unwrap();
    assert_eq!(tiers(store), new);
    store.know_sender(BOB, KnownBy::Added, day(6)).unwrap();
    store.forget_contact(BOB).unwrap();
    assert_eq!(tiers(store), new);
}

#[test]
fn a_profile_keeps_its_domains_key_and_when_it_was_authenticated() {
    let mut fixture = open();
    from_bob(&mut fixture, 1, &passed("example.com"));
    from_bob(&mut fixture, 2, &passed("mail.example.com"));
    fixture.store.know_sender(BOB, KnownBy::Sent, day(3)).unwrap();
    let third = from_bob(&mut fixture, 3, &passed("news.example.com"));
    fixture.store.pin_key(BOB, Some("AAAA")).unwrap();

    let [bob] = &fixture.store.known_senders().unwrap()[..] else {
        panic!("Bob alone is known");
    };
    assert_eq!(bob.profile.domains, ["example.com", "mail.example.com"]);
    assert_eq!(bob.profile.key.as_deref(), Some("AAAA"));
    assert_eq!(
        (bob.first_authenticated, bob.last_authenticated),
        (Some(day(1)), Some(day(2)))
    );
    assert_eq!((bob.by, bob.since), (KnownBy::Sent, day(3)));
    assert_eq!(fixture.store.trust(third).unwrap().tier, Tier::KnownMismatch);
}

#[test]
fn older_history_counts_only_when_it_is_two_way() {
    type Mail = fn() -> MessageSummary;
    let bulk = || {
        let mut mail = answer(2, 1);
        mail.envelope.list_id = Some("users.example.net".into());
        mail
    };
    let elsewhere = || {
        let mut mail = to_bob(1, None);
        mail.envelope.to = vec![address("carol@example.com")];
        mail
    };
    let good = passed("example.com");
    let bad = Authentication::of(AuthStatus::Unverified);
    let table: [(&str, Mail, Mail, &Authentication, bool); 6] = [
        (
            "an answer to what the user wrote",
            || to_bob(1, None),
            || answer(2, 1),
            &good,
            true,
        ),
        (
            "an answer nothing vouches for",
            || to_bob(1, None),
            || answer(2, 1),
            &bad,
            false,
        ),
        (
            "mail that answers nothing",
            || to_bob(1, None),
            || message(2, "Hi"),
            &good,
            false,
        ),
        (
            "the user only replied",
            || to_bob(1, Some("0@example.com")),
            || answer(2, 1),
            &good,
            false,
        ),
        (
            "written to someone else",
            elsewhere,
            || answer(2, 1),
            &good,
            false,
        ),
        ("through a mailing list", || to_bob(1, None), bulk, &good, false),
    ];
    for (what, sent, received, found, expected) in table {
        for sent_first in [true, false] {
            let mut fixture = open();
            let mailbox = sent_mailbox(&mut fixture.store);
            let store = &mut fixture.store;
            if sent_first {
                store.add_messages(mailbox, &[sent()]).unwrap();
            }
            let id = stored(store, fixture.inbox, received());
            store.save_authentication(id, found, day(2)).unwrap();
            if !sent_first {
                store.add_messages(mailbox, &[sent()]).unwrap();
            }
            let bob = (BOB.to_owned(), KnownBy::Replied);
            assert_eq!(
                known(store),
                Vec::from_iter(expected.then_some(bob)),
                "{what}, {sent_first}"
            );
        }
    }
}

/// An agent's mail and an answer to mail without a Message-ID look like mail the user started.
#[test]
fn an_answer_to_mail_sent_from_here_makes_nobody_known() {
    for sent_first in [true, false] {
        let mut fixture = open();
        let mailbox = sent_mailbox(&mut fixture.store);
        let store = &mut fixture.store;
        store
            .record_sent("<1@example.com>", &[address(BOB)], day(1))
            .unwrap();
        if sent_first {
            store.add_messages(mailbox, &[to_bob(1, None)]).unwrap();
        }
        let id = stored(store, fixture.inbox, answer(2, 1));
        store
            .save_authentication(id, &passed("example.com"), day(2))
            .unwrap();
        if !sent_first {
            store.add_messages(mailbox, &[to_bob(1, None)]).unwrap();
        }
        assert_eq!(known(store), [], "{sent_first}");
    }
}

#[test]
fn mail_in_the_inbox_that_says_it_is_from_the_user_makes_nobody_known() {
    let mut fixture = open();
    let id = stored(&mut fixture.store, fixture.inbox, answer(2, 1));
    fixture
        .store
        .save_authentication(id, &passed("example.com"), day(1))
        .unwrap();
    fixture
        .store
        .add_messages(fixture.inbox, &[to_bob(1, None)])
        .unwrap();
    let later = from_bob(&mut fixture, 3, &Authentication::default());
    fixture
        .store
        .save_authentication(later, &passed("example.com"), day(3))
        .unwrap();
    assert_eq!(known(&fixture.store), []);
}

#[test]
fn a_removed_sender_comes_back_only_by_hand() {
    let mut fixture = open();
    let store = &mut fixture.store;
    assert!(
        store
            .know_sender(" Bob@Example.com ", KnownBy::Sent, day(1))
            .unwrap()
    );
    store.remove_known_sender(BOB).unwrap();
    assert!(!store.know_sender(BOB, KnownBy::Sent, day(2)).unwrap());
    assert_eq!(known(store), []);
    assert!(store.know_sender(BOB, KnownBy::Added, day(3)).unwrap());
    assert_eq!(known(store), [(BOB.to_owned(), KnownBy::Added)]);
    // One the user never knew, as whom an unsubscribe mail goes to.
    store.remove_known_sender("x@example.net").unwrap();
    assert!(!store.know_sender("x@example.net", KnownBy::Sent, day(4)).unwrap());
    assert_eq!(store.suggest("x@", 5).unwrap(), []);
}

#[test]
fn an_answer_makes_nobody_known_whom_the_user_forgot() {
    for removed in [true, false] {
        let mut fixture = open();
        let sent = sent_mailbox(&mut fixture.store);
        let store = &mut fixture.store;
        store.add_messages(sent, &[to_bob(1, None)]).unwrap();
        if removed {
            store.remove_known_sender(BOB).unwrap();
        }
        store.forget_contact(BOB).unwrap();
        let id = stored(store, fixture.inbox, answer(2, 1));
        store
            .save_authentication(id, &passed("example.com"), day(2))
            .unwrap();
        assert_eq!((known(store), store.suggest("bob", 5).unwrap()), (vec![], vec![]));

        // Writing to him again does, unless he was removed.
        store
            .record_sent("3@example.com", &[address(BOB)], day(3))
            .unwrap();
        assert_eq!(
            store.know_sender(BOB, KnownBy::Sent, day(3)).unwrap(),
            !removed,
            "{removed}"
        );
        assert!(store.know_sender(BOB, KnownBy::Added, day(4)).unwrap());
    }
}

#[test]
fn the_user_a_mailing_list_and_a_machine_are_never_known() {
    let mut fixture = open();
    let mut mail = message(1, "Hi");
    mail.envelope.list_id = Some("users.example.net".into());
    stored(&mut fixture.store, fixture.inbox, mail);
    let store = &mut fixture.store;
    for address in ["alice1@example.com", "users@example.net", "no-reply@example.com"] {
        for by in [KnownBy::Sent, KnownBy::Added] {
            assert!(!store.know_sender(address, by, day(1)).unwrap(), "{address}");
        }
    }
    assert!(
        !store
            .know_sender("support@example.com", KnownBy::Sent, day(1))
            .unwrap()
    );
    assert!(
        store
            .know_sender("support@example.com", KnownBy::Added, day(1))
            .unwrap()
    );
}

#[test]
fn no_server_is_trusted_until_the_user_says_so() {
    let mut fixture = open();
    let unchecked = from_bob(&mut fixture, 1, &Authentication::default());
    from_bob(&mut fixture, 2, &passed("example.com"));
    let store = &mut fixture.store;
    store.save_account(&account(2)).unwrap();
    assert_eq!(
        store.account_trust(AccountId(1)).unwrap(),
        AccountTrust::default()
    );
    let trust = AccountTrust {
        authserv_ids: vec!["mx.example.com".into(), "mx2.example.com".into()],
        lookups: true,
    };
    store.set_account_trust(AccountId(1), &trust).unwrap();
    assert_eq!(store.account_trust(AccountId(1)).unwrap(), trust);
    assert_eq!(
        store.account_trust(AccountId(2)).unwrap(),
        AccountTrust::default()
    );
    assert_eq!(store.trust_due(AccountId(1), 9).unwrap(), [unchecked]);
}

#[test]
fn stored_mail_is_looked_at_again_once_the_account_trusts_more() {
    let mut fixture = open();
    let nothing = Authentication::default();
    let mail: Vec<_> = (1..=5).map(|uid| from_bob(&mut fixture, uid, &nothing)).collect();
    from_bob(&mut fixture, 6, &passed("example.com"));
    fixture
        .store
        .add_messages(fixture.inbox, &[message(7, "No body yet")])
        .unwrap();
    // As mail stored before any of this was kept.
    database(&fixture)
        .execute("DELETE FROM auth_results WHERE message_id = ?1", [mail[1].0])
        .unwrap();
    let store = &mut fixture.store;
    let account = AccountId(1);
    let trusting = |servers: &[&str], lookups| AccountTrust {
        authserv_ids: servers.iter().map(|&id| id.to_owned()).collect(),
        lookups,
    };
    let looked_at = |store: &mut Store| {
        let mut batches = Vec::new();
        loop {
            let due = store.trust_due(account, 2).unwrap();
            if due.is_empty() {
                return batches;
            }
            assert_eq!(store.trust_due(account, 2).unwrap(), due, "due until looked at");
            for &message in &due {
                store.save_authentication(message, &nothing, day(9)).unwrap();
            }
            batches.push(due);
        }
    };
    assert_eq!(looked_at(store), [] as [Vec<MessageId>; 0]);
    let all = [vec![mail[4], mail[3]], vec![mail[2], mail[1]], vec![mail[0]]];
    for more in [
        trusting(&["mx.example.com"], false),
        trusting(&["mx.example.com"], true),
    ] {
        store.set_account_trust(account, &more).unwrap();
        assert_eq!(looked_at(store), all, "{more:?}");
    }
    store.set_account_trust(account, &trusting(&[], true)).unwrap();
    assert_eq!(looked_at(store), [] as [Vec<MessageId>; 0], "it trusts less");

    // A change halfway starts over.
    store
        .set_account_trust(account, &trusting(&["mx.example.net"], true))
        .unwrap();
    for message in store.trust_due(account, 2).unwrap() {
        store.save_authentication(message, &nothing, day(9)).unwrap();
    }
    store
        .set_account_trust(account, &trusting(&["mx.example.com"], true))
        .unwrap();
    assert_eq!(looked_at(store), all);
}

#[test]
fn a_server_id_is_suggested_once_many_senders_and_the_own_domain_have_it() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let mx = ["mx.example.com".to_owned()];
    let see = |store: &mut Store, domain: &str| store.saw_server_ids(AccountId(1), &mx, domain).unwrap();
    // More than are kept for one server, before any mail from the user's own domain.
    for n in 0..60 {
        see(store, &format!("sender{n}.example"));
        see(store, "sender0.example");
    }
    assert_eq!(store.suggested_server(AccountId(1)).unwrap(), None);
    see(store, "example.com");
    assert_eq!(
        store.suggested_server(AccountId(1)).unwrap().as_deref(),
        Some("mx.example.com")
    );
    let few = ["mx.example.net".to_owned()];
    store.saw_server_ids(AccountId(1), &few, "example.com").unwrap();
    let trust = AccountTrust {
        authserv_ids: mx.to_vec(),
        lookups: false,
    };
    store.set_account_trust(AccountId(1), &trust).unwrap();
    assert_eq!(store.suggested_server(AccountId(1)).unwrap(), None);
}

#[test]
fn a_record_from_the_dns_is_kept_for_a_week() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store
        .keep_txt_record("one._domainkey.example.com", "v=DKIM1; p=AA", day(1))
        .unwrap();
    let kept = |store: &Store, n| store.txt_record("one._domainkey.example.com", day(n)).unwrap();
    assert_eq!(
        (kept(store, 7).as_deref(), kept(store, 9)),
        (Some("v=DKIM1; p=AA"), None)
    );
    store
        .keep_txt_record("two._domainkey.example.com", "", day(9))
        .unwrap();
    let count =
        database(&fixture).query_row("SELECT count(*) FROM txt_records", [], |row| row.get::<_, u32>(0));
    assert_eq!(count.unwrap(), 1);
}
