//! What Merle wrote with rPGP 0.22, the version before 0.23: `fixtures/rpgp-0.22` holds, for each kind of key,
//! the secret key as the store kept it and mail encrypted to it (signed too, where 0.22 let the key sign).

use std::path::Path;

use mail_pgp::{ReadOnlyKeys, SignatureStatus, open, public_keys, timing_safe_keys};

/// Each kind of key, whether its mail is signed, and whether it may decrypt for a caller over the network.
const KINDS: [(&str, bool, bool); 7] = [
    ("curve25519", true, true),
    ("ed25519-x25519", true, true),
    ("ed25519-x448", true, false),
    ("p256", true, true),
    ("p384", false, true),
    ("p521", false, true),
    ("rsa", true, false),
];

fn fixture(name: &str) -> Vec<u8> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rpgp-0.22");
    std::fs::read(directory.join(name)).unwrap()
}

fn key(kind: &str) -> Vec<u8> {
    fixture(&format!("{kind}.key"))
}

#[test]
fn keys_and_mail_written_with_rpgp_0_22_open() {
    let keys = ReadOnlyKeys(KINDS.iter().map(|(kind, ..)| key(kind)).collect());
    let own = public_keys(&keys).unwrap();
    for ((kind, signed, _), own) in KINDS.iter().zip(&own) {
        let opened = open(&fixture(&format!("{kind}.eml")), std::slice::from_ref(own), &keys).unwrap();
        assert_eq!(
            (
                opened.message.text.as_deref().map(str::trim_end),
                opened.encrypted,
                opened.signature.map(|check| check.status)
            ),
            (
                Some("Meet at noon."),
                true,
                signed.then_some(SignatureStatus::Valid)
            ),
            "{kind}"
        );
    }
}

#[test]
fn curve25519_and_the_nist_curves_decrypt_for_a_caller_over_the_network() {
    for (kind, _, decrypts) in KINDS {
        let kept = timing_safe_keys(&ReadOnlyKeys(vec![key(kind)])).unwrap();
        assert_eq!(kept.0.len(), usize::from(decrypts), "{kind}");
    }
}
