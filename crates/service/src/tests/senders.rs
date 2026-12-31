//! Who mail is from: messages signed here, checked with the DNS made up (#173).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use engine::trust::{AccountTrust, AuthStatus, KnownBy, Tier};
use engine::{Account, Answer, Attendance, Envelope, Flags, Mailbox, MailboxId, MessageSummary, Uid};
use mail_auth::AuthenticatedMessage;
use mail_auth::crypto::{DkimKey, Ed25519Key, RsaKey, Sha256, SigningKey as _};
use mail_auth::dkim::DkimSigner;
use mail_auth::dkim::generate::DkimKeyPair;
use mail_auth::headers::HeaderWriter as _;
use mail_parser::DateTime;
use mail_store::AGENT_DRAFTS;
use rsa::pkcs1::DecodeRsaPublicKey as _;
use rsa::pkcs8::EncodePublicKey as _;
use rustls::pki_types::PrivateKeyDer;
use tokio::sync::Notify;
use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::outbox::know_recipients;
use crate::senders::{Records, check, check_due, check_senders};
use crate::{Report, openpgp};

const BOB: &str = "bob@example.net";
const COVERED: [&str; 6] = ["From", "From", "To", "Subject", "Date", "Content-Type"];
const NOBODY: &str = "nobody answers";

/// A DNS that has `records` and notes what it is asked.
#[derive(Default)]
struct MadeUp {
    records: HashMap<String, String>,
    asked: Mutex<Vec<String>>,
}

