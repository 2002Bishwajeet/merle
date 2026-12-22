//! The trust line names the signer by the address the key or certificate is bound to, never by
//! the From display name, which the sender types and the signature does not cover (#398).

use app::components::Signature;
use app::openpgp::{self, Keys};
use app::smime;
use engine::{Acceptance, AccountId, Address, KeyOrigin, LocalDraft};
use mail_mime::Draft;
use mail_pgp::PublicKey;
use mail_smime::testing::{Ca, forged, pkcs12, pkcs12_of, self_signed};
use mail_smime::{Certificate, Identity};
use mail_store::{Key, Store};
use tempfile::TempDir;

const ANN: &str = "ann@example.org";
const BOB: &str = "bob@example.org";
const IMPOSTOR: &str = "Trusted Name";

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
    address(IMPOSTOR, ANN)
}

fn bob() -> Address {
    address("Bob", BOB)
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
        ..LocalDraft::new(1, AccountId(1), from)
    };
    (built, local)
}

fn assert_names_the_address(line: &str, address: &str) {
    assert!(line.contains(address) && !line.contains(IMPOSTOR), "{line}");
}

mod pgp {
    use super::*;

    fn with_key(owner: &Address) -> (TempDir, Store, PublicKey) {
        let (dir, mut store) = store();
        let key = mail_pgp::generate_key(owner, &mut Keys(&mut store)).unwrap();
        (dir, store, key)
    }

    /// Ann's message to Bob, protected as asked, Bob's store without Ann's key unless the
    /// Autocrypt header brings it, and Ann's public key.
    fn ann_to_bob(encrypt: bool, sign: bool) -> (Vec<u8>, Store, PublicKey, [TempDir; 2]) {
        let (ann_dir, mut ann_store, ann_key) = with_key(&ann());
        let (bob_dir, bob_store, bob_key) = with_key(&bob());
        ann_store
            .import_public_key(BOB, &bob_key.to_bytes().unwrap())
            .unwrap();
        let (built, local) = draft(ann(), bob(), encrypt, sign);
        let raw = openpgp::outgoing(&mut ann_store, &built, &local).unwrap();
        (raw, bob_store, ann_key, [ann_dir, bob_dir])
    }

    fn found(store: &mut Store, key: &PublicKey, acceptance: Acceptance) {
        store
            .keep_found_key(ANN, &key.to_bytes().unwrap(), KeyOrigin::Wkd)
            .unwrap();
        store.set_acceptance(ANN, acceptance).unwrap();
    }

    fn without_autocrypt(raw: &[u8]) -> Vec<u8> {
        let raw = String::from_utf8_lossy(raw);
        let mut in_header = false;
        let kept: Vec<&str> = raw
            .split_inclusive('\n')
            .filter(|line| {
                in_header = line.starts_with("Autocrypt:") || (in_header && line.starts_with([' ', '\t']));
                !in_header
            })
            .collect();
        kept.concat().into_bytes()
    }

