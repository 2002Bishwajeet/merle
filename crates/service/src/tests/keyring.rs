use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use engine::testing::FakeServer;
use engine::{Acceptance, Account, AccountId, Identities, Identity, KeyOrigin};
use mail_pgp::testing::{Subkey, TestKey, day, encrypted_text};
use mail_pgp::{Protection, PublicKey, Unusable};
use mail_smime::testing::Ca;
use mail_store::{Key, Store};
use tempfile::TempDir;

use super::{first_synced, handed_over, person};
use crate::keyring::{
    Certified, ContactKey, Error, ImportedKey, KeyState, KeyStep, MailLost, OwnKeys, armored_contact_key,
    back_up, contact_keys, decide_pending_key, generate, import_public_key, mail_lost_without,
    set_acceptance, set_expiry,
};
use crate::openpgp::{Keys, key_status, own_keys, recipient_key};

const ANN: &str = "ann@example.org";
const BOB: &str = "bob@example.org";

fn store() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let store = Store::open_new(&dir.path().join("mail.db"), &Key::from_bytes([0x5a; 32])).unwrap();
    (dir, store)
}

/// A store holding the secret key of `owner`, and the public key.
fn with_key(owner: &str) -> (TempDir, Store, PublicKey) {
    let (dir, mut store) = store();
    let key = mail_pgp::generate_key(&person(owner), &mut Keys(&mut store)).unwrap();
    (dir, store, key)
}

fn contact(email: &str, key: &PublicKey) -> ContactKey {
    ContactKey {
        email: email.into(),
        fingerprint: key.fingerprint(),
        origin: KeyOrigin::Imported,
        acceptance: Acceptance::Verified,
        checked_at: None,
        pending: None,
        encrypts: true,
    }
}

/// Has mail of Bob's offer `key`, `secs` after 1970.
fn offer(store: &mut Store, key: &PublicKey, secs: u64) {
    let sent = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
    store
        .collect_autocrypt_key(BOB, &key.to_bytes().unwrap(), sent)
        .unwrap();
}

#[test]
fn a_backup_holds_the_key_as_it_was_and_is_dated_once_recorded() {
    let (_dir, mut store, key) = with_key(ANN);
    let backup = back_up(&store, &key.fingerprint(), "correct horse").unwrap();
    let until = SystemTime::now() + Duration::from_secs(24 * 60 * 60);
    mail_pgp::set_expiry(&key.fingerprint(), Some(until), &mut Keys(&mut store)).unwrap();
    let before = store.key_backup(&key.fingerprint().0).unwrap();
    backup.record(&mut store).unwrap();
    let recorded = store.key_backup(&key.fingerprint().0).unwrap().unwrap();
    let (_other_dir, mut other) = self::store();
    let restored =
        mail_pgp::import_secret_key(&backup.armored, "correct horse", &mut Keys(&mut other)).unwrap();
    assert_eq!(
        (before, restored, PublicKey::from_bytes(&recorded.held).unwrap()),
        (None, key.clone(), key)
    );
}

/// `raw` as a message of its own.
fn numbered(raw: &[u8], number: usize) -> Vec<u8> {
    let raw = String::from_utf8(raw.to_vec()).unwrap();
    let (before, id) = raw.split_once("Message-ID: <").unwrap();
    format!("{before}Message-ID: <{number}.{id}").into_bytes()
}

/// An email of the content type `kind` with `text` as its body.
fn in_the_text(number: usize, kind: &str, text: &str) -> Vec<u8> {
    format!("From: <{BOB}>\nMessage-ID: <{number}@example.org>\nContent-Type: {kind}\n\n{text}")
        .replace('\n', "\r\n")
        .into_bytes()
}

