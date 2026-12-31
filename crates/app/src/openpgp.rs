//! OpenPGP between the store and the screens (SPEC §3.6): reading protected mail with the keys
//! kept in the store, the keys compose shows, and the keys Autocrypt headers offer. `mail_service`
//! protects outgoing mail and has the keys Settings shows. Secret keys never leave the encrypted store
//! (ADR-0003).

use std::io::Write as _;
use std::path::Path;
use std::time::SystemTime;

use engine::{Address, KeyOrigin, LocalDraft};
use gpui_kit::SharedString;
use mail_pgp::{Fingerprint, PublicKey};
use mail_service::openpgp::usable_keys;
pub use mail_service::openpgp::{KeyStatus, Keys, Readable, key_status, outgoing, own_keys, read, sender};
use mail_service::{keyring, put_in_place, staged};
use mail_store::Store;

use crate::reasons::said;

/// Whether `key` can do now what `does` asks, [`PublicKey::signs_for`] or
/// [`PublicKey::encrypts_for`], for any of its addresses.
pub(crate) fn usable(key: &PublicKey, does: fn(&PublicKey, &str, SystemTime) -> bool) -> bool {
    let now = SystemTime::now();
    key.emails().iter().any(|email| does(key, email, now))
}

/// Where a key came from, as the trust line and Settings say it.
pub fn origin_label(origin: KeyOrigin) -> SharedString {
    match origin {
        KeyOrigin::Imported => text!("keys.origin.imported"),
        KeyOrigin::Autocrypt => "Autocrypt".into(),
        KeyOrigin::Wkd => text!("keys.origin.wkd"),
        KeyOrigin::Keyserver => "keys.openpgp.org".into(),
    }
}

/// Writes the secret key with `fingerprint` to the file `to`, armored and protected with
/// `passphrase`, readable by the user alone, and then records it as the key's last backup.
/// Protecting it runs the key's S2K: call it off the UI thread.
pub fn back_up(
    store: &mut Store,
    fingerprint: &Fingerprint,
    passphrase: &str,
    to: &Path,
) -> Result<(), String> {
    let backup = keyring::back_up(store, fingerprint, passphrase).map_err(said)?;
    let mut file = staged(to).map_err(said)?;
    file.write_all(backup.armored.as_bytes()).map_err(said)?;
    put_in_place(file, to).map_err(said)?;
    if let Err(error) = backup.record(store) {
        log::warn!("a key's backup was written, but its date wasn't kept: {error}");
    }
    Ok(())
}

/// One way a draft is protected, without words: the language can change while it waits for approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Protection {
    Unprotected,
    /// With no key when none can sign.
    SignedWith(Option<Fingerprint>),
    EncryptedTo {
        email: String,
        key: Fingerprint,
    },
}

impl Protection {
    /// Its line on the approval card, which names the fingerprint.
    pub(crate) fn line(&self) -> (SharedString, String) {
        match self {
            Self::Unprotected => (
                text!("approve.protection"),
                text!("approve.unprotected").to_string(),
            ),
            Self::SignedWith(key) => (
                text!("approve.signed_with"),
                key.as_ref()
                    .map_or_else(|| text!("approve.no_key").to_string(), Fingerprint::to_string),
            ),
            Self::EncryptedTo { email, key } => {
                let shown = mail_mime::shown_address(&Address {
                    name: None,
                    email: email.clone(),
                });
                (text!("approve.encrypted_to"), format!("{shown}: {key}"))
            }
        }
    }
}

/// How `draft`, which an agent asks to send, would be protected, and with which keys, for the
/// approval card: one for signing and one for each address it is encrypted to.
pub(crate) fn protections(store: &Store, draft: &LocalDraft) -> Vec<Protection> {
    if !draft.sign && !draft.encrypt {
        return vec![Protection::Unprotected];
    }
    let own = own_keys(store)
        .inspect_err(|error| log::warn!("the secret keys can't be read: {error}"))
        .unwrap_or_default();
    let recipients = [&draft.to, &draft.cc].into_iter().flatten();
    let usable = usable_keys(store, &own, &draft.from.email, recipients);
    let mut protections = Vec::new();
    if draft.sign {
        let key = usable.signing.map(PublicKey::fingerprint);
        protections.push(Protection::SignedWith(key));
    }
    if draft.encrypt {
        let to = usable
            .encryption
            .map(|key| (draft.from.email.clone(), key.fingerprint()))
            .into_iter()
            .chain(
                usable
                    .recipients
                    .into_iter()
                    .filter_map(|(email, key)| Some((email, key?.fingerprint()))),
            );
        let mut seen = Vec::new();
        for (email, key) in to {
            if !seen.contains(&email) {
                seen.push(email.clone());
                protections.push(Protection::EncryptedTo { email, key });
            }
        }
    }
    protections
}