    #[test]
    fn mail_signed_with_an_imported_key_of_the_sender_reads_as_verified() {
        let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(true, true);
        openpgp::import_public_key(&mut bob_store, &ann_key.to_armored().unwrap()).unwrap();
        let read = openpgp::read(raw, Some(&ann()), None, &mut bob_store);
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            (read.trust.encrypted, read.trust.signature, read.message.text),
            (
                true,
                Signature::Verified(ANN.into()),
                Some("Meet at noon.".into())
            )
        );
    }

    #[test]
    fn mail_signed_with_the_key_its_own_autocrypt_header_offers_is_unverified() {
        let (raw, mut bob_store, _, _dirs) = ann_to_bob(true, true);
        let read = openpgp::read(raw, Some(&ann()), None, &mut bob_store);
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            read.trust.signature,
            Signature::Undecided(ANN.into(), "Autocrypt")
        );
    }

    #[test]
    fn mail_signed_with_a_key_found_online_says_it_is_not_accepted() {
        let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(false, true);
        found(&mut bob_store, &ann_key, Acceptance::Undecided);
        let read = openpgp::read(without_autocrypt(&raw), Some(&ann()), None, &mut bob_store);
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            read.trust.signature,
            Signature::Undecided(ANN.into(), "Web Key Directory")
        );
    }

    #[test]
    fn the_senders_autocrypt_header_takes_over_an_undecided_key_found_online() {
        let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(false, true);
        found(&mut bob_store, &ann_key, Acceptance::Undecided);
        let read = openpgp::read(raw, Some(&ann()), None, &mut bob_store);
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            read.trust.signature,
            Signature::Undecided(ANN.into(), "Autocrypt")
        );
    }

    #[test]
    fn mail_signed_with_an_accepted_key_says_so() {
        let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(false, true);
        found(&mut bob_store, &ann_key, Acceptance::Accepted);
        let read = openpgp::read(raw, Some(&ann()), None, &mut bob_store);
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(read.trust.signature, Signature::Accepted(ANN.into()));
    }

    #[test]
    fn mail_signed_with_a_rejected_key_says_so() {
        let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(false, true);
        found(&mut bob_store, &ann_key, Acceptance::Rejected);
        let read = openpgp::read(raw, Some(&ann()), None, &mut bob_store);
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(read.trust.signature, Signature::Rejected(ANN.into()));
    }

    #[test]
    fn trust_line_omits_display_name_pgp() {
        let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(true, true);
        openpgp::import_public_key(&mut bob_store, &ann_key.to_armored().unwrap()).unwrap();
        let read = openpgp::read(raw, Some(&ann()), None, &mut bob_store);
        assert_names_the_address(&read.trust.summary(), ANN);
    }

    #[test]
    fn signer_named_by_address_in_every_state() {
        for acceptance in [
            Acceptance::Verified,
            Acceptance::Accepted,
            Acceptance::Undecided,
            Acceptance::Rejected,
        ] {
            let (raw, mut bob_store, ann_key, _dirs) = ann_to_bob(false, true);
            found(&mut bob_store, &ann_key, acceptance);
            let read = openpgp::read(without_autocrypt(&raw), Some(&ann()), None, &mut bob_store);
            assert_names_the_address(&read.trust.summary(), ANN);
        }
    }
}

mod smime_mail {
    use super::*;

    fn with_identity(identity: &Identity) -> (TempDir, Store) {
        let (dir, mut store) = store();
        smime::import_pkcs12(&mut store, &pkcs12(identity, "pw"), "pw").unwrap();
        (dir, store)
    }

    fn send(store: &Store, from: &str, to: &str, encrypt: bool, sign: bool) -> Vec<u8> {
        let (built, local) = draft(address(IMPOSTOR, from), address("Bob", to), encrypt, sign);
        smime::outgoing(store, &built, &local).unwrap().unwrap()
    }

    fn kept(store: &Store) -> Vec<Certificate> {
        store
            .smime_certificates()
            .unwrap()
            .into_iter()
            .filter_map(|(_, der)| Certificate::from_der(&der).ok())
            .collect()
    }

