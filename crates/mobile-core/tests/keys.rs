//! The user's own keys and those of other people, as Settings › Encryption shows and changes them.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use engine::{Envelope, Flags, MailboxId, MessageSummary, Uid};
use mail_pgp::PublicKey;
use mail_pgp::testing::{TestKey, encrypted_text};
use mail_service::openpgp::Keys;
use mail_store::{Key, Store};
use mobile_core::{
    EncryptionSettings, FolderRole, KeyDecision, KeyDeletion, MailError, MailStore, NamedAddress, OtherKey,
    OwnKeyRow, OwnKeyState, OwnKeyStep, TheirKeyState,
};
use tempfile::TempDir;

const BEA: &str = "bea@example.org";
const STUDIO: &str = "studio@example.net";
const HUGO: &str = "hugo@example.org";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn samples() -> (TempDir, Arc<MailStore>) {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("mail.db");
    let store = Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap());
    store.add_sample_mail(9).unwrap();
    (directory, store)
}

/// The store itself, as a sync opens it beside the app.
fn beside(directory: &TempDir) -> Store {
    let path = directory.path().join("mail.db");
    Store::open(&path, &Key::from_bytes([0x11; 32])).unwrap()
}

/// Has a sync store an email with `text` in the inbox, under the number `uid`.
fn arrives(directory: &TempDir, store: &MailStore, uid: u32, text: &str) {
    let mut folders = store.folders().unwrap().into_iter();
    let inbox = folders.find(|folder| folder.role == FolderRole::Inbox).unwrap();
    let summary = MessageSummary {
        uid: Uid::new(uid).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            message_id: Some(format!("{uid}@example.org")),
            ..Envelope::default()
        },
        modseq: None,
    };
    let mut beside = beside(directory);
    let ids = beside.add_messages(MailboxId(inbox.id), &[summary]).unwrap();
    let raw = format!("Content-Type: text/plain\n\n{text}").replace('\n', "\r\n");
    beside.save_body(ids[0], raw.as_bytes()).unwrap();
}

fn beas(store: &MailStore) -> OwnKeyRow {
    store.own_keys().unwrap().remove(0)
}

fn fingerprint(row: &OwnKeyRow) -> String {
    row.key.as_ref().unwrap().fingerprint.clone()
}