#[test]
fn deleting_a_key_loses_the_mail_that_no_other_of_the_users_opens() {
    const OTHER: &str = "ann@work.example";
    let (_dir, _profile, mut store, submission) = handed_over();
    let mine = [ANN, OTHER].map(|email| {
        let key = TestKey::new(&[email]).save(&mut Keys(&mut store));
        (email.to_owned(), key)
    });
    let (_theirs_dir, mut theirs, _) = with_key(BOB);
    let mut from_bob = |to: &[&str], protection| {
        let draft = mail_mime::Draft {
            from: person(BOB),
            to: to.iter().copied().map(person).collect(),
            text: "See you there.".into(),
            ..mail_mime::Draft::new(&submission.account.identities.default_identity())
        };
        mail_pgp::protect(&draft, protection, &mine, &Keys(&mut theirs)).unwrap()
    };
    let only_ann = from_bob(&[ANN], Protection::SignAndEncrypt);
    let server = FakeServer::new("demo1@example.org", "secret");
    // More than are gone through at a time.
    let mut mail: Vec<_> = (0..101).map(|number| numbered(&only_ann, number)).collect();
    mail.push(from_bob(&[ANN, OTHER], Protection::Encrypt));
    mail.push(from_bob(&[OTHER], Protection::Encrypt));
    mail.push(from_bob(&[ANN], Protection::Sign));
    let block = encrypted_text("See you there.", &[&mine[0].1], &[]);
    let html = block.replace('\n', "<br>");
    let introduction = "Read this once you are home. ".repeat(10);
    for (number, (kind, text)) in (300..).zip([
        ("text/plain", block.clone()),
        ("text/plain", format!("{introduction}\n\n{block}")),
        (
            "multipart/alternative; boundary=b",
            format!(
                "--b\nContent-Type: text/plain\n\n{block}\n--b\nContent-Type: text/html\n\n<p>Encrypted</p>\n--b--\n"
            ),
        ),
    ]) {
        mail.push(in_the_text(number, kind, &text));
    }
    let hidden = encrypted_text("See you there.", &[], &[&mine[1].1]);
    mail.push(in_the_text(400, "text/plain", &hidden));
    for raw in &mail[104..] {
        let opened = mail_pgp::open(raw, &[], &Keys(&mut store)).unwrap();
        assert!(opened.encrypted, "{}", String::from_utf8_lossy(raw));
    }
    // Shown as it came, but another app opens it with the key.
    let html = format!("<p>{introduction}</p><p>{html}</p>");
    mail.push(in_the_text(500, "text/html", &html));
    // Its text isn't here.
    mail.push(numbered(&only_ann, 200));
    for raw in &mail {
        server.deliver("INBOX", raw).unwrap();
    }
    let first = first_synced(&server, &mut store, submission.account.id);
    let inbox = store.message(first).unwrap().unwrap().mailbox;
    for (uid, raw) in (1..).zip(&mail[..mail.len() - 1]) {
        let uid = engine::Uid::new(uid).unwrap();
        let id = store.message_at(inbox, uid).unwrap().unwrap().id;
        store.save_body(id, raw).unwrap();
    }
    let lost = |key: &PublicKey| mail_lost_without(&store, &key.fingerprint()).unwrap();
    let messages = |messages| MailLost { messages, unsure: 1 };
    assert_eq!(
        mine.each_ref().map(|(_, key)| lost(key)),
        [messages(105), messages(1)]
    );
}

#[test]
fn a_new_key_stays_in_use_when_the_one_it_replaced_is_extended() {
    for (generated, expired) in [(true, true), (true, false), (false, true)] {
        let (_dir, mut store) = store();
        let old = TestKey::new(&[ANN])
            .bind(Subkey::Encryption, 1, expired.then_some(10))
            .save(&mut Keys(&mut store))
            .fingerprint();
        let new = match generated {
            true => generate(&mut store, &person(ANN)).unwrap(),
            false => TestKey::new(&[ANN]).save(&mut Keys(&mut store)),
        };
        set_expiry(&mut store, &old, None).unwrap();
        let keys = own_keys(&store).unwrap();
        let now = SystemTime::now();
        let used =
            [mail_pgp::own_signing_key, mail_pgp::own_encryption_key].map(|used| used(&keys, ANN, now));
        let usable = keys
            .iter()
            .any(|key| key.fingerprint() == old && key.encrypts_for(ANN, now));
        assert_eq!(
            (used, usable),
            ([Some(&new), Some(&new)], true),
            "generated: {generated}, expired: {expired}"
        );
    }
}

