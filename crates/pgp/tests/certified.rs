//! Keys that someone else has certified: only the key's own signatures are checked and kept.

mod common;

use std::time::SystemTime;

use common::{MemoryStore, address, draft};
use mail_pgp::testing::TestKey;
use mail_pgp::{Error, Protection, PublicKey, import_secret_key, protect};

const ANN: &str = "ann@example.org";
const BOB: &str = "bob@example.org";

fn dan() -> TestKey {
    TestKey::new(&["dan@example.org"])
}

#[test]
fn a_key_someone_else_certified_reads_as_the_key_without_it() {
    let bare = TestKey::new(&[BOB]);
    let certified = bare.clone().certified_by(&dan(), 1).public_key();

    let armored = PublicKey::from_armored(&certified.to_armored().unwrap()).unwrap();
    let binary = PublicKey::from_bytes(&certified.to_bytes().unwrap()).unwrap();

    assert_eq!((armored, binary), (bare.public_key(), bare.public_key()));
}

#[test]
fn a_secret_key_someone_else_certified_is_stored_without_it() {
    let bare = TestKey::new(&[BOB]);
    let certified = bare.clone().certified_by(&dan(), 1);
    let (mut stored, mut expected) = (MemoryStore::default(), MemoryStore::default());

    import_secret_key(&certified.to_armored(), "", &mut stored).unwrap();
    bare.save(&mut expected);

    assert_eq!(stored.0, expected.0);
}

#[test]
fn mail_can_be_encrypted_to_a_key_someone_else_certified() {
    let certified = TestKey::new(&[BOB]).certified_by(&dan(), 1).public_key();
    let key = PublicKey::from_bytes(&certified.to_bytes().unwrap()).unwrap();
    let mut store = MemoryStore::default();
    TestKey::new(&[ANN]).save(&mut store);
    let message = draft(address("Ann", ANN), address("Bob", BOB));

    let protected = protect(&message, Protection::Encrypt, &[(BOB.to_owned(), key)], &store);

    assert!(protected.is_ok(), "{protected:?}");
}

#[test]
fn a_user_id_only_others_signed_is_not_an_address_of_the_key() {
    let claimed = TestKey::new(&[BOB])
        .add_unsigned_user("<boss@example.org>")
        .certified_by(&dan(), 1)
        .public_key();

    let read = PublicKey::from_bytes(&claimed.to_bytes().unwrap()).unwrap();

    assert_eq!(
        (read.emails(), read.encrypts_for(BOB, SystemTime::now())),
        (vec![BOB.to_owned()], true)
    );
}

#[test]
fn a_forged_certification_in_the_keys_own_name_still_refuses_it() {
    let forged = TestKey::new(&[BOB]).forged_by(&dan(), 1);

    let read = PublicKey::from_bytes(&forged.public_key().to_bytes().unwrap());
    let imported = import_secret_key(&forged.to_armored(), "", &mut MemoryStore::default());

    assert!(matches!(read, Err(Error::Pgp(_))), "{read:?}");
    assert!(matches!(imported, Err(Error::Pgp(_))), "{imported:?}");
}

#[test]
fn a_direct_key_signature_by_someone_else_is_dropped() {
    let bare = TestKey::new(&[BOB]);
    let signed = bare.clone().signed_directly_by(&dan(), 1);
    let (mut stored, mut expected) = (MemoryStore::default(), MemoryStore::default());

    let read = PublicKey::from_bytes(&signed.public_key().to_bytes().unwrap()).unwrap();
    import_secret_key(&signed.to_armored(), "", &mut stored).unwrap();
    bare.save(&mut expected);

    assert_eq!((read, stored.0), (bare.public_key(), expected.0));
}