    #[test]
    fn signed_mail_from_a_trusted_certificate_reads_as_verified_and_keeps_it() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true);
        let (_dir, mut bob_store) = store();
        let read = smime::read(
            raw,
            Some(&ann()),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            (read.trust.signature, read.message.text, kept(&bob_store).len()),
            (Signature::Verified(ANN.into()), Some("Meet at noon.".into()), 1)
        );
    }

    #[test]
    fn trust_line_omits_display_name_smime() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true);
        let (_dir, mut bob_store) = store();
        let read = smime::read(
            raw,
            Some(&ann()),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_names_the_address(&read.trust.summary(), ANN);
    }

    #[test]
    fn a_certificate_that_may_only_sign_is_not_kept_to_encrypt_to() {
        let ca = Ca::new("Test CA");
        let (_ann_dir, ann_store) = with_identity(&ca.issue_for_signing(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true);
        let (_dir, mut bob_store) = store();
        let read = smime::read(
            raw,
            Some(&ann()),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            (read.trust.signature, kept(&bob_store)),
            (Signature::Verified(ANN.into()), Vec::new())
        );
    }

    #[test]
    fn a_self_signed_certificate_is_unverified_and_not_kept() {
        let (_ann_dir, ann_store) = with_identity(&self_signed(ANN));
        let raw = send(&ann_store, ANN, BOB, false, true);
        let (_dir, mut bob_store) = store();
        let read = smime::read(raw, Some(&ann()), &mut bob_store, &[]);
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            (read.trust.signature, kept(&bob_store)),
            (
                Signature::Unverified(ANN.into(), "the certificate is self-signed".into()),
                Vec::new()
            )
        );
    }

    #[test]
    fn a_certificate_issued_by_one_that_is_no_authority_is_unverified_and_not_kept() {
        let ca = Ca::new("Test CA");
        let forger = forged(&ca.issue("eve@example.org"), ANN);
        let (_eve_dir, eve_store) = with_identity(&forger);
        let raw = send(&eve_store, ANN, BOB, false, true);
        let (_dir, mut bob_store) = store();
        let read = smime::read(
            raw,
            Some(&ann()),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            (read.trust.signature, kept(&bob_store)),
            (
                Signature::Unverified(ANN.into(), "no trusted authority issued the certificate".into()),
                Vec::new()
            )
        );
    }

    #[test]
    fn mail_is_signed_with_the_sender_s_certificate_valid_now() {
        let ca = Ca::new("Test CA");
        let valid = ca.issue(ANN);
        let (_ann_dir, mut ann_store) = with_identity(&ca.issue_expired(ANN));
        smime::import_pkcs12(&mut ann_store, &pkcs12(&valid, "pw"), "pw").unwrap();
        let raw = send(&ann_store, ANN, BOB, false, true);
        let (_dir, mut bob_store) = store();
        let read = smime::read(
            raw,
            Some(&ann()),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            (read.trust.signature, kept(&bob_store)),
            (Signature::Verified(ANN.into()), vec![valid.certificate().clone()])
        );
    }

    #[test]
    fn a_correspondent_with_a_signing_and_an_encryption_certificate_gets_encrypted_mail() {
        let ca = Ca::new("Test CA");
        let (signing, encryption, bob_identity) = (
            ca.issue_for_signing(ANN),
            ca.issue_for_encryption(ANN),
            ca.issue(BOB),
        );
        let (_ann_dir, mut ann_store) = store();
        smime::import_pkcs12(&mut ann_store, &pkcs12_of(&[&signing, &encryption], "pw"), "pw").unwrap();
        let signed = send(&ann_store, ANN, BOB, false, true);
        let (_bob_dir, mut bob_store) = with_identity(&bob_identity);
        let roots = std::slice::from_ref(&ca.certificate);
        let read_by_bob = smime::read(signed, Some(&ann()), &mut bob_store, roots);
        let encrypted = send(&bob_store, BOB, ANN, true, true);
        let read_by_ann = smime::read(encrypted, Some(&bob()), &mut ann_store, roots);
        assert_names_the_address(&read_by_bob.trust.summary(), ANN);
        assert_eq!(
            (
                smime::key_status(&ann_store, ANN, &[]).map(|status| status.encrypts),
                read_by_bob.trust.signature,
                kept(&bob_store),
                read_by_ann.trust.encrypted,
                read_by_ann.message.text
            ),
            (
                Some(true),
                Signature::Verified(ANN.into()),
                vec![encryption.certificate().clone()],
                true,
                Some("Meet at noon.".into())
            )
        );
    }

    #[test]
    fn encrypted_mail_opens_with_the_recipient_s_imported_certificate() {
        let ca = Ca::new("Test CA");
        let (ann_identity, bob_identity) = (ca.issue(ANN), ca.issue(BOB));
        let (_ann_dir, mut ann_store) = with_identity(&ann_identity);
        smime::keep(&mut ann_store, BOB, bob_identity.certificate()).unwrap();
        let raw = send(&ann_store, ANN, BOB, true, true);
        let (_bob_dir, mut bob_store) = with_identity(&bob_identity);
        let read = smime::read(
            raw,
            Some(&ann()),
            &mut bob_store,
            std::slice::from_ref(&ca.certificate),
        );
        assert_names_the_address(&read.trust.summary(), ANN);
        assert_eq!(
            (read.trust.encrypted, read.trust.signature, read.message.text),
            (
                true,
                Signature::Verified(ANN.into()),
                Some("Meet at noon.".into())
            )
        );
    }
}