#[cfg(test)]
pub(crate) mod tests {
    use engine::trust::{KnownBy, Tier};
    use engine::{Envelope, Flags, MailboxRole, MessageSummary, Query, Uid};
    use mail_mime::Draft;
    use mail_pgp::Unusable;
    use mail_service::keyring::import_public_key;
    use mail_service::openpgp::contact_key;
    use mail_service::smime;
    use mail_service::trust::{Signature, Trust, Undecryptable};
    use mail_smime::testing::{Ca, pkcs12};
    use mail_store::{Key, Order};
    use tempfile::TempDir;

    use super::*;
    use crate::texts::tests::as_written;

    fn protection_lines(store: &Store, draft: &LocalDraft) -> Vec<(&'static str, String)> {
        as_written(protections(store, draft).iter().map(Protection::line))
    }

    fn store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        (dir, store)
    }

    fn address(name: &str, email: &str) -> Address {
        Address {
            name: Some(name.into()),
            email: email.into(),
        }
    }

    fn ann() -> Address {
        address("Ann", "ann@example.org")
    }

    fn bob() -> Address {
        address("Bob", "bob@example.org")
    }

    /// A store holding `owner`'s secret key, and the public key.
    fn with_key(owner: &Address) -> (TempDir, Store, PublicKey) {
        let (dir, mut store) = store();
        let key = mail_pgp::generate_key(owner, &mut Keys(&mut store)).unwrap();
        (dir, store, key)
    }

    fn draft(from: Address, to: Address, encrypt: bool, sign: bool) -> (Draft, LocalDraft) {
        let built = Draft {
            to: vec![to.clone()],
            subject: "Plans".into(),
            text: "Meet at noon.".into(),
            ..Draft::new(&engine::Identity {
                name: from.name.clone(),
                email: from.email.clone(),
                reply_to: None,
                signature: String::new(),
            })
        };
        let local = LocalDraft {
            to: vec![to],
            subject: built.subject.clone(),
            text: built.text.clone(),
            plain: true,
            encrypt,
            sign,
            ..LocalDraft::new(1, engine::AccountId(1), from)
        };
        (built, local)
    }

    /// Ann's message to Bob, protected as asked, Bob's store, without Ann's key unless the
    /// Autocrypt header brings it, and Ann's public key.
    fn ann_to_bob(encrypt: bool, sign: bool) -> (Vec<u8>, Store, PublicKey, [TempDir; 2]) {
        let (ann_dir, mut ann_store, ann_key) = with_key(&ann());
        let (bob_dir, bob_store, bob_key) = with_key(&bob());
        ann_store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let (built, local) = draft(ann(), bob(), encrypt, sign);
        let raw = outgoing(&mut ann_store, &built, &local).unwrap();
        (raw, bob_store, ann_key, [ann_dir, bob_dir])
    }

    /// A store with a key of Ann's that expired long ago and one she revoked.
    fn with_unusable_keys() -> (TempDir, Store) {
        let (dir, mut store) = store();
        let key = || mail_pgp::testing::TestKey::new(&["ann@example.org"]);
        for key in [key().certify(1, Some(10)), key().revoke(1)] {
            key.save(&mut Keys(&mut store));
        }
        (dir, store)
    }

    #[test]
    fn a_verified_key_vouches_for_a_known_sender_and_any_other_key_is_a_mismatch() {
        let (by_ann, mut store, ann_key, _dirs) = ann_to_bob(false, true);
        let (by_another, ..) = ann_to_bob(false, true);
        let account = crate::demo::seed(&mut store, 0).unwrap();
        let mailboxes = store.mailboxes(account).unwrap();
        let inbox = mailboxes
            .iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox));
        let inbox = inbox.unwrap().0;
        let from_ann = [100, 101].map(|uid| MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                from: vec![ann()],
                ..Envelope::default()
            },
            modseq: None,
        });
        let ids = store.add_messages(inbox, &from_ann).unwrap();
        let now = SystemTime::now();
        assert!(store.know_sender("ann@example.org", KnownBy::Added, now).unwrap());
        let tier = |store: &mut Store, id, raw: &[u8]| {
            let read = read(raw.to_vec(), Some(&ann()), None, store);
            let sender = sender(store, id, &ann(), read.signer.as_ref()).unwrap();
            sender.tier
        };
        let offered = tier(&mut store, ids[0], &by_ann);
        import_public_key(&mut store, &ann_key.to_armored().unwrap()).unwrap();
        assert_eq!(
            [
                offered,
                tier(&mut store, ids[0], &by_ann),
                tier(&mut store, ids[1], &by_another)
            ],
            [Tier::NewUnauthenticated, Tier::VerifiedKey, Tier::KnownMismatch]
        );
    }

    #[test]
    fn the_approval_card_shows_protection_and_fingerprints() {
        let (_ann_dir, mut ann_store, ann_key) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        ann_store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let (_, protected) = draft(ann(), bob(), true, true);
        let (_, plain) = draft(ann(), bob(), false, false);
        assert_eq!(
            (
                protection_lines(&ann_store, &protected),
                protection_lines(&ann_store, &plain)
            ),
            (
                vec![
                    ("Signed with", ann_key.fingerprint().0),
                    (
                        "Encrypted to",
                        format!("ann@example.org: {}", ann_key.fingerprint().0)
                    ),
                    (
                        "Encrypted to",
                        format!("bob@example.org: {}", bob_key.fingerprint().0)
                    ),
                ],
                vec![("Protection", "Not signed, not encrypted".to_owned())]
            )
        );
    }

    #[test]
    fn the_approval_card_shows_an_idn_recipient_of_an_encrypted_send_as_punycode() {
        let (_ann_dir, mut ann_store, _) = with_key(&ann());
        let lookalike = address("Bob", "bob@ex\u{430}mple.org");
        let (_bob_dir, _, key) = with_key(&lookalike);
        ann_store
            .import_public_key(&lookalike.email, &key.to_bytes().unwrap())
            .unwrap();
        let (_, local) = draft(ann(), lookalike, true, false);
        assert_eq!(
            protection_lines(&ann_store, &local).last(),
            Some(&(
                "Encrypted to",
                format!("bob @ xn--exmple-4nf.org: {}", key.fingerprint().0)
            ))
        );
    }

    /// Keeps in `store` a certificate `ca` issued for `owner`, with its key, and returns it.
    fn with_certificate(store: &mut Store, ca: &Ca, owner: &Address) -> mail_smime::Identity {
        let identity = ca.issue(&owner.email);
        smime::import_pkcs12(store, &pkcs12(&identity, "pw"), "pw").unwrap();
        identity
    }

    /// Ann's messages to Bob, whose secret key and certificate are kept in `store`, each encrypted
    /// and signed and showing the picture at `url`: one with OpenPGP, one with S/MIME.
    pub(crate) fn encrypted_with_picture(store: &mut Store, url: &str) -> [Vec<u8>; 2] {
        let (_openpgp_dir, mut openpgp, _) = with_key(&ann());
        let (_smime_dir, mut smime) = self::store();
        let bob_key = mail_pgp::generate_key(&bob(), &mut Keys(store)).unwrap();
        openpgp
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let ca = Ca::new("Test CA");
        with_certificate(&mut smime, &ca, &ann());
        let identity = with_certificate(store, &ca, &bob());
        smime::keep(&mut smime, "bob@example.org", identity.certificate()).unwrap();
        let (mut built, local) = draft(ann(), bob(), true, true);
        built.rich = true;
        built.written_html = format!(r#"<p>Meet at noon.</p><img src="{url}" width="40" height="40">"#);
        [openpgp, smime].map(|mut sender| outgoing(&mut sender, &built, &local).unwrap())
    }

    #[test]
    fn a_sender_with_a_certificate_and_no_key_signs_and_encrypts_with_smime() {
        let ca = Ca::new("Test CA");
        let ((_ann_dir, mut ann_store), (_bob_dir, mut bob_store)) = (store(), store());
        with_certificate(&mut ann_store, &ca, &ann());
        let bob_identity = with_certificate(&mut bob_store, &ca, &bob());
        smime::keep(&mut ann_store, "bob@example.org", bob_identity.certificate()).unwrap();
        let (built, local) = draft(ann(), bob(), true, true);
        let raw = outgoing(&mut ann_store, &built, &local).unwrap();
        let smime = matches!(
            mail_mime::smime_payload(&raw),
            Some(mail_mime::SmimePayload::Opaque(_))
        );
        let read = read(raw, Some(&ann()), None, &mut bob_store);
        assert_eq!(
            (
                key_status(&mut ann_store, "ann@example.org", &[bob()]),
                smime,
                read.trust.encrypted,
                read.message.text
            ),
            (
                KeyStatus {
                    own: true,
                    encrypts: true,
                    smime: true,
                    ..KeyStatus::default()
                },
                true,
                true,
                Some("Meet at noon.".into())
            )
        );
    }

    #[test]
    fn a_sender_with_a_key_and_a_certificate_uses_openpgp() {
        let (_dir, mut store, _) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        with_certificate(&mut store, &Ca::new("Test CA"), &ann());
        let (built, local) = draft(ann(), bob(), true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert_eq!(
            (
                key_status(&mut store, "ann@example.org", &[bob()]).smime,
                mail_mime::pgp_payload(&raw).is_some(),
                mail_mime::smime_payload(&raw)
            ),
            (false, true, None)
        );
    }

    #[test]
    fn reading_mail_keeps_the_key_its_autocrypt_header_offers() {
        let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(false, false);
        read(raw, Some(&ann()), None, &mut bob_store);
        let kept = contact_key(&bob_store, "ann@example.org").map(|contact| contact.key.fingerprint());
        assert_eq!(kept, Some(ann_key.fingerprint()));
    }

    #[test]
    fn reading_smime_mail_keeps_the_key_its_autocrypt_header_offers() {
        let (_ann_dir, mut ann_store) = store();
        with_certificate(&mut ann_store, &Ca::new("Test CA"), &ann());
        let (built, local) = draft(ann(), bob(), false, true);
        let signed = outgoing(&mut ann_store, &built, &local).unwrap();
        let (_key_dir, _, ann_key) = with_key(&ann());
        let header = mail_pgp::autocrypt_header("ann@example.org", &ann_key).unwrap();
        let raw = [format!("Autocrypt: {header}\r\n").into_bytes(), signed].concat();
        let (_bob_dir, mut bob_store) = store();
        read(raw, Some(&ann()), None, &mut bob_store);
        let kept = contact_key(&bob_store, "ann@example.org").map(|contact| contact.key.fingerprint());
        assert_eq!(kept, Some(ann_key.fingerprint()));
    }

    #[test]
    fn the_autocrypt_header_of_mail_from_yourself_is_not_kept_as_a_contact_key() {
        let (_dir, mut store, _) = with_key(&ann());
        let (built, local) = draft(ann(), ann(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        read(raw, Some(&ann()), None, &mut store);
        assert_eq!(store.public_keys().unwrap(), Vec::new());
    }

    #[test]
    fn mail_from_a_sender_without_a_key_of_their_own_has_no_autocrypt_header() {
        let (_dir, mut store) = store();
        let (built, local) = draft(ann(), bob(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("Autocrypt:"));
    }

    #[test]
    fn the_next_message_offers_the_extended_key_in_its_autocrypt_header() {
        let (_dir, mut store) = store();
        let key = mail_pgp::testing::TestKey::new(&["ann@example.org"])
            .certify(1, Some(10))
            .save(&mut Keys(&mut store));
        let until = SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60);
        let extended = mail_pgp::set_expiry(&key.fingerprint(), Some(until), &mut Keys(&mut store)).unwrap();
        let (built, local) = draft(ann(), bob(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert_eq!(mail_pgp::autocrypt_key(&raw, "ann@example.org"), Some(extended));
    }

    #[test]
    fn a_backup_is_dated_once_its_file_is_written() {
        let (dir, mut store, key) = with_key(&ann());
        let to = dir.path().join("backup.asc");

        back_up(&mut store, &key.fingerprint(), "correct horse", &to).unwrap();
        let until = SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60);
        mail_pgp::set_expiry(&key.fingerprint(), Some(until), &mut Keys(&mut store)).unwrap();

        let armored = std::fs::read_to_string(&to).unwrap();
        let (_other_dir, mut other) = self::store();
        let restored = mail_pgp::import_secret_key(&armored, "correct horse", &mut Keys(&mut other)).unwrap();
        let backup = store.key_backup(&key.fingerprint().0).unwrap().unwrap();
        assert_eq!(
            (restored, PublicKey::from_bytes(&backup.held).unwrap()),
            (key.clone(), key)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_backup_can_be_read_by_its_user_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let (dir, mut store, key) = with_key(&ann());
        let to = dir.path().join("backup.asc");
        std::fs::write(&to, "an older backup").unwrap();
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o644)).unwrap();
        back_up(&mut store, &key.fingerprint(), "correct horse", &to).unwrap();
        let mode = std::fs::metadata(&to).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_failed_backup_stores_no_date() {
        let (dir, mut store, key) = with_key(&ann());
        let folder = dir.path().join("a folder");
        std::fs::create_dir(&folder).unwrap();
        for to in [folder, dir.path().join("nowhere").join("backup.asc")] {
            back_up(&mut store, &key.fingerprint(), "correct horse", &to).unwrap_err();
        }
        assert_eq!(store.key_backup(&key.fingerprint().0).unwrap(), None);
    }

    #[test]
    fn a_signature_without_a_key_for_the_sender_is_unverified() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(false, true);
        let eve = address("Eve", "eve@example.org");
        let read = read(raw, Some(&eve), None, &mut bob_store);
        assert_eq!(
            read.trust.signature,
            Signature::UnknownKey("eve@example.org".into())
        );
    }

    #[test]
    fn a_signature_by_a_key_not_for_the_sender_names_its_signer() {
        let (_dir, mut store, _) = with_key(&ann());
        let (built, local) = draft(ann(), ann(), false, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let eve = address("Eve", "eve@example.org");
        let read = read(raw, Some(&eve), None, &mut store);
        assert_eq!(
            read.trust.signature,
            Signature::OtherSigner("ann@example.org".into())
        );
    }

    #[test]
    fn an_encrypted_draft_read_back_from_drafts_is_not_edited() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(true, false);
        let read = read(raw, Some(&ann()), None, &mut bob_store);
        let identities = engine::Identities::new(engine::Identity {
            name: ann().name,
            email: ann().email,
            reply_to: None,
            signature: String::new(),
        });
        assert_eq!(
            mail_service::compose::editable(&read, &identities),
            Err(mail_mime::Uneditable::Encrypted)
        );
    }

    #[test]
    fn mail_none_of_your_keys_opens_says_so() {
        let (raw, _, _, _dirs) = ann_to_bob(true, false);
        let (_dir, mut carol_store, _) = with_key(&address("Carol", "carol@example.org"));
        let read = read(raw, Some(&ann()), None, &mut carol_store);
        assert_eq!(read.trust.undecryptable, Some(Undecryptable::NoKey));
    }

    #[test]
    fn encrypting_to_a_recipient_without_a_key_is_refused() {
        let (_dir, mut store, _) = with_key(&ann());
        let (built, local) = draft(ann(), bob(), true, false);
        assert_eq!(
            outgoing(&mut store, &built, &local).map_err(|error| error.to_string()),
            Err("there's no key to encrypt to bob@example.org".into())
        );
    }

    #[test]
    fn a_recipient_with_a_contact_key_is_not_missing_and_a_usable_key_is_not_lapsed() {
        let (_dir, mut store, _) = with_key(&ann());
        let (_bob_dir, _, bob_key) = with_key(&bob());
        store
            .import_public_key("bob@example.org", &bob_key.to_bytes().unwrap())
            .unwrap();
        let carol = address("Carol", "carol@example.org");
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[bob(), carol, ann()]),
            KeyStatus {
                lapsed: false,
                own: true,
                encrypts: true,
                missing: vec!["carol@example.org".into()],
                smime: false,
                unaccepted: Vec::new(),
                unusable: Vec::new(),
                unknown: vec!["carol@example.org".into()],
                pending: Vec::new(),
            }
        );
    }

    /// GnuPG's key for `Bob <bob@example.org>` that can sign but has no encryption subkey.
    const BOB_SIGNING_ONLY: &str = include_str!("../../pgp/tests/fixtures/bob-signing-only.pub.asc");

    #[test]
    fn a_recipient_whose_key_cannot_encrypt_is_missing() {
        let (_dir, mut store, _) = with_key(&ann());
        import_public_key(&mut store, BOB_SIGNING_ONLY).unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[bob()]).missing,
            vec!["bob@example.org".to_owned()]
        );
    }

    /// GnuPG's unprotected secret key for `Ann <ann@example.org>` that can sign but has no
    /// encryption subkey.
    const ANN_SIGNING_ONLY: &str = include_str!("../tests/fixtures/ann-signing-only.sec.asc");

    #[test]
    fn a_sender_whose_key_cannot_encrypt_can_only_sign() {
        let (_dir, mut store) = store();
        mail_pgp::import_secret_key(ANN_SIGNING_ONLY, "", &mut Keys(&mut store)).unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[ann()]),
            KeyStatus {
                own: true,
                encrypts: false,
                missing: vec!["ann@example.org".into()],
                ..KeyStatus::default()
            }
        );
    }

    #[test]
    fn plain_mail_goes_out_when_a_secret_key_cannot_be_read() {
        let (_dir, mut store) = store();
        store.save_secret_key("BROKEN", b"not a key").unwrap();
        let (built, local) = draft(ann(), bob(), false, false);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("Autocrypt:"));
    }

    #[test]
    fn a_recipient_whose_kept_key_no_longer_reads_is_missing() {
        let (_dir, mut store, _) = with_key(&ann());
        store.import_public_key("bob@example.org", b"not a key").unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", &[bob()]).missing,
            vec!["bob@example.org".to_owned()]
        );
    }

    /// GnuPG's key with the user IDs `Bob <bob@example.org>` and `Boss <boss@example.org>`.
    const BOB_AND_BOSS: &str = include_str!("../tests/fixtures/bob-and-boss.pub.asc");

    #[test]
    fn mail_is_encrypted_to_the_key_kept_for_each_address() {
        let (_dir, mut store, _) = with_key(&ann());
        let boss = address("Boss", "boss@example.org");
        let (_boss_dir, mut boss_store, boss_key) = with_key(&boss);
        import_public_key(&mut store, &boss_key.to_armored().unwrap()).unwrap();
        import_public_key(&mut store, BOB_AND_BOSS).unwrap();
        let (mut built, mut local) = draft(ann(), bob(), true, true);
        built.cc = vec![boss.clone()];
        local.cc = vec![boss];
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let read = read(raw, Some(&ann()), None, &mut boss_store);
        assert_eq!(read.message.text, Some("Meet at noon.".into()));
    }

    #[test]
    fn encrypting_to_another_identity_of_your_own_uses_its_key() {
        let (_dir, mut store, _) = with_key(&ann());
        let ann_work = address("Ann", "ann@work.example");
        mail_pgp::generate_key(&ann_work, &mut Keys(&mut store)).unwrap();
        assert_eq!(
            key_status(&mut store, "ann@example.org", std::slice::from_ref(&ann_work)).missing,
            Vec::<String>::new()
        );
        let (built, local) = draft(ann(), ann_work, true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let read = read(raw, Some(&ann()), None, &mut store);
        assert_eq!(read.message.text, Some("Meet at noon.".into()));
    }

    #[test]
    fn signed_mail_from_a_list_keeps_its_unsubscribe() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(false, true);
        let raw = [
            b"List-Unsubscribe: <https://lists.example.org/leave>\r\n".to_vec(),
            raw,
        ]
        .concat();
        let read = read(raw, Some(&ann()), None, &mut bob_store);
        assert_eq!(
            read.message.unsubscribe,
            Some(mail_mime::Unsubscribe::Browser(
                "https://lists.example.org/leave".into()
            ))
        );
    }

    /// GnuPG's P-384 key for Ann, an ECDSA primary key and an ECDH subkey without a passphrase, and plain mail
    /// from Bob that her mail server encrypted to it as it arrived, as Homebase's does.
    const ANN_P384: &str = include_str!("../../pgp/tests/fixtures/p384.sec.asc");
    const ENCRYPTED_AT_REST: &str = include_str!("../../pgp/tests/fixtures/encrypted-at-rest.eml");

    #[test]
    fn mail_the_server_encrypted_to_a_p384_key_is_found_and_read_with_its_attachment() {
        let (_dir, mut store) = store();
        crate::demo::seed(&mut store, 0).unwrap();
        mail_pgp::import_secret_key(ANN_P384, "", &mut Keys(&mut store)).unwrap();
        let id = crate::demo::deliver(&mut store, ENCRYPTED_AT_REST.as_bytes())
            .unwrap()
            .unwrap();
        let query = Query::parse("from:bob quarterly budget");
        let found = store.search(&query, Order::Relevance, 10).unwrap();
        let raw = store.body(id).unwrap().unwrap();
        let read = read(raw, Some(&bob()), None, &mut store);
        let [attachment] = &read.message.attachments[..] else {
            panic!("{:?}", read.message.attachments);
        };
        assert_eq!(
            (
                found.any_word,
                found.messages.iter().map(|found| found.id).collect::<Vec<_>>(),
                read.trust,
                read.message.text.as_deref().map(str::trim_end),
                attachment.name.as_deref(),
                mail_mime::part_content(&read.raw, &attachment.part)
            ),
            (
                false,
                vec![id],
                Trust {
                    encrypted: true,
                    quantum_safe: Some(false),
                    ..Trust::default()
                },
                Some("Hello Ann,\r\n\r\nthe budget is attached.\r\n\r\nBob"),
                Some("budget.csv"),
                Some(b"item,cost\r\ntea,3\r\n".to_vec())
            )
        );
    }

    /// GnuPG's clearsigned message from Bob, with nothing around the signed block.
    const INLINE_SIGNED: &str = include_str!("../../pgp/tests/fixtures/inline-signed.eml");

    #[test]
    fn an_attachment_beside_an_inline_signed_block_is_listed_as_unprotected() {
        let mut raw = INLINE_SIGNED.replace(
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
             --mix\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n",
        );
        raw.push_str(
            "--mix\r\nContent-Type: application/pdf\r\n\
             Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\r\n%PDF\r\n--mix--\r\n",
        );
        let (_dir, mut store) = store();
        let read = read(raw.clone().into_bytes(), Some(&bob()), None, &mut store);
        let attachments: Vec<_> = read
            .message
            .attachments
            .iter()
            .map(|attachment| (attachment.name.as_deref(), attachment.part.clone()))
            .collect();
        assert_eq!(
            (attachments, read.trust.unprotected_attachments, read.raw),
            (vec![(Some("invoice.pdf"), vec![2])], true, raw.into_bytes())
        );
    }

    #[test]
    fn a_sender_with_only_expired_and_revoked_keys_is_reported_lapsed_and_sends_no_key() {
        let (_dir, mut store) = with_unusable_keys();
        let (_bob_dir, _, bob_key) = with_key(&bob());
        import_public_key(&mut store, &bob_key.to_armored().unwrap()).unwrap();
        let refused = [(true, true), (true, false), (false, true)].map(|(encrypt, sign)| {
            let (built, local) = draft(ann(), bob(), encrypt, sign);
            outgoing(&mut store, &built, &local).map_err(|error| error.to_string())
        });
        let (built, local) = draft(ann(), bob(), false, false);
        let plain = outgoing(&mut store, &built, &local).unwrap();
        let no_key = "there's no key of yours for ann@example.org that can be used now";
        assert_eq!(refused, [(); 3].map(|()| Err(no_key.to_owned())));
        assert_eq!(
            (
                key_status(&mut store, "ann@example.org", &[bob()]),
                String::from_utf8_lossy(&plain).contains("Autocrypt:")
            ),
            (
                KeyStatus {
                    lapsed: true,
                    ..KeyStatus::default()
                },
                false
            )
        );
    }

    #[test]
    fn a_contact_whose_key_expired_or_was_revoked_counts_as_without_one() {
        use mail_pgp::testing::{Subkey, TestKey};
        let (_dir, mut store, own) = with_key(&ann());
        let key = || TestKey::new(&["bob@example.org"]);
        for (key, why, says) in [
            (key().certify(1, Some(10)), Unusable::Expired, "has expired"),
            (key().revoke(1), Unusable::Revoked, "has been revoked"),
            (
                key().bind(Subkey::Encryption, 1, Some(10)),
                Unusable::NoEncryptionSubkey,
                "can't encrypt",
            ),
        ] {
            import_public_key(&mut store, &key.public_key().to_armored().unwrap()).unwrap();
            let (built, local) = draft(ann(), bob(), true, true);
            assert_eq!(
                (
                    key_status(&mut store, "ann@example.org", &[bob()]),
                    outgoing(&mut store, &built, &local).map_err(|error| error.to_string()),
                    protection_lines(&store, &local)
                ),
                (
                    KeyStatus {
                        own: true,
                        encrypts: true,
                        missing: vec!["bob@example.org".into()],
                        unusable: vec![("bob@example.org".into(), why)],
                        ..KeyStatus::default()
                    },
                    Err(format!("the key for bob@example.org {says}")),
                    vec![
                        ("Signed with", own.fingerprint().0),
                        (
                            "Encrypted to",
                            format!("ann@example.org: {}", own.fingerprint().0)
                        ),
                    ]
                )
            );
        }
    }

    #[test]
    fn a_new_key_is_used_over_expired_and_revoked_ones() {
        let (_dir, mut store) = with_unusable_keys();
        let new = mail_pgp::generate_key(&ann(), &mut Keys(&mut store)).unwrap();
        let (built, local) = draft(ann(), ann(), true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        let status = key_status(&mut store, "ann@example.org", &[ann()]);
        assert_eq!(
            (
                (status.own, status.encrypts, status.missing),
                mail_pgp::autocrypt_key(&raw, "ann@example.org").map(|key| key.fingerprint()),
                protection_lines(&store, &local)
            ),
            (
                (true, true, Vec::new()),
                Some(new.fingerprint()),
                vec![
                    ("Signed with", new.fingerprint().0),
                    (
                        "Encrypted to",
                        format!("ann@example.org: {}", new.fingerprint().0)
                    ),
                ]
            )
        );
    }

    #[test]
    fn a_sender_with_a_certificate_and_only_expired_and_revoked_keys_uses_smime() {
        let (_dir, mut store) = with_unusable_keys();
        with_certificate(&mut store, &Ca::new("Test CA"), &ann());
        let (built, local) = draft(ann(), ann(), true, true);
        let raw = outgoing(&mut store, &built, &local).unwrap();
        assert_eq!(
            (
                key_status(&mut store, "ann@example.org", &[ann()]).smime,
                mail_mime::smime_payload(&raw).is_some()
            ),
            (true, true)
        );
    }

    #[test]
    fn autocrypt_offers_the_key_that_encrypts_not_the_one_that_only_signs() {
        use mail_pgp::testing::{Subkey, TestKey};
        let (_dir, mut store) = store();
        let (built, local) = draft(ann(), ann(), true, true);
        let (_, signed) = draft(ann(), ann(), false, true);
        let signs = TestKey::new(&["ann@example.org"])
            .bind(Subkey::Encryption, 1, Some(10))
            .save(&mut Keys(&mut store));
        let offered =
            |raw: &[u8]| mail_pgp::autocrypt_key(raw, "ann@example.org").map(|key| key.fingerprint());
        let alone = offered(&outgoing(&mut store, &built, &signed).unwrap());
        let encrypts = TestKey::with_signing_subkey(&["ann@example.org"])
            .revoke_subkey(Subkey::Signing, 1)
            .save(&mut Keys(&mut store));
        let status = key_status(&mut store, "ann@example.org", &[ann()]);
        let beside = offered(&outgoing(&mut store, &built, &local).unwrap());
        assert_eq!(
            (alone, beside, status.own, status.encrypts, status.missing),
            (None, Some(encrypts.fingerprint()), true, true, Vec::new())
        );
        assert_eq!(
            protection_lines(&store, &local),
            vec![
                ("Signed with", signs.fingerprint().0),
                (
                    "Encrypted to",
                    format!("ann@example.org: {}", encrypts.fingerprint().0)
                ),
            ]
        );
    }
}
