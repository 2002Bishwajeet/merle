//! A received message through everything that reads it as OpenPGP, and the input as each form of key.
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use mail_pgp::{
    Fingerprint, PublicKey, ReadOnlyKeys, SecretKeyStore, autocrypt_key, import_secret_key, open, public_keys,
};

struct Keys(Vec<Vec<u8>>);

impl SecretKeyStore for Keys {
    fn save_secret_key(&mut self, _: &Fingerprint, key: Vec<u8>) -> mail_pgp::Result<()> {
        self.0.push(key);
        Ok(())
    }

    fn secret_keys(&self) -> mail_pgp::Result<Vec<Vec<u8>>> {
        Ok(self.0.clone())
    }
}

/// Alice's secret key, which the seeds are encrypted to, and the public keys of alice and bob.
static KEYS: LazyLock<(ReadOnlyKeys, Vec<PublicKey>)> = LazyLock::new(|| {
    let mut alice = Keys(Vec::new());
    let secret = include_str!("../../crates/pgp/tests/fixtures/alice.sec.asc");
    import_secret_key(secret, "alice-passphrase", &mut alice).expect("the fixture is a key");
    let bob = include_str!("../../crates/pgp/tests/fixtures/bob.pub.asc");
    let mut keyring = public_keys(&alice).expect("the key was just saved");
    keyring.push(PublicKey::from_armored(bob).expect("the fixture is a key"));
    (ReadOnlyKeys(alice.0), keyring)
});

fuzz_target!(|input: &[u8]| {
    let (own, keyring) = &*KEYS;
    open(input, keyring, own).ok();
    autocrypt_key(input, "bob@example.org");
    PublicKey::from_bytes(input).ok();
    if let Ok(armored) = std::str::from_utf8(input) {
        PublicKey::from_armored(armored).ok();
        import_secret_key(armored, "", &mut Keys(Vec::new())).ok();
    }
});