#[test]
fn each_state_of_a_key_has_its_next_step() {
    let ann = || TestKey::new(&[ANN]);
    let older = || ann().certify(1, Some(20));
    let signing_until = |days| TestKey::with_signing_subkey(&[ANN]).bind(Subkey::Signing, 1, Some(days));
    let now = day(100);
    let of = |keys: &[TestKey], backed_up: bool, certificate: Option<Certified>| {
        let keys: Vec<_> = keys.iter().map(TestKey::public_key).collect();
        let backups = keys
            .iter()
            .filter(|_| backed_up)
            .map(|key| (key.fingerprint(), day(50)))
            .collect();
        let addresses = [ANN.to_owned(), BOB.to_owned()];
        let own = OwnKeys {
            keys: &keys,
            backups: &backups,
            addresses: &addresses,
            now,
        };
        let (state, key) = own.of(ANN, certificate);
        let which = key.map(|key| keys.iter().position(|other| other == key).unwrap());
        (state, state.next(), which)
    };
    let table = [
        (of(&[], false, None), KeyState::NoKey, Some(KeyStep::Create), None),
        (
            of(&[ann()], false, None),
            KeyState::NotBackedUp,
            Some(KeyStep::BackUp),
            Some(0),
        ),
        (
            of(&[ann()], true, None),
            KeyState::BackedUp(day(50)),
            None,
            Some(0),
        ),
        (
            of(&[ann().certify(1, Some(131))], true, None),
            KeyState::BackedUp(day(50)),
            None,
            Some(0),
        ),
        (
            of(&[ann().certify(1, Some(130))], true, None),
            KeyState::Expires(day(130)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(&[older(), ann().certify(1, Some(60))], true, None),
            KeyState::Expired(day(60)),
            Some(KeyStep::Extend),
            Some(1),
        ),
        (
            of(&[ann().bind(Subkey::Encryption, 1, Some(130))], true, None),
            KeyState::Expires(day(130)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(&[ann().bind(Subkey::Encryption, 1, Some(10))], true, None),
            KeyState::EncryptionExpired(day(10)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(
                &[TestKey::with_signing_subkey(&[ANN])
                    .bind(Subkey::Encryption, 1, Some(10))
                    .bind(Subkey::Signing, 1, Some(10))],
                true,
                None,
            ),
            KeyState::Expired(day(10)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(&[ann().revoke_subkey(Subkey::Encryption, 1)], false, None),
            KeyState::CannotEncrypt,
            Some(KeyStep::Create),
            Some(0),
        ),
        (
            of(&[signing_until(10)], false, None),
            KeyState::SigningExpired(day(10)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(
                &[TestKey::with_signing_subkey(&[ANN]).revoke_subkey(Subkey::Signing, 1)],
                false,
                None,
            ),
            KeyState::CannotSign,
            Some(KeyStep::Create),
            Some(0),
        ),
        (
            of(&[signing_until(130)], true, None),
            KeyState::SigningExpires(day(130)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(&[signing_until(131)], true, None),
            KeyState::BackedUp(day(50)),
            None,
            Some(0),
        ),
        (
            of(
                &[signing_until(120).bind(Subkey::Encryption, 1, Some(110))],
                true,
                None,
            ),
            KeyState::Expires(day(110)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(
                &[signing_until(110).bind(Subkey::Encryption, 1, Some(120))],
                true,
                None,
            ),
            KeyState::SigningExpires(day(110)),
            Some(KeyStep::Extend),
            Some(0),
        ),
        (
            of(
                &[ann().revoke_subkey(Subkey::Encryption, 1), signing_until(10)],
                true,
                None,
            ),
            KeyState::BackedUp(day(50)),
            None,
            Some(1),
        ),
        (
            of(&[ann().revoke(1)], true, None),
            KeyState::Revoked,
            Some(KeyStep::Create),
            Some(0),
        ),
        (
            of(&[TestKey::new(&["ann@example.net"])], true, None),
            KeyState::OtherAddress,
            Some(KeyStep::Create),
            None,
        ),
        (
            of(&[TestKey::new(&[BOB])], true, None),
            KeyState::NoKey,
            Some(KeyStep::Create),
            None,
        ),
        (
            of(&[], false, Some(Certified::SignsAndEncrypts)),
            KeyState::Certificate(Certified::SignsAndEncrypts),
            None,
            None,
        ),
        (
            of(&[], false, Some(Certified::Signs)),
            KeyState::Certificate(Certified::Signs),
            Some(KeyStep::Create),
            None,
        ),
        (
            of(&[older(), ann()], false, Some(Certified::SignsAndEncrypts)),
            KeyState::NotBackedUp,
            Some(KeyStep::BackUp),
            Some(1),
        ),
    ];
    for (row, (given, state, next, which)) in table.into_iter().enumerate() {
        assert_eq!(given, (state, next, which), "row {row}");
    }
}

#[test]
fn a_key_no_account_uses_is_in_use_elsewhere_replaced_or_for_another_address() {
    let keys = [
        TestKey::new(&[ANN]).certify(1, Some(20)),
        TestKey::new(&[ANN]),
        TestKey::new(&["alias@example.org"]),
        TestKey::new(&["ann@example.net"]),
    ]
    .map(|key| key.public_key());
    let own = OwnKeys {
        keys: &keys,
        backups: &HashMap::new(),
        addresses: &[ANN.to_owned(), "alias@example.org".to_owned()],
        now: day(100),
    };
    assert_eq!(
        [0, 2, 3].map(|key| own.spare(&keys[key])),
        [KeyState::Replaced, KeyState::NotBackedUp, KeyState::OtherAddress]
    );

    let encrypts = TestKey::with_signing_subkey(&[ANN]).bind(Subkey::Signing, 1, Some(10));
    let signer = || TestKey::new(&[ANN]);
    for (signs, state) in [
        (
            signer().revoke_subkey(Subkey::Encryption, 1),
            KeyState::CannotEncrypt,
        ),
        (
            signer().bind(Subkey::Encryption, 1, Some(10)),
            KeyState::EncryptionExpired(day(10)),
        ),
    ] {
        let keys = [signs.public_key(), encrypts.public_key()];
        let own = OwnKeys { keys: &keys, ..own };
        assert_eq!(own.of(ANN, None).1, Some(&keys[1]));
        assert_eq!(own.spare(&keys[0]), state);
    }
}

#[test]
fn each_address_has_one_row_then_come_the_keys_no_account_uses() {
    let (_directory, _profile, store, _submission) = handed_over();
    let sending_as = |email: &str| Identity {
        name: None,
        email: email.into(),
        reply_to: None,
        signature: String::new(),
    };
    let account = |id, email| Account {
        id: AccountId(id),
        identities: Identities::new(sending_as(email)),
        ..store.accounts().unwrap().remove(0)
    };
    let alias = "ann@work.example";
    let mut accounts = [account(1, ANN), account(2, ANN), account(3, BOB)];
    assert!(accounts[1].identities.add(sending_as(alias)));
    let keys = [
        TestKey::new(&[ANN, alias]).certify(1, Some(10)),
        TestKey::new(&[ANN]),
    ]
    .map(|key| key.public_key());
    let ca = Ca::new("Test CA");
    let certificates = [ca.issue_for_signing(ANN), ca.issue(alias), ca.issue(BOB)]
        .map(|identity| identity.certificate().clone());
    let own = OwnKeys {
        keys: &keys,
        backups: &HashMap::new(),
        addresses: &[ANN, alias, BOB].map(str::to_owned),
        now: SystemTime::now(),
    };
    let listed: Vec<_> = own
        .listed(&accounts, &certificates)
        .into_iter()
        .map(|row| {
            let key = row.key.and_then(|key| keys.iter().position(|other| other == key));
            (
                row.owner.map(|owner| owner.email),
                key,
                row.state,
                row.certificate,
            )
        })
        .collect();
    let both = Certified::SignsAndEncrypts;
    assert_eq!(
        listed,
        [
            (
                Some(ANN.to_owned()),
                Some(1),
                KeyState::NotBackedUp,
                Some(Certified::Signs)
            ),
            (
                Some(BOB.to_owned()),
                None,
                KeyState::Certificate(both),
                Some(both)
            ),
            (None, Some(0), KeyState::Expired(day(10)), Some(Certified::Signs)),
        ]
    );
}

#[test]
fn an_imported_public_key_is_kept_for_its_address() {
    let (_dir, mut store) = store();
    let (_bob_dir, _, bob_key) = with_key(BOB);
    let imported = import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
    assert_eq!(
        (imported, contact_keys(&store).unwrap()),
        (
            ImportedKey {
                addresses: vec![BOB.to_owned()],
                others: Vec::new(),
            },
            vec![contact(BOB, &bob_key)]
        )
    );
}

#[test]
fn a_contact_s_key_is_copied_armored_from_the_store() {
    let (_dir, mut store) = store();
    let (_bob_dir, _, bob_key) = with_key(BOB);
    import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
    let armored = armored_contact_key(&store, BOB).unwrap();
    assert_eq!(
        (
            PublicKey::from_armored(&armored).unwrap(),
            armored_contact_key(&store, "carol@example.org")
        ),
        (bob_key, Err(Error::NoneKept("carol@example.org".to_owned())))
    );
}

/// Whose address Bob's key names too.
const BOSS: &str = "boss@example.org";

#[test]
fn importing_a_key_with_another_address_keeps_that_address_s_own_key() {
    let (_dir, mut store) = store();
    let (_boss_dir, _, boss_key) = with_key(BOSS);
    import_public_key(&mut store, &boss_key.to_armored().unwrap()).unwrap();
    let both = TestKey::new(&[BOB, BOSS]).public_key();
    let imported = import_public_key(&mut store, &both.to_armored().unwrap()).unwrap();
    assert_eq!(
        (imported, contact_keys(&store).unwrap()),
        (
            ImportedKey {
                addresses: vec![BOB.to_owned()],
                others: vec![BOSS.to_owned()],
            },
            vec![contact(BOB, &both), contact(BOSS, &boss_key)]
        )
    );
}

#[test]
fn a_key_with_several_addresses_is_kept_for_each_without_another_key() {
    let (_dir, mut store) = store();
    let both = TestKey::new(&[BOB, BOSS]).public_key().to_armored().unwrap();
    let imported = import_public_key(&mut store, &both).unwrap();
    assert_eq!(
        (
            imported.addresses,
            imported.others,
            store.public_keys().unwrap().len()
        ),
        (vec![BOB.to_owned(), BOSS.to_owned()], Vec::new(), 2)
    );
}

#[test]
fn importing_what_is_no_public_key_or_names_only_those_with_another_is_refused() {
    let (_dir, mut store) = store();
    for address in [BOB, BOSS] {
        let key = TestKey::new(&[address]).public_key();
        import_public_key(&mut store, &key.to_armored().unwrap()).unwrap();
    }
    let both = TestKey::new(&[BOB, BOSS]).public_key().to_armored().unwrap();
    let refused = ["hello", &both].map(|armored| import_public_key(&mut store, armored));
    assert_eq!(
        refused,
        [
            Err(Error::NotAPublicKey),
            Err(Error::NothingImported(vec![BOB.to_owned(), BOSS.to_owned()]))
        ]
    );
}

#[test]
fn a_key_found_online_is_not_encrypted_to_until_accepted() {
    let (_dir, mut store, _) = with_key(ANN);
    let (_bob_dir, _, bob_key) = with_key(BOB);
    let found = bob_key.to_bytes().unwrap();
    store.keep_found_key(BOB, &found, KeyOrigin::Wkd).unwrap();
    let before = key_status(&mut store, ANN, &[person(BOB)]);
    set_acceptance(&mut store, BOB, &bob_key.fingerprint(), Acceptance::Accepted).unwrap();
    let after = key_status(&mut store, ANN, &[person(BOB)]);
    assert_eq!(
        (before.unaccepted, before.unknown, after.missing),
        (vec![BOB.to_owned()], Vec::new(), Vec::new())
    );
}

#[test]
fn a_pending_key_change_warns_and_keeps_encrypting_to_the_kept_key() {
    let (_bob_dir, _, bob_key) = with_key(BOB);
    let (_forger_dir, _, forged) = with_key(BOB);
    for acceptance in [Acceptance::Undecided, Acceptance::Accepted] {
        let (_dir, mut store, _) = with_key(ANN);
        offer(&mut store, &bob_key, 100);
        set_acceptance(&mut store, BOB, &bob_key.fingerprint(), acceptance).unwrap();
        offer(&mut store, &forged, 200);
        let status = key_status(&mut store, ANN, &[person(BOB)]);
        let own = own_keys(&store).unwrap();
        assert_eq!(
            (
                status.pending,
                status.missing,
                recipient_key(&store, &own, BOB).map(|key| key.fingerprint()),
                contact_keys(&store).unwrap()
            ),
            (
                vec![BOB.to_owned()],
                Vec::new(),
                Some(bob_key.fingerprint()),
                vec![ContactKey {
                    origin: KeyOrigin::Autocrypt,
                    acceptance,
                    pending: Some(forged.fingerprint()),
                    ..contact(BOB, &bob_key)
                }]
            )
        );
    }
}

#[test]
fn a_new_key_waits_even_when_the_kept_one_can_no_longer_be_encrypted_to() {
    let (_dir, mut store, _) = with_key(ANN);
    let expired = TestKey::new(&[BOB]).certify(1, Some(20)).public_key();
    let new = TestKey::new(&[BOB]).public_key();
    offer(&mut store, &expired, 100);
    offer(&mut store, &new, 200);
    let before = key_status(&mut store, ANN, &[person(BOB)]);
    decide_pending_key(&mut store, BOB, &new.fingerprint(), true).unwrap();
    let after = key_status(&mut store, ANN, &[person(BOB)]);
    let bob = || vec![BOB.to_owned()];
    assert_eq!(
        (before.missing, before.unusable, before.pending),
        (bob(), vec![(BOB.to_owned(), Unusable::Expired)], bob())
    );
    assert_eq!((after.missing, after.pending), (Vec::new(), Vec::new()));
}

#[test]
fn a_new_key_is_taken_only_as_the_one_the_user_compared_and_is_then_verified() {
    let (_dir, mut store) = store();
    let keys = [1, 2, 3].map(|_| with_key(BOB).2);
    offer(&mut store, &keys[0], 100);
    let first = keys[0].fingerprint();
    set_acceptance(&mut store, BOB, &first, Acceptance::Accepted).unwrap();
    offer(&mut store, &keys[1], 200);
    offer(&mut store, &keys[2], 300);
    let kept = |store: &Store| {
        let key = contact_keys(store).unwrap().remove(0);
        (key.fingerprint, key.acceptance, key.pending)
    };
    let [_, second, third] = keys.each_ref().map(PublicKey::fingerprint);
    let stale = decide_pending_key(&mut store, BOB, &second, true);
    assert_eq!(stale, Err(Error::ChangedSince));
    assert_eq!(kept(&store), (first, Acceptance::Accepted, Some(third.clone())));
    decide_pending_key(&mut store, BOB, &third, true).unwrap();
    assert_eq!(kept(&store), (third, Acceptance::Verified, None));
    let gone = set_acceptance(&mut store, BOB, &second, Acceptance::Verified);
    assert_eq!(gone, Err(Error::ChangedSince));
}

#[test]
fn a_rejected_key_is_not_encrypted_to_nor_looked_up_again() {
    let (_dir, mut store, _) = with_key(ANN);
    let (_bob_dir, _, bob_key) = with_key(BOB);
    import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
    set_acceptance(&mut store, BOB, &bob_key.fingerprint(), Acceptance::Rejected).unwrap();
    let status = key_status(&mut store, ANN, &[person(BOB)]);
    assert_eq!(
        (status.missing, status.unaccepted, status.unknown),
        (vec![BOB.to_owned()], Vec::new(), Vec::new())
    );
}