impl MadeUp {
    fn with(records: &[(&str, &str)]) -> Self {
        let records = records
            .iter()
            .map(|&(name, record)| (name.to_owned(), record.to_owned()));
        Self {
            records: records.collect(),
            ..Self::default()
        }
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

impl Records for MadeUp {
    async fn txt(&self, name: &str) -> Option<String> {
        self.asked.lock().unwrap().push(name.to_owned());
        let found = self.records.get(name).cloned().unwrap_or_default();
        (found != NOBODY).then_some(found)
    }
}

/// A key of a domain, and the record it publishes for it.
struct DomainKey {
    private: DkimKeyPair,
    read: fn(&[u8]) -> DkimKey,
    record: String,
}

fn domain_key() -> DomainKey {
    let private = DkimKeyPair::generate_ed25519().unwrap();
    DomainKey {
        record: format!("v=DKIM1; k=ed25519; p={}", private.encoded_public_key()),
        private,
        read: |key| Ed25519Key::from_pkcs8_der(key).unwrap().into(),
    }
}

fn rsa_key() -> DomainKey {
    let private = DkimKeyPair::generate_rsa(1024).unwrap();
    let public = rsa::PublicKey::from_pkcs1_der(private.public_key()).unwrap();
    let public = public.to_public_key_der().unwrap();
    DomainKey {
        record: format!("v=DKIM1; p={}", BASE64_STANDARD.encode(public.as_bytes())),
        private,
        read: |key| {
            let key = PrivateKeyDer::Pkcs1(key.into());
            RsaKey::<Sha256>::from_key_der(key).unwrap().into()
        },
    }
}

impl DomainKey {
    fn key(&self) -> DkimKey {
        (self.read)(self.private.private_key())
    }

    fn sign(&self, domain: &str, headers: &[&str], whole: bool, message: &str) -> String {
        let signer = DkimSigner::from_key(self.key()).domain(domain).selector("one");
        let signature = signer.headers(headers.iter().copied()).body_length(!whole);
        let signature = signature.sign(message.as_bytes()).unwrap().to_header();
        format!("{signature}{message}")
    }

    /// The message from Bob, signed at the time `at` until `until`.
    fn sign_until(&self, at: u64, until: u64) -> String {
        let signed = self.sign("example.net", &COVERED, true, &from_bob());
        let (above, rest) = signed.split_once(" t=").unwrap();
        let (_, under) = rest.split_once(';').unwrap();
        self.signed_again(format!("{above} t={at}; x={until};{under}"))
    }

    /// `changed`, a message from Bob whose DKIM-Signature was changed, with the signature made anew.
    fn signed_again(&self, changed: String) -> String {
        let message = AuthenticatedMessage::parse(changed.as_bytes()).unwrap();
        let Some(covered) = message.canonicalized_dkim_headers() else {
            return changed;
        };
        let value = self.key().sign(covered.as_slice()).unwrap();
        let (above, _) = changed.split_once("b=").unwrap();
        format!("{above}b={};\r\n{}", BASE64_STANDARD.encode(value), from_bob())
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// The hop where a message came in at the time `at`.
fn came_in(at: u64) -> String {
    let at = DateTime::from_timestamp(at.cast_signed()).to_rfc822();
    format!("Received: from out.example.net by mx.example.org; {at}\r\n")
}

fn from(sender: &str, header: &str, body: &str) -> String {
    format!(
        "From: {sender}\r\nTo: demo1@example.org\r\nSubject: Hi\r\nDate: Tue, 01 Dec 2026 10:00:00 +0000\r\n\
         Content-Type: text/plain\r\n{header}\r\n{body}"
    )
}

fn from_bob() -> String {
    from(BOB, "", "Hello.\r\n")
}

/// The DKIM-Signature of `signed`, a message from Bob.
fn signature_of(signed: &str) -> &str {
    signed.strip_suffix(&from_bob()).unwrap()
}

/// A store with an account and its Inbox.
struct Checked {
    _directory: TempDir,
    profile: Profile,
    store: Store,
    account: Account,
    inbox: MailboxId,
    uid: u32,
}

impl Checked {
    /// The account trusts nobody but `servers`, and may ask the DNS with `lookups`.
    fn trusting(servers: &[&str], lookups: bool) -> Self {
        let (directory, profile, mut store, submission) = handed_over();
        let inbox = Mailbox {
            name: "INBOX".into(),
            delimiter: None,
            role: Some(MailboxRole::Inbox),
            spare_role: None,
            sync: None,
        };
        let account = submission.account;
        let trust = AccountTrust {
            authserv_ids: servers.iter().map(|&id| id.to_owned()).collect(),
            lookups,
        };
        let inbox = store.save_mailbox(account.id, &inbox).unwrap();
        store.set_account_trust(account.id, &trust).unwrap();
        Self {
            _directory: directory,
            profile,
            store,
            account,
            inbox,
            uid: 0,
        }
    }

    /// Stores `raw`, from Bob as the list shows it, as if it was just fetched.
    fn fetched(&mut self, raw: &str) -> MessageId {
        self.fetched_from(BOB, raw)
    }

    fn fetched_from(&mut self, sender: &str, raw: &str) -> MessageId {
        self.uid += 1;
        let summary = MessageSummary {
            uid: Uid::new(self.uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                from: vec![person(sender)],
                message_id: Some(format!("{}@example.net", self.uid)),
                ..Envelope::default()
            },
            modseq: None,
        };
        let id = self.store.add_messages(self.inbox, &[summary]).unwrap()[0];
        self.store.save_body(id, raw.as_bytes()).unwrap();
        id
    }

    async fn check(&mut self, dns: &MadeUp, message: MessageId, opened: bool) -> AuthStatus {
        check(&mut self.store, dns, &self.account, message, opened)
            .await
            .unwrap();
        self.store.trust(message).unwrap().authentication.status
    }

    /// Checks the mail that arrived, as long as there is any.
    async fn check_arrived(&mut self, dns: &MadeUp) {
        while check_due(&mut self.store, dns, &self.account, || false)
            .await
            .unwrap()
        {}
    }

    /// What comes of `raw` once the user opens it.
    async fn opened(&mut self, dns: &MadeUp, raw: &str) -> AuthStatus {
        let message = self.fetched(raw);
        self.check(dns, message, true).await
    }
}

#[tokio::test]
async fn dkim_is_verified_with_mocked_dns() {
    use AuthStatus::{Forged, Pass, Unchecked, Unverified};
    let (key, other) = (domain_key(), domain_key());
    let signed = key.sign("example.net", &COVERED, true, &from_bob());
    let keys = |record: &str, policy: &str| {
        MadeUp::with(&[
            ("one._domainkey.example.net", record),
            ("the_one._domainkey.example.net", record),
            ("one._domainkey.example.com", &key.record),
            ("_dmarc.example.net", policy),
        ])
    };
    let good = key.record.as_str();
    let (reject, none) = ("v=DMARC1; p=reject", "v=DMARC1; p=none");
    let changed = signed.replace("Hello.", "Pay me.");
    let no_subject: Vec<&str> = COVERED.into_iter().filter(|&name| name != "Subject").collect();
    let part = key.sign("example.net", &COVERED, false, &from_bob());
    let more = format!("{part}Pay me.\r\n");
    let reply_to = signed.replacen("\nFrom: ", "\nReply-To: eve@example.com\r\nFrom: ", 1);
    let hidden = |under: &str| {
        signed.replacen(
            "\r\n\r\n",
            &format!("\r\n{under}Reply-To: eve@example.com\r\n\r\n"),
            1,
        )
    };
    let as_bobs = |tags: &str| {
        let stranger = key.sign("example.com", &COVERED, true, &from_bob());
        assert!(stranger.contains(" d=example.com;"));
        key.signed_again(stranger.replacen(" d=example.com;", tags, 1))
    };
    let blank = |field: &str| {
        let over = [&COVERED[..], &["Subject", "Reply-To"]].concat();
        let signed = key.sign("example.net", &over, true, &from_bob());
        signed.replacen("\r\n\r\n", &format!("\r\n{field}\r\n\r\n"), 1)
    };
    // The good signature again, now as if it covered the Reply-To.
    let claims = signature_of(&signed).replacen("\th=", "\th=Reply-To:", 1);
    assert_ne!(claims, signature_of(&signed));
    let table = [
        ("signed over all that matters", signed.clone(), good, reject, Pass),
        (
            "another record beside the key",
            signed.clone(),
            &*format!("v=spf1 -all\n{good}"),
            reject,
            Pass,
        ),
        (
            "a selector with an underscore",
            key.signed_again(signed.replacen("s=one", "s=the_one", 1)),
            good,
            reject,
            Pass,
        ),
        ("not signed", from_bob(), good, reject, Unverified),
        (
            "signed by a stranger",
            key.sign("example.com", &COVERED, true, &from_bob()),
            good,
            reject,
            Unverified,
        ),
        (
            "a field left out",
            key.sign("example.net", &no_subject, true, &from_bob()),
            good,
            reject,
            Unverified,
        ),
        (
            "From not oversigned",
            key.sign("example.net", &COVERED[1..], true, &from_bob()),
            good,
            reject,
            Unverified,
        ),
        ("the whole body, with its length", part, good, reject, Pass),
        ("more under the part signed", more, good, reject, Unverified),
        (
            "a Reply-To put in, and a claim that it is signed",
            format!("{claims}{reply_to}"),
            good,
            reject,
            Unverified,
        ),
        ("a Reply-To put in", reply_to, good, reject, Unverified),
        (
            "a Reply-To under a line of spaces",
            hidden("X-Note: a\r\n \r\n"),
            good,
            reject,
            Unverified,
        ),
        (
            "a Reply-To folded under a line without a name",
            hidden("Note\r\n "),
            good,
            reject,
            Unverified,
        ),
        (
            "another text above the header the domain signed",
            format!("X-Note: a\r\n\x0c\r\nPay me.\r\n{signed}"),
            good,
            reject,
            Unverified,
        ),
        (
            "a stranger's signature with the sender's domain after a bare word",
            as_bobs(" x;d=example.net; d=example.com;"),
            good,
            reject,
            Unverified,
        ),
        (
            "a stranger's signature with the sender's domain in a tag with a form feed",
            as_bobs(" d\x0c=example.net; d=example.com;"),
            good,
            reject,
            Unverified,
        ),
        (
            "a Reply-To put in with a blank before its colon",
            blank("Reply-To : eve@example.com"),
            good,
            reject,
            Unverified,
        ),
        (
            "a Subject put in with a blank before its colon",
            blank("Subject : Pay me"),
            good,
            reject,
            Unverified,
        ),
        ("changed on the way", changed.clone(), good, none, Unverified),
        (
            "changed, and the domain rejects",
            changed.clone(),
            good,
            reject,
            Forged,
        ),
        ("changed, and no policy", changed, good, "", Unverified),
        (
            "signed with another key",
            other.sign("example.net", &COVERED, true, &from_bob()),
            good,
            reject,
            Forged,
        ),
        ("no such key", signed.clone(), "", reject, Unverified),
        (
            "a revoked key",
            signed.clone(),
            "v=DKIM1; k=ed25519; p=",
            reject,
            Unverified,
        ),
        ("no answer", signed, NOBODY, reject, Unchecked),
    ];
    for (what, raw, record, policy, expected) in table {
        let found = Checked::trusting(&[], true)
            .opened(&keys(record, policy), &raw)
            .await;
        assert_eq!(found, expected, "{what}");
    }
}

#[tokio::test]
async fn a_signature_that_ran_out_since_the_message_came_says_nothing() {
    use AuthStatus::{Unchecked, Unverified};
    const HOUR: u64 = 60 * 60;
    let (key, rsa, other) = (domain_key(), rsa_key(), domain_key());
    let signed_at = now() - 3 * HOUR;
    let until = signed_at + HOUR;
    let in_time = came_in(signed_at + 1);
    let long_ago = now() - 30 * 24 * HOUR;
    let good = key.sign_until(signed_at, until);
    let table = [
        ("came in time", &key, &in_time, good.clone(), Unchecked),
        (
            "by RSA",
            &rsa,
            &in_time,
            rsa.sign_until(signed_at, until),
            Unchecked,
        ),
        (
            "nobody says when it came",
            &key,
            &String::new(),
            good.clone(),
            Unchecked,
        ),
        (
            "came too late",
            &key,
            &came_in(until + 1),
            good.clone(),
            Unverified,
        ),
        (
            "was never good",
            &key,
            &in_time,
            key.sign_until(signed_at, signed_at),
            Unverified,
        ),
        (
            "changed on the way",
            &key,
            &in_time,
            good.replace("Hello.", "Pay me."),
            Unverified,
        ),
        (
            "by another key",
            &key,
            &in_time,
            other.sign_until(signed_at, until),
            Unverified,
        ),
        (
            "by another key, which it may have had when the message came",
            &key,
            &came_in(long_ago),
            other.sign_until(long_ago, long_ago + HOUR),
            Unchecked,
        ),
    ];
    for (what, key, hop, signed, expected) in table {
        let dns = MadeUp::with(&[
            ("one._domainkey.example.net", &key.record),
            ("_dmarc.example.net", "v=DMARC1; p=reject"),
        ]);
        let mut checked = Checked::trusting(&[], true);
        let found = checked.opened(&dns, &format!("{hop}{signed}")).await;
        assert_eq!(found, expected, "{what}");
    }
}

#[tokio::test]
async fn a_junk_signature_hides_no_forged_sender() {
    use AuthStatus::{Forged, Pass, Unverified};
    let (key, forger) = (domain_key(), domain_key());
    let long = "s".repeat(64);
    let nowhere = format!("{long}._domainkey.example.net");
    let signed = forger.sign("example.net", &COVERED, true, &from_bob());
    let expired = forger.sign_until(now() - 60, now() - 30);
    let junk = [
        ("none", String::new()),
        (
            "a selector too long to ask for",
            signature_of(&signed).replacen("s=one", &format!("s={long}"), 1),
        ),
        (
            "a selector that is no name",
            signature_of(&signed).replacen("s=one", "s=a..b", 1),
        ),
        ("a signature that ran out", signature_of(&expired).to_owned()),
    ];
    for (what, junk) in junk {
        for (policy, rest, expected) in [
            ("v=DMARC1; p=none", from_bob(), Unverified),
            ("v=DMARC1; p=reject", from_bob(), Unverified),
            ("v=DMARC1; p=none", signed.clone(), Unverified),
            ("v=DMARC1; p=reject", signed.clone(), Forged),
        ] {
            let dns = MadeUp::with(&[
                ("one._domainkey.example.net", &key.record),
                (&nowhere, NOBODY),
                ("a..b._domainkey.example.net", NOBODY),
                ("_dmarc.example.net", policy),
            ]);
            let mut checked = Checked::trusting(&[], true);
            checked
                .store
                .know_sender(BOB, KnownBy::Added, SystemTime::now())
                .unwrap();
            let genuine = key.sign("example.net", &COVERED, true, &from_bob());
            assert_eq!(checked.opened(&dns, &genuine).await, Pass);
            let forged = checked.fetched(&format!("{}{junk}{rest}", came_in(now() - 50)));
            assert_eq!(
                checked.check(&dns, forged, true).await,
                expected,
                "{what}, {policy}"
            );
            let tier = checked.store.trust(forged).unwrap().tier;
            assert_eq!(tier, Tier::KnownMismatch, "{what}, {policy}");
        }
    }
}

#[tokio::test]
async fn a_key_kept_from_before_is_looked_up_again_when_it_fails() {
    use AuthStatus::{Forged, Pass, Unchecked};
    const NAME: &str = "one._domainkey.example.net";
    let (older, newer) = (domain_key(), domain_key());
    let signed = newer.sign("example.net", &COVERED, true, &from_bob());
    let table = [
        (
            "replaced",
            older.record.as_str(),
            newer.record.as_str(),
            true,
            Pass,
        ),
        ("not there before", "", &newer.record, true, Pass),
        ("the same still", &older.record, &older.record, true, Forged),
        ("nobody answers", &older.record, NOBODY, true, Unchecked),
        (
            "nobody may be asked",
            &older.record,
            &newer.record,
            false,
            Unchecked,
        ),
        (
            "nobody may be asked, and none before",
            "",
            &newer.record,
            false,
            Unchecked,
        ),
    ];
    for (what, kept, record, lookups, expected) in table {
        let dns = MadeUp::with(&[(NAME, record), ("_dmarc.example.net", "v=DMARC1; p=reject")]);
        let mut checked = Checked::trusting(&[], lookups);
        checked
            .store
            .keep_txt_record(NAME, kept, SystemTime::now())
            .unwrap();
        assert_eq!(checked.opened(&dns, &signed).await, expected, "{what}");
        let asked = dns.asked().iter().filter(|name| *name == NAME).count();
        assert_eq!(asked, usize::from(lookups), "{what}");
    }
}

#[tokio::test]
async fn a_key_gone_since_the_message_came_says_nothing() {
    use AuthStatus::{Forged, Unchecked, Unverified};
    const DAY: u64 = 24 * 60 * 60;
    let (key, newer) = (domain_key(), domain_key());
    let signed = key.sign("example.net", &COVERED, true, &from_bob());
    let changed = signed.replace("Hello.", "Pay me.");
    let [month, day] = [30, 1].map(|days| came_in(now() - days * DAY));
    // The sender's address is written before the date.
    let dated = day.replacen(
        ';',
        " (envelope-from <\"a; Tue, 01 Dec 2020 10:00:00 +0000\"@evil.example>);",
        1,
    );
    let revoked = "v=DKIM1; k=ed25519; p=";
    let table = [
        ("no key any more", &month, "", &signed, Unchecked),
        ("a key taken back", &month, revoked, &signed, Unchecked),
        (
            "another key in its place",
            &month,
            &newer.record,
            &signed,
            Unchecked,
        ),
        ("changed on the way", &month, &key.record, &changed, Forged),
        ("just in, and no such key", &day, "", &signed, Unverified),
        ("just in, by a key taken back", &day, revoked, &signed, Unverified),
        ("just in, by another key", &day, &newer.record, &signed, Forged),
        (
            "just in, by another key, from an address with a date",
            &dated,
            &newer.record,
            &signed,
            Forged,
        ),
    ];
    for (what, hop, record, signed, expected) in table {
        let dns = MadeUp::with(&[
            ("one._domainkey.example.net", record),
            ("_dmarc.example.net", "v=DMARC1; p=reject"),
        ]);
        let mut checked = Checked::trusting(&[], true);
        let raw = format!("{hop}{signed}");
        assert_eq!(checked.opened(&dns, &raw).await, expected, "{what}");
    }
}

#[tokio::test]
async fn mail_that_claims_to_be_the_users_own_is_checked_once_opened() {
    const OWN: &str = "demo1@example.org";
    let (key, forger) = (domain_key(), domain_key());
    let dns = MadeUp::with(&[
        ("one._domainkey.example.org", &key.record),
        ("_dmarc.example.org", "v=DMARC1; p=reject"),
    ]);
    let raw = forger.sign("example.org", &COVERED, true, &from(OWN, "", "Pay me.\r\n"));
    let mut checked = Checked::trusting(&[], true);
    let id = checked.fetched_from(OWN, &raw);
    checked.check_arrived(&dns).await;
    let seen = |store: &mut Store| {
        let sender = openpgp::sender(store, id, &person(OWN), None).unwrap();
        (sender.own, sender.found.status)
    };
    assert_eq!(seen(&mut checked.store), (true, AuthStatus::Unchecked));
    checked.check(&dns, id, true).await;
    assert_eq!(seen(&mut checked.store), (true, AuthStatus::Forged));
}

#[test]
fn a_key_that_ended_no_longer_vouches_for_the_sender_of_mail_opened_before() {
    use mail_pgp::testing::{RevocationCode, TestKey};
    let mut checked = Checked::trusting(&[], false);
    checked
        .store
        .know_sender(BOB, KnownBy::Added, SystemTime::now())
        .unwrap();
    let key = TestKey::new(&[BOB]);
    let mail = [5, 20].map(|on| String::from_utf8(key.sign_mail(BOB, on)).unwrap());
    let ids = [&mail[0], &mail[1]].map(|raw| checked.fetched(raw));
    let mut tiers = |now: &TestKey| {
        let store = &mut checked.store;
        store
            .import_public_key(BOB, &now.public_key().to_bytes().unwrap())
            .unwrap();
        [0, 1].map(|mail_index| {
            let raw = mail[mail_index].clone().into_bytes();
            let signer = openpgp::read(raw, Some(&person(BOB)), None, store).signer;
            openpgp::sender(store, ids[mail_index], &person(BOB), signer.as_ref())
                .unwrap()
                .tier
        })
    };
    let (vouched, plain) = (Tier::VerifiedKey, Tier::NewUnauthenticated);
    assert_eq!(tiers(&key), [vouched, vouched]);
    let retired = key.clone().revoke_for(RevocationCode::KeyRetired, 10);
    assert_eq!(tiers(&retired), [vouched, plain]);
    assert_eq!(tiers(&key.clone().revoke(10)), [plain, plain]);
}

#[tokio::test]
async fn a_result_names_the_signature_it_comes_from() {
    let key = domain_key();
    let dns = MadeUp::with(&[("one._domainkey.mail.example.net", &key.record)]);
    let mut checked = Checked::trusting(&[], true);
    let id = checked.fetched(&key.sign("mail.example.net", &COVERED, true, &from_bob()));
    checked.check(&dns, id, true).await;
    let trust = checked.store.trust(id).unwrap();
    let found = trust.authentication;
    let signature = [found.domain, found.selector, found.algorithm].map(Option::unwrap);
    assert_eq!(signature, ["mail.example.net", "one", "ed25519-sha256"]);
    assert_eq!(
        (trust.tier, trust.checked_at.is_some()),
        (Tier::NewAuthenticated, true)
    );
}

#[tokio::test]
async fn a_policy_above_the_senders_domain_counts_for_it() {
    let (key, other) = (domain_key(), domain_key());
    let raw = other.sign(
        "mail.example.net",
        &COVERED,
        true,
        &from("bob@mail.example.net", "", "Hello.\r\n"),
    );
    for (policy, expected) in [
        ("v=DMARC1; p=reject", AuthStatus::Forged),
        ("v=DMARC1; p=reject; sp=none", AuthStatus::Unverified),
        ("v=DMARC1; p=none; sp=reject", AuthStatus::Forged),
    ] {
        let dns = MadeUp::with(&[
            ("one._domainkey.mail.example.net", &key.record),
            ("_dmarc.example.net", policy),
        ]);
        let mut checked = Checked::trusting(&[], true);
        let id = checked.fetched_from("bob@mail.example.net", &raw);
        assert_eq!(checked.check(&dns, id, true).await, expected, "{policy}");
    }
}

#[tokio::test]
async fn a_domain_of_many_labels_is_asked_for_no_more_policies() {
    let (key, other) = (domain_key(), domain_key());
    let many = "x.".repeat(100);
    let asked_for = |labels: usize| format!("_dmarc.{}example.net", "x.".repeat(labels - 2));
    for (under, all) in [
        ("x.x.", 4),
        ("x.x.x.x.x.x.", 8),
        ("x.x.x.x.x.x.x.", 9),
        (&many, 102),
    ] {
        let domain = format!("{under}example.net");
        let sender = format!("bob@{domain}");
        let raw = other.sign(&domain, &COVERED, true, &from(&sender, "", "Hello.\r\n"));
        let dns = MadeUp::with(&[(&format!("one._domainkey.{domain}"), &key.record)]);
        let mut checked = Checked::trusting(&[], true);
        let id = checked.fetched_from(&sender, &raw);
        assert_eq!(checked.check(&dns, id, true).await, AuthStatus::Unverified);
        let mut asked = dns.asked();
        asked.retain(|name| name.starts_with("_dmarc."));
        let above = (2..=7.min(all - 1)).rev().map(asked_for);
        let expected: Vec<_> = [asked_for(all)].into_iter().chain(above).collect();
        assert_eq!(asked, expected, "{all} labels");
        assert!(asked.len() <= 8);
    }
}

#[tokio::test]
async fn the_signature_a_sender_is_known_by_goes_over_another_of_theirs() {
    use Tier::{KnownAuthenticated as Known, KnownMismatch as Mismatch, NewUnauthenticated as Nothing};
    const USUAL: &str = "one._domainkey.mail.example.net";
    let (own, usual, newer) = (domain_key(), domain_key(), domain_key());
    let before = usual.sign("mail.example.net", &COVERED, true, &from_bob());
    let by = |key: &DomainKey, domain: &str| {
        let signed = key.sign(domain, &COVERED, true, &from_bob());
        signature_of(&signed).to_owned()
    };
    let with = |second: &str| format!("{}{second}{}", by(&own, "example.net"), from_bob());
    let both = with(&by(&usual, "mail.example.net"));
    let replaced = with(&by(&newer, "mail.example.net"));
    // The second message, the key its usual domain has by then, whether the DNS may be asked, and its tier.
    let table = [
        ("both", &both, &*usual.record, true, Known),
        ("only the other", &with(""), &usual.record, true, Mismatch),
        ("the usual by a new key", &replaced, &newer.record, true, Known),
        (
            "the usual by a wrong key",
            &replaced,
            &usual.record,
            true,
            Mismatch,
        ),
        ("nobody answers", &replaced, NOBODY, true, Nothing),
        ("nobody may be asked", &replaced, &newer.record, false, Nothing),
    ];
    for (what, raw, record, lookups, expected) in table {
        let mut checked = Checked::trusting(&[], lookups);
        let now = SystemTime::now();
        for (name, record) in [
            ("one._domainkey.example.net", &own.record),
            (USUAL, &usual.record),
        ] {
            checked.store.keep_txt_record(name, record, now).unwrap();
        }
        checked.store.know_sender(BOB, KnownBy::Added, now).unwrap();
        let first = checked.opened(&MadeUp::default(), &before).await;
        assert_eq!(first, AuthStatus::Pass);
        let second = checked.fetched(raw);
        checked
            .check(&MadeUp::with(&[(USUAL, record)]), second, true)
            .await;
        assert_eq!(checked.store.trust(second).unwrap().tier, expected, "{what}");
    }
}

#[tokio::test]
async fn a_signature_that_covers_too_little_settles_nothing_another_could() {
    use AuthStatus::{Pass, Unchecked, Unverified};
    const OWN: &str = "one._domainkey.example.net";
    const OTHER: &str = "one._domainkey.mail.example.net";
    let (own, other) = (domain_key(), domain_key());
    let by_own = own.sign("example.net", &COVERED, true, &from_bob());
    let by_other = other.sign("mail.example.net", &COVERED, true, &from_bob());
    // It leaves out the Content-Type.
    let too_little = own.sign("example.net", &COVERED[..5], true, &from_bob());
    let both = format!("{}{by_other}", signature_of(&too_little));
    let says = format!(
        "Authentication-Results: mx.example.org; dkim=pass header.d=example.net; \
         dkim=temperror header.d=mail.example.net\r\n{}{both}",
        came_in(now())
    );
    // The message, the mail Bob is known by, and what comes of it without the other key and with it.
    let table = [
        (&both, &[][..], [Unchecked, Pass]),
        (&both, &[&by_own, &by_other], [Unchecked, Pass]),
        // That other domain isn't one Bob is known by.
        (&both, &[&by_own], [Unverified, Unverified]),
        (&says, &[], [Unchecked, Pass]),
        (&says, &[&by_own, &by_other], [Unchecked, Pass]),
        (&says, &[&by_own], [Unverified, Unverified]),
    ];
    let answers = MadeUp::with(&[(OWN, &own.record), (OTHER, &other.record)]);
    let silent = MadeUp::with(&[(OWN, &own.record), (OTHER, NOBODY)]);
    for (at, (raw, before, expected)) in table.into_iter().enumerate() {
        let mut checked = Checked::trusting(&["mx.example.org"], true);
        for signed in before {
            assert_eq!(checked.opened(&answers, signed).await, Pass);
        }
        if !before.is_empty() {
            let known = KnownBy::Added;
            checked.store.know_sender(BOB, known, SystemTime::now()).unwrap();
        }
        // The key of the other domain was looked up too long ago.
        let long_ago = SystemTime::now() - Duration::from_secs(30 * 24 * 60 * 60);
        checked
            .store
            .keep_txt_record(OTHER, &other.record, long_ago)
            .unwrap();
        let message = checked.fetched(raw);
        let mut found = Vec::new();
        for dns in [&silent, &answers] {
            found.push(checked.check(dns, message, true).await);
        }
        assert_eq!(found, expected, "{at}");
    }
}

#[tokio::test]
async fn a_known_sender_is_never_expected_to_be_signed_for_by_another_domain() {
    use AuthStatus::{Forged, Unverified};
    let (key, other) = (domain_key(), domain_key());
    let usual = key.sign("example.net", &COVERED, true, &from_bob());
    let raw = other.sign("mail.example.net", &COVERED, true, &from_bob());
    let dns = MadeUp::with(&[
        ("one._domainkey.example.net", &key.record),
        ("one._domainkey.mail.example.net", &key.record),
        ("_dmarc.example.net", "v=DMARC1; p=reject"),
    ]);
    for (lookups, expected) in [(true, Forged), (false, Unverified)] {
        let mut checked = Checked::trusting(&[], lookups);
        let now = SystemTime::now();
        let kept = "one._domainkey.example.net";
        checked.store.keep_txt_record(kept, &key.record, now).unwrap();
        checked.store.know_sender(BOB, KnownBy::Added, now).unwrap();
        assert_eq!(checked.opened(&dns, &usual).await, AuthStatus::Pass);
        let message = checked.fetched(&raw);
        assert_eq!(checked.check(&dns, message, true).await, expected);
        let tier = checked.store.trust(message).unwrap().tier;
        assert_eq!(tier, Tier::KnownMismatch, "{lookups}");
    }
}

#[tokio::test]
async fn at_most_three_signatures_are_checked() {
    let key = domain_key();
    let dns = MadeUp::with(&[("one._domainkey.example.net", &key.record)]);
    let signed = key.sign("example.net", &COVERED, true, &from_bob());
    let junk = |n: usize| {
        let line = |i| {
            format!(
                "DKIM-Signature: v=1; a=ed25519-sha256; d=example.net; s=s{i}; h=from; bh=AA==; b=AA==\r\n"
            )
        };
        (0..n).map(line).collect::<String>()
    };
    // The same signature again, as if it was made with other keys.
    let copies: String = (0..8)
        .map(|i| signature_of(&signed).replacen("s=one", &format!("s=copy{i}"), 1))
        .chain([signature_of(&signed).replacen("d=example.net", "d=example.com", 1)])
        .collect();
    let signed = format!("{}{copies}{}", signature_of(&signed), from_bob());
    for (before, expected) in [(2, AuthStatus::Pass), (3, AuthStatus::Unverified)] {
        let raw = format!("{}{signed}", junk(before));
        let found = Checked::trusting(&[], true).opened(&dns, &raw).await;
        let keys = dns
            .asked()
            .iter()
            .filter(|name| name.contains("_domainkey"))
            .count();
        assert_eq!((found, keys), (expected, 3));
    }
}

#[tokio::test]
async fn a_message_is_verified_once() {
    let key = domain_key();
    let raw = key.sign("example.net", &COVERED, true, &from_bob());
    let dns = MadeUp::with(&[("one._domainkey.example.net", &key.record)]);
    let mut checked = Checked::trusting(&[], true);
    let id = checked.fetched(&raw);
    assert_eq!(checked.check(&dns, id, true).await, AuthStatus::Pass);
    assert_eq!(dns.asked(), ["one._domainkey.example.net"]);
    // Neither what it says now nor what the domain does changes what was found.
    checked.store.save_body(id, from_bob().as_bytes()).unwrap();
    assert_eq!(
        checked.check(&MadeUp::default(), id, true).await,
        AuthStatus::Pass
    );
    assert_eq!(dns.asked(), [] as [&str; 0]);
}

#[tokio::test]
async fn without_lookups_only_kept_keys_are_used() {
    let key = domain_key();
    let raw = key.sign("example.net", &COVERED, true, &from_bob());
    let dns = MadeUp::with(&[("one._domainkey.example.net", &key.record)]);
    let mut checked = Checked::trusting(&[], false);
    assert_eq!(checked.opened(&dns, &raw).await, AuthStatus::Unchecked);
    let kept = "one._domainkey.example.net";
    checked
        .store
        .keep_txt_record(kept, &key.record, SystemTime::now())
        .unwrap();
    assert_eq!(checked.opened(&dns, &raw).await, AuthStatus::Pass);
    let changed = raw.replace("Hello.", "Pay me.");
    assert_eq!(checked.opened(&dns, &changed).await, AuthStatus::Unverified);
    assert_eq!(dns.asked(), [] as [&str; 0]);
}

#[tokio::test]
async fn an_unknown_domain_waits_until_the_message_is_opened() {
    let key = domain_key();
    let raw = key.sign("example.net", &COVERED, true, &from_bob());
    let dns = MadeUp::with(&[("one._domainkey.example.net", &key.record)]);
    let mut checked = Checked::trusting(&[], true);
    let first = checked.fetched(&raw);
    checked.check_arrived(&dns).await;
    assert_eq!(dns.asked(), [] as [&str; 0]);
    assert_eq!(checked.check(&dns, first, true).await, AuthStatus::Pass);

    assert_eq!(dns.asked(), ["one._domainkey.example.net"]);

    // Someone the user knows is asked about as the mail arrives.
    let mut checked = Checked::trusting(&[], true);
    checked
        .store
        .know_sender(BOB, KnownBy::Added, SystemTime::now())
        .unwrap();
    let second = checked.fetched(&raw);
    checked.check_arrived(&dns).await;
    assert_eq!(dns.asked(), ["one._domainkey.example.net"]);
    assert_eq!(
        checked.store.trust(second).unwrap().tier,
        Tier::KnownAuthenticated
    );
}

#[tokio::test]
async fn mail_is_checked_as_it_arrives_and_an_opened_message_first() {
    let key = domain_key();
    let raw = key.sign("example.net", &COVERED, true, &from_bob());
    let dns = MadeUp::with(&[("one._domainkey.example.net", &key.record)]);
    let mut checked = Checked::trusting(&[], true);
    let [waiting, opened_message] = [&from_bob(), &raw].map(|raw| checked.fetched(raw));
    let account = checked.account.clone();
    let (database, store_key) = (checked.profile.database.clone(), checked.profile.key.clone());
    let arrived = Notify::new();
    let (open, opened_messages) = unbounded_channel();
    let (reports, mut reported) = unbounded_channel();
    open.send(opened_message).unwrap();
    let checking = check_senders(
        &account,
        (&database, &store_key),
        &dns,
        opened_messages,
        &arrived,
        &reports,
    );
    let user = async {
        let report = reported.recv().await;
        assert!(
            matches!(report, Some(Report::Checked(id)) if id == opened_message),
            "{report:?}"
        );
        let status = |store: &Store, message| store.trust(message).unwrap().authentication.status;
        let found = [opened_message, waiting].map(|message| status(&checked.store, message));
        assert_eq!(found, [AuthStatus::Pass, AuthStatus::Unchecked]);
        while status(&checked.store, waiting) == AuthStatus::Unchecked {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(2 * crate::BATCH_PAUSE).await;
        // Nothing is due, until sync says that mail arrived.
        let later = checked.fetched(&from_bob());
        tokio::time::sleep(2 * crate::BATCH_PAUSE).await;
        assert_eq!(status(&checked.store, later), AuthStatus::Unchecked);
        arrived.notify_one();
        while status(&checked.store, later) == AuthStatus::Unchecked {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        () = checking => unreachable!("it waits for more mail"),
        user = tokio::time::timeout(Duration::from_secs(30), user) => user.unwrap(),
    }
}

#[tokio::test]
async fn a_message_that_cant_be_checked_holds_up_no_other() {
    let mut checked = Checked::trusting(&[], false);
    let [older, damaged] = [(); 2].map(|()| checked.fetched(&from_bob()));
    let database = rusqlite::Connection::open(&checked.profile.database).unwrap();
    let key = "5a".repeat(32);
    database
        .execute_batch(&format!(
            "PRAGMA key = \"x'{key}'\"; UPDATE messages SET list_id = NULL;
             UPDATE bodies SET raw = x'ff' WHERE message_id = {};",
            damaged.0
        ))
        .unwrap();
    checked.check_arrived(&MadeUp::default()).await;
    let found = [older, damaged].map(|id| checked.store.trust(id).unwrap().authentication.status);
    assert_eq!(found, [AuthStatus::Unverified, AuthStatus::Unchecked]);
}

#[tokio::test]
async fn forged_authentication_results_are_ignored() {
    use AuthStatus::{Forged, Pass, Unchecked, Unverified};
    let forger = domain_key();
    let raw = forger.sign("example.net", &COVERED, true, &from_bob());
    let says = |server: &str, result: &str| format!("Authentication-Results: {server}; {result}\r\n");
    let hop =
        "Received: from evil.example by mx.example.org with ESMTPS; Tue, 01 Dec 2026 10:00:00 +0000\r\n";
    let pass = "dkim=pass header.d=example.net header.s=one";
    let reject = "dkim=fail header.d=example.net; dmarc=fail (p=REJECT) header.from=example.net";
    let ours = |result: &str| says("mx.example.org", result);
    // Servers write down the address the mail is sent from, which in quotes may hold the words of a hop.
    let sent_from = |server: &str, address: &str| {
        format!(
            "Received: from evil.example by {server} (envelope-from <{address}>); Tue, 01 Dec 2026 10:00:00 +0000\r\n"
        )
    };
    let as_delivery = sent_from(
        "mx.example.org with esmtp",
        r#""a) by mx.example.org with lmtp "@evil.example"#,
    );
    let delivered = sent_from("4f2a1c with LMTP", r#""a) by evil.example "@evil.example"#);
    // The sender's own signatures, whose names have brackets, next to one that claims the domain they pose as.
    let signed = |d: &str, s: &str, i: &str| {
        format!("DKIM-Signature: v=1; a=rsa-sha256; d={d}; s={s}; i={i}; h=from; b=AA==; bh=AA==\r\n")
    };
    let brackets = "example.net(.x).evil.example";
    let open = "example.net(.evil.example";
    let as_example_net = |result: &str| ours(&format!("dkim=pass header.d={result}"));
    let table = [
        ("the server's own", [ours(pass), hop.into()].concat(), Pass),
        (
            "the sender's, whose address passes the server's hop off as a delivery",
            [as_delivery, ours(pass), hop.into()].concat(),
            Unverified,
        ),
        (
            "the server's, of mail to reject, under a delivery with such an address",
            [delivered, ours(reject), hop.into()].concat(),
            Forged,
        ),
        (
            "the server's, of a domain with brackets",
            [
                as_example_net(brackets),
                hop.into(),
                signed(brackets, "one", "@evil.example"),
            ]
            .concat(),
            Unverified,
        ),
        (
            "the server's, of a domain with a bracket the selector closes",
            [
                as_example_net(&format!("{open} header.s=x).one")),
                hop.into(),
                signed(open, "x).one", "@evil.example"),
            ]
            .concat(),
            Unverified,
        ),
        (
            "the server's, of a domain with a bracket the next signature closes",
            [
                as_example_net(&format!("{open}; dkim=fail header.i=x)@evil.example")),
                hop.into(),
                signed(open, "one", "@evil.example"),
                signed("evil.example", "one", "x=29@evil.example"),
            ]
            .concat(),
            Unverified,
        ),
        (
            "the server's, of a pass in mail to reject",
            [
                ours(&format!("{pass}; dmarc=fail (p=REJECT) header.from=example.net")),
                hop.into(),
            ]
            .concat(),
            Forged,
        ),
        (
            "another server's",
            [says("mx.evil.example", pass), hop.into()].concat(),
            Unchecked,
        ),
        (
            "the sender's, under what the server says",
            [ours("dkim=none"), hop.into(), ours(pass)].concat(),
            Unverified,
        ),
        (
            "the sender's, under the server's hop",
            [ours("spf=pass"), hop.into(), ours(pass)].concat(),
            Unchecked,
        ),
        (
            "the sender's, and the server said nothing",
            [hop.into(), ours(pass)].concat(),
            Unchecked,
        ),
        (
            "the server's, of mail to reject",
            [ours(reject), hop.into()].concat(),
            Forged,
        ),
        (
            "the server's, of mail to reject from one that calls itself by",
            [ours(reject), hop.replacen("evil.example", "by (evil.example)", 1)].concat(),
            Forged,
        ),
    ];
    for (what, header, expected) in table {
        let raw = format!("{header}{raw}");
        let dns = MadeUp::default();
        let mut trusting = Checked::trusting(&["mx.example.org"], false);
        assert_eq!(trusting.opened(&dns, &raw).await, expected, "{what}");
        let nobody = Checked::trusting(&[], false).opened(&dns, &raw).await;
        assert_eq!((nobody, dns.asked()), (Unchecked, vec![]), "{what}");
    }
}

#[tokio::test]
async fn a_signature_the_server_had_no_key_for_counts_against_nobody() {
    use Tier::{
        KnownAuthenticated as Known, KnownMismatch as Mismatch, NewAuthenticated as New,
        NewUnauthenticated as Nothing,
    };
    let key = domain_key();
    let by = |domain: &str| {
        let signed = key.sign(domain, &COVERED, true, &from_bob());
        signature_of(&signed).to_owned()
    };
    let says = |result: &str| {
        format!(
            "Authentication-Results: mx.example.org; {result}\r\n{}",
            came_in(now())
        )
    };
    let usual = by("example.net");
    let first = [&*says("dkim=pass header.d=example.net"), &usual, &from_bob()].concat();
    let host = by("host.example");
    let other = by("mail.example.net");
    let long = "s".repeat(64);
    let spaced =
        "DKIM-Signature: v=1; a=rsa-sha256; d=example.net .evil.example; s=x; h=from; b=AA==; bh=AA==\r\n";
    // Beside Bob's usual signature the second one, what the server says of them, whether the DNS may be asked,
    // and the tier when Bob is known and when he isn't.
    let table = [
        (
            &*host,
            "dkim=temperror header.d=example.net; dkim=pass header.d=host.example",
            false,
            [Nothing, Nothing],
        ),
        (
            &host,
            "dkim=temperror header.d=example.net; dkim=pass header.d=host.example",
            true,
            [Known, New],
        ),
        (
            &host,
            "dkim=fail header.d=example.net; dkim=temperror header.d=host.example",
            true,
            [Mismatch, Nothing],
        ),
        (
            &other,
            "dkim=temperror header.d=example.net; dkim=pass header.d=mail.example.net",
            false,
            [Nothing, New],
        ),
        (
            &other,
            "dkim=pass header.d=example.net; dkim=temperror header.d=mail.example.net",
            false,
            [Known, New],
        ),
        // Whatever that other domain says, it isn't the one Bob is known by.
        (
            &other,
            "dkim=fail header.d=example.net; dkim=temperror header.d=mail.example.net",
            false,
            [Mismatch, Nothing],
        ),
        // A name no server can be asked for has no key.
        (
            &usual.replacen("s=one", &format!("s={long}"), 1),
            &format!(
                "dkim=fail header.d=example.net header.s=one; \
                 dkim=temperror header.d=example.net header.s={long}"
            ),
            false,
            [Mismatch, Nothing],
        ),
        (
            &usual.replacen("s=one", "s=the_one", 1),
            "dkim=fail header.d=example.net header.s=one; \
             dkim=temperror header.d=example.net header.s=the_one",
            false,
            [Nothing, Nothing],
        ),
        // Two keys of the same domain, and the server doesn't say which it means.
        (
            &usual.replacen("s=one", "s=two", 1),
            "dkim=temperror header.d=example.net; dkim=neutral header.d=example.net",
            false,
            [Nothing, Nothing],
        ),
        (
            &host,
            "dkim=temperror header.d=example.net; dkim=pass header.d=host.example; \
             dmarc=fail (p=REJECT) header.from=example.net",
            true,
            [Mismatch, Nothing],
        ),
        // The words of the sender's, in the address the mail is sent from and in the name of a domain.
        (
            &host,
            "dkim=fail header.d=example.net; spf=pass (helo=x\" from=\"a) x; \
             dkim=temperror header.d=example.net (b\"@evil.example)",
            true,
            [Mismatch, Nothing],
        ),
        (
            spaced,
            "dkim=fail header.d=example.net header.s=one; \
             dkim=temperror header.d=example.net .evil.example",
            true,
            [Mismatch, Nothing],
        ),
    ];
    for (second, result, lookups, expected) in table {
        let raw = [&*says(result), &usual, second, &from_bob()].concat();
        let dns = MadeUp::with(&[("one._domainkey.example.net", &key.record)]);
        let mut found = Vec::new();
        for known in [true, false] {
            let mut checked = Checked::trusting(&["mx.example.org"], lookups);
            if known {
                let now = SystemTime::now();
                checked.store.know_sender(BOB, KnownBy::Added, now).unwrap();
                assert_eq!(checked.opened(&dns, &first).await, AuthStatus::Pass);
            }
            let message = checked.fetched(&raw);
            checked.check(&dns, message, true).await;
            found.push(checked.store.trust(message).unwrap().tier);
        }
        assert_eq!(found, expected, "{result}");
    }
}

#[tokio::test]
async fn the_sender_shown_has_to_be_the_one_signed_for() {
    let key = domain_key();
    let dns = MadeUp::with(&[("one._domainkey.example.com", &key.record)]);
    let eve = key.sign(
        "example.com",
        &COVERED,
        true,
        &from("eve@example.com", "", "Hello.\r\n"),
    );
    let both = key.sign(
        "example.com",
        &COVERED,
        true,
        &from("eve@example.com, bob@example.net", "", "Hello.\r\n"),
    );
    for raw in [eve, both] {
        assert_eq!(
            Checked::trusting(&[], true).opened(&dns, &raw).await,
            AuthStatus::Unverified
        );
    }
}

#[tokio::test]
async fn an_attached_message_never_counts() {
    let key = domain_key();
    let dns = MadeUp::with(&[("one._domainkey.example.net", &key.record)]);
    let vouched = format!(
        "Authentication-Results: mx.example.org; dkim=pass header.d=example.net\r\n{}",
        key.sign("example.net", &COVERED, true, &from_bob())
    );
    let raw = format!(
        "From: {BOB}\r\nTo: demo1@example.org\r\nSubject: Fwd: Hi\r\nDate: Tue, 01 Dec 2026 10:00:00 +0000\r\n\
         Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: message/rfc822\r\n\r\n{vouched}\r\n--b--\r\n"
    );
    let mut checked = Checked::trusting(&["mx.example.org"], true);
    assert_eq!(checked.opened(&dns, &raw).await, AuthStatus::Unverified);
    assert_eq!(checked.store.known_senders().unwrap(), []);
}

#[tokio::test]
async fn a_server_is_suggested_from_mail_it_checked_for_many_senders() {
    let mut checked = Checked::trusting(&[], false);
    let dns = MadeUp::default();
    let hop =
        "Received: from evil.example by mx.example.org with ESMTPS; Tue, 01 Dec 2026 10:00:00 +0000\r\n";
    let result = |id: &str| format!("Authentication-Results: {id}; dkim=none\r\n");
    let raw = [
        result("mx.example.org"),
        hop.into(),
        result("mx.evil.example"),
        from_bob(),
    ]
    .concat();
    checked.opened(&dns, &raw).await;
    let id = checked.account.id;
    let ours = ["mx.example.org".to_owned()];
    for sender in [
        "example.org",
        "a.example",
        "b.example",
        "c.example",
        "d.example",
        "e.example",
        "f.example",
        "g.example",
    ] {
        checked.store.saw_server_ids(id, &ours, sender).unwrap();
    }
    assert_eq!(checked.store.suggested_server(id).unwrap(), None);
    checked.store.saw_server_ids(id, &ours, "h.example").unwrap();
    assert_eq!(
        checked.store.suggested_server(id).unwrap().as_deref(),
        Some("mx.example.org")
    );
}

#[test]
fn whom_the_user_writes_to_becomes_known_but_not_by_a_reply() {
    let mut checked = Checked::trusting(&[], false);
    let invited = checked.fetched(&from_bob());
    let (mut store, account) = (checked.store, checked.account.id);
    let draft = |id: u64, to: &str| LocalDraft {
        to: vec![person(to)],
        ..LocalDraft::new(id, account, person("demo1@example.org"))
    };
    let message = Some((MessageId(1), Answer::Reply));
    let to_all = Some((MessageId(1), Answer::ReplyAll));
    let forward = Some((MessageId(1), Answer::Forward));
    let drafts = [
        draft(1, "written@example.net"),
        LocalDraft {
            answers: forward,
            ..draft(2, "forwarded@example.net")
        },
        LocalDraft {
            bcc: vec![person("blind@example.net")],
            ..draft(3, "no-reply@example.net")
        },
        LocalDraft {
            answers: message,
            ..draft(4, "replied@example.net")
        },
        LocalDraft {
            answers: to_all,
            ..draft(5, "replied-all@example.net")
        },
        LocalDraft {
            in_reply_to: Some("1@example.net".into()),
            ..draft(6, "reply@example.net")
        },
        draft(AGENT_DRAFTS, "agent@example.net"),
        draft(7, "support@example.net"),
        draft(8, "demo1@example.org"),
        draft(9, "organizer@example.net"),
    ];
    let calendar = "Content-Type: text/calendar; method=REQUEST\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n\
         BEGIN:VEVENT\r\nUID:1\r\nDTSTART:20261201T100000Z\r\nORGANIZER:mailto:organizer@example.net\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n";
    let invitation = mail_mime::parse(calendar.as_bytes()).invitation.unwrap();
    store
        .answer_meeting(invited, &invitation, Attendance::Accepted, 9)
        .unwrap();
    for draft in &drafts {
        know_recipients(&mut store, draft).unwrap();
    }
    let mut known: Vec<_> = store
        .known_senders()
        .unwrap()
        .into_iter()
        .map(|known| known.address)
        .collect();
    known.sort();
    assert_eq!(
        known,
        [
            "blind@example.net",
            "forwarded@example.net",
            "written@example.net"
        ]
    );
}

#[test]
fn a_sent_draft_makes_its_recipients_known() {
    let (_directory, store, _, _) = super::outbox::delivered(vec![Ok(())]);
    let known: Vec<_> = store
        .known_senders()
        .unwrap()
        .into_iter()
        .map(|known| (known.address, known.by))
        .collect();
    assert_eq!(
        known,
        [
            ("bea@example.net".into(), KnownBy::Sent),
            ("tess@example.net".into(), KnownBy::Sent)
        ]
    );
}