fn why<T: std::fmt::Debug>(refused: Result<T, MailError>) -> String {
    match refused {
        Err(MailError::CannotDo { why }) => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_key_is_backed_up_only_once_the_app_has_saved_it() {
    let (_directory, store) = samples();
    let before = beas(&store);
    let key = before.key.clone().unwrap();
    assert_eq!(before.owner.unwrap().email, BEA);
    assert_eq!(
        (
            before.state,
            before.words.as_str(),
            before.usage.as_str(),
            before.next
        ),
        (
            OwnKeyState::NotBackedUp,
            "Not backed up",
            "In use",
            Some(OwnKeyStep::BackUp)
        )
    );
    assert!(key.groups.iter().all(|group| group.len() == 4));
    assert_eq!(key.groups.concat(), key.fingerprint);

    let back_up = |passphrase: &str| {
        let backup = store.clone().back_up_key(&key.fingerprint, passphrase.to_owned());
        backup.map_err(|error| why::<()>(Err(error)))
    };
    assert_eq!(
        back_up("").err().unwrap(),
        "Choose a passphrase to protect the file."
    );
    let backup = back_up("correct horse").unwrap();
    assert_eq!(backup.file_name(), "bea@example.org-secret-key.asc");
    assert_eq!(
        beas(&store).state,
        OwnKeyState::NotBackedUp,
        "nothing is saved yet"
    );

    backup.saved().unwrap();
    let after = beas(&store);
    assert_eq!((after.state, after.next), (OwnKeyState::BackedUp, None));
    let day = after.day.unwrap();
    assert!(SystemTime::now().duration_since(day).unwrap() < DAY);
    assert_eq!(after.key.unwrap().backed_up, Some(day));

    let (_other_directory, other) = samples();
    let import = |passphrase: &str| other.import_own_key(backup.armored(), passphrase.to_owned());
    assert_eq!(
        why(import("wrong horse")),
        "Couldn't import the key. Check its passphrase, and that it is an armored secret key."
    );
    assert_eq!(import("correct horse").unwrap(), key.fingerprint);
}

#[test]
fn a_new_key_takes_over_and_one_can_be_put_first_extended_and_copied() {
    let (_directory, store) = samples();
    let old = fingerprint(&beas(&store));
    store.make_key(BEA).unwrap();
    let new = fingerprint(&beas(&store));
    assert_ne!(new, old);
    let rows = store.own_keys().unwrap();
    assert_eq!((rows.len(), &rows[1].owner), (2, &None));
    assert_eq!(
        (rows[1].state, fingerprint(&rows[1])),
        (OwnKeyState::Replaced, old.clone())
    );
    assert_eq!(
        why(store.make_key("nobody@example.org")),
        "No account sends from nobody@example.org."
    );

    store.set_key_expiry(old.clone(), Some(2)).unwrap();
    assert_eq!(fingerprint(&beas(&store)), new, "an old key extended stays old");
    store.put_key_first(&old).unwrap();
    let key = beas(&store).key.unwrap();
    assert_eq!(key.fingerprint, old);
    let lasts = key.expires.unwrap().duration_since(SystemTime::now()).unwrap();
    assert!((729 * DAY..=731 * DAY).contains(&lasts), "{lasts:?}");
    store.set_key_expiry(old.clone(), None).unwrap();
    assert_eq!(beas(&store).key.unwrap().expires, None);

    assert_eq!(
        why(store.set_key_expiry(old.clone(), Some(u32::MAX))),
        "Pick an earlier day."
    );

    let public = store.own_public_key(&old).unwrap();
    assert!(public.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
    assert_eq!(
        why(store.import_own_key(public, String::new())),
        "That isn't a secret key. Paste the whole block, from its BEGIN line to its END line."
    );
}

#[test]
fn an_older_copy_of_a_key_is_refused_in_words() {
    let (_directory, store) = samples();
    let older = TestKey::new(&[BEA]);
    let newer = older.clone().renew_encryption_subkey(1);
    let import = |key: &TestKey| store.import_own_key(key.to_armored(), String::new());
    import(&older).unwrap();
    import(&newer).unwrap();
    assert_eq!(why(import(&older)), "You already have a newer copy of this key.");
}

#[test]
fn deleting_a_key_says_first_what_mail_is_lost_with_it() {
    let (directory, store) = samples();
    let key = fingerprint(&beas(&store));
    let told = store.key_deletion(&key).unwrap();
    assert_eq!(
        told,
        KeyDeletion {
            fingerprint: key.clone(),
            emails: 2,
            unsure: 0,
            backed_up: false,
            words: "2 emails on this phone can only be read with this key. There may be more on the server that this \
                    phone hasn't downloaded. It was never backed up, so nothing can bring the key back."
                .to_owned(),
        }
    );
    let backup = store.clone().back_up_key(&key, "correct horse".to_owned());
    backup.unwrap().saved().unwrap();
    let words = store.key_deletion(&key).unwrap().words;
    assert!(
        words.ends_with(" Only your backup can bring the key back."),
        "{words}"
    );

    let refused = |told: &KeyDeletion| why(store.delete_own_key(&key, told));
    let more = "More mail that needs this key has come since. Look again at what you would lose.";
    let public = mail_service::openpgp::own_keys(&beside(&directory))
        .unwrap()
        .remove(0);
    assert_eq!(public.fingerprint().0, key);
    let hidden = || encrypted_text("Hi", &[], &[&public]);
    arrives(&directory, &store, 9001, &hidden());
    assert_eq!(refused(&told), more);
    let told = store.key_deletion(&key).unwrap();
    assert_eq!((told.emails, told.unsure), (2, 1));
    assert!(
        told.words.starts_with(
            "2 emails on this phone can only be read with this key. 1 email doesn't say which key it needs. There may"
        ),
        "{}",
        told.words
    );
    arrives(&directory, &store, 9002, &hidden());
    let introduction = "Read this once you are home. ".repeat(10);
    let block = encrypted_text("Hi", &[&public], &[]);
    arrives(&directory, &store, 9003, &format!("{introduction}\n\n{block}"));
    let latest = store.key_deletion(&key).unwrap();
    assert_eq!((latest.emails, latest.unsure), (3, 2));
    assert!(
        latest.words.starts_with(
            "3 emails on this phone can only be read with this key. 2 emails don't say which key they need. There may"
        ),
        "{}",
        latest.words
    );
    let less = KeyDeletion { unsure: 2, ..told };
    assert_eq!(refused(&less), more);
    let other = KeyDeletion {
        fingerprint: "AB12".to_owned(),
        ..latest.clone()
    };
    assert_eq!(
        refused(&other),
        "That was about another key. Look again at what you would lose."
    );
    let opens = || {
        let mut folders = store.folders().unwrap().into_iter();
        let inbox = folders
            .find(|folder| folder.role == FolderRole::Inbox)
            .unwrap()
            .id;
        let listed = store.conversations(inbox, None).unwrap().into_iter();
        let rows = store.threads(inbox, listed.map(|listed| listed.id).collect());
        let mut rows = rows.unwrap().into_iter();
        let row = rows.find(|row| row.subject.as_deref() == Some("Keys to the flat on rue Lepic"));
        let thread = store.conversation(inbox, row.unwrap().id).unwrap();
        store
            .open_message(thread.messages[0].id, false)
            .unwrap()
            .decrypted
    };
    assert!(opens(), "a refused deletion deletes nothing");
    store.delete_own_key(&key, &latest).unwrap();
    assert!(!opens());
    assert_eq!(beas(&store).state, OwnKeyState::NoKey);
    assert_eq!(
        why(store.key_deletion(&key)),
        "This key isn't on this phone anymore."
    );
}

#[test]
fn a_key_of_an_address_no_account_has_waits_beside_the_others() {
    let (directory, store) = samples();
    TestKey::new(&["old@example.net"]).save(&mut Keys(&mut beside(&directory)));
    let rows = store.own_keys().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[1].words.as_str(), rows[1].usage.as_str(), rows[1].next),
        (
            "Key for another address",
            "For another address",
            Some(OwnKeyStep::Make)
        )
    );
    store.make_key(STUDIO).unwrap();
    assert_eq!(store.own_keys().unwrap().len(), 3);
}

#[test]
fn other_peoples_keys_are_searched_and_told_apart_with_new_ones_first() {
    let (_directory, store) = samples();
    let emails = store.their_keys("").unwrap();
    assert_eq!(emails[0], HUGO);
    let rows = store.their_key_rows(emails).unwrap();
    let mut told: Vec<_> = rows
        .iter()
        .map(|row| (row.person.name.as_str(), row.state, row.words.as_str()))
        .collect();
    told.sort_by_key(|(name, ..)| *name);
    assert_eq!(
        told,
        [
            ("Carol Jones", TheirKeyState::NotChecked, "Not checked"),
            ("Hugo Brandt", TheirKeyState::SentNew, "Sent a new key"),
            ("Inès Laurent", TheirKeyState::Checked, "Checked"),
        ]
    );
    let found = |search: &str| store.their_keys(search).unwrap();
    assert_eq!(found(" INÈS "), ["ines@example.org"]);
    assert_eq!(found("example.net"), ["carol@example.net"]);
    assert!(found("nobody").is_empty());
    let rows = store.their_key_rows(vec!["nobody@example.org".to_owned()]);
    assert!(rows.unwrap().is_empty());

    let carol = store.their_key("carol@example.net").unwrap();
    assert_eq!(
        (carol.advice.as_str(), carol.new_key),
        (
            "Compare it with Carol Jones on the phone or in person. Never by mail.",
            None
        )
    );
    store
        .decide_key(
            "carol@example.net",
            carol.in_use.fingerprint,
            KeyDecision::Rejected,
        )
        .unwrap();
    let carol = store.their_key("carol@example.net").unwrap();
    assert_eq!(carol.row.state, TheirKeyState::NotUsed);
}

#[test]
fn a_new_key_is_taken_only_as_the_one_that_was_compared() {
    let (directory, store) = samples();
    let shown = store.their_key(HUGO).unwrap();
    let (old, new) = (shown.in_use, shown.new_key.unwrap());
    assert_ne!(old.fingerprint, new.fingerprint);
    assert_eq!(new.groups.concat(), new.fingerprint);
    assert!(old.checked.is_some() && new.checked.is_none());
    let offered = SystemTime::now().duration_since(new.offered.unwrap()).unwrap();
    assert!(offered < DAY, "{offered:?}");
    assert_eq!(
        why(store.remove_their_key(HUGO)),
        "They sent a new key. Compare it first, then you can remove it."
    );

    let newest = TestKey::new(&[HUGO]).public_key();
    beside(&directory)
        .collect_autocrypt_key(HUGO, &newest.to_bytes().unwrap(), SystemTime::now())
        .unwrap();
    for use_it in [true, false] {
        let late = store.decide_new_key(HUGO, new.fingerprint.clone(), use_it);
        assert!(matches!(late, Err(MailError::KeyChanged)), "{late:?}");
    }
    let still = store.their_key(HUGO).unwrap();
    assert_eq!(still.in_use.fingerprint, old.fingerprint);
    assert_eq!(still.row.state, TheirKeyState::SentNew);

    store
        .decide_new_key(HUGO, still.new_key.unwrap().fingerprint, true)
        .unwrap();
    let after = store.their_key(HUGO).unwrap();
    assert_eq!(
        (after.row.state, after.in_use.fingerprint, after.new_key),
        (TheirKeyState::Checked, newest.fingerprint().0, None)
    );
}

#[test]
fn a_contacts_key_is_copied_removed_and_imported_again() {
    let (_directory, store) = samples();
    const INES: &str = "ines@example.org";
    let armored = store.their_public_key(INES).unwrap();
    store.remove_their_key(INES).unwrap();
    assert_eq!(why(store.their_key(INES)), "No key is kept for ines@example.org.");
    assert_eq!(
        store.import_their_key(&armored, vec![INES.to_owned()]).unwrap(),
        "Imported the key for ines@example.org."
    );
    let ines = store.their_key(INES).unwrap();
    assert_eq!(
        (ines.row.state, ines.in_use.origin.as_str()),
        (TheirKeyState::Checked, "imported")
    );

    let secret = TestKey::new(&[INES]).to_armored();
    let refused = |armored: &str| {
        let importing = store.import_their_key(armored, vec![INES.to_owned()]);
        [why(store.their_key_to_import(armored)), why(importing)]
    };
    assert_eq!(refused("hello"), ["That isn't an armored public key."; 2]);
    assert_eq!(
        refused(&secret),
        ["That is a secret key. Import it with your own keys."; 2]
    );
}

#[test]
fn a_key_is_imported_only_for_the_addresses_that_were_confirmed() {
    const NOOR: &str = "noor@example.org";
    const OLGA: &str = "olga@example.org";
    const PIA: &str = "pia@example.org";
    let (_directory, store) = samples();
    let import = |key: &PublicKey, confirmed: &[&str]| {
        let confirmed = confirmed.iter().copied().map(str::to_owned).collect();
        store.import_their_key(&key.to_armored().unwrap(), confirmed)
    };
    let olgas = TestKey::new(&[OLGA]).public_key();
    import(&olgas, &[OLGA]).unwrap();

    let named = TestKey::new(&[PIA, OLGA, NOOR]).public_key();
    let asked = store.their_key_to_import(&named.to_armored().unwrap()).unwrap();
    assert_eq!(asked.fingerprint, named.fingerprint().0);
    assert_eq!(asked.groups.concat(), asked.fingerprint);
    let address = |email: &str, other| NamedAddress {
        email: email.to_owned(),
        other,
    };
    let checked = OtherKey {
        fingerprint: olgas.fingerprint().0,
        state: TheirKeyState::Checked,
        words: "Has another key, which you checked.".to_owned(),
    };
    assert_eq!(
        asked.addresses,
        [
            address(NOOR, None),
            address(OLGA, Some(checked)),
            address(PIA, None)
        ]
    );
    let kept = || {
        [NOOR, OLGA, PIA].map(|email| {
            let key = store.their_key(email).ok()?;
            Some((key.in_use.fingerprint, key.row.state))
        })
    };
    let checked = |key: &PublicKey| Some((key.fingerprint().0, TheirKeyState::Checked));
    assert_eq!(kept(), [None, checked(&olgas), None], "asking keeps nothing");

    assert_eq!(why(import(&named, &[])), "Choose whose key it is.");
    assert_eq!(
        why(import(&named, &[PIA, HUGO])),
        "The key doesn't name hugo@example.org."
    );
    assert_eq!(kept(), [None, checked(&olgas), None], "all or none");

    let told = import(&named, &[PIA]).unwrap();
    assert_eq!(told, "Imported the key for pia@example.org.");
    assert_eq!(kept(), [None, checked(&olgas), checked(&named)]);

    let newer = TestKey::new(&[OLGA]).public_key();
    let asked = store.their_key_to_import(&newer.to_armored().unwrap()).unwrap();
    assert!(
        asked.addresses[0].other.is_some(),
        "a key for one address says so too"
    );
    import(&newer, &[OLGA]).unwrap();
    assert_eq!(kept(), [None, checked(&newer), checked(&named)]);
}

#[test]
fn encryption_by_itself_and_the_search_for_keys_are_turned_on_and_off() {
    let (_directory, store) = samples();
    let set = |auto_encrypt, find_keys| {
        store.set_auto_encrypt(auto_encrypt).unwrap();
        store.set_find_keys(find_keys).unwrap();
        store.encryption_settings().unwrap()
    };
    for (auto_encrypt, find_keys) in [(false, true), (true, false)] {
        assert_eq!(
            set(auto_encrypt, find_keys),
            EncryptionSettings {
                auto_encrypt,
                find_keys
            }
        );
    }
}
