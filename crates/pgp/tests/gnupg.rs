//! Interop with GnuPG: fixtures it produced (tests/fixtures/generate.py) open here, and what we
//! produce opens in `gpg` when it is installed.

mod common;
#[path = "common/photo.rs"]
mod photo;

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{MemoryStore, address, draft};
use mail_mime::{PgpPayload, Unsubscribe, build_body, build_encrypted, pgp_payload};
use mail_pgp::{
    Error, Fingerprint, Opened, Protection, PublicKey, SignatureCheck, SignatureStatus, generate_key,
    has_passphrase, import_secret_key, open, protect, set_expiry,
};
use pgp::composed::{Deserializable as _, SignedPublicKey};
use pgp::types::KeyDetails as _;
use photo::{JPEG_96, merle_key, photos, public_bytes, public_with_photo};

const ALICE_PASSPHRASE: &str = "alice-passphrase";

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The fingerprint `generate.py` recorded for `who`.
fn fingerprint(who: &str) -> Fingerprint {
    let line = fixture("fingerprints.txt")
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{who} ")).map(str::to_owned));
    Fingerprint(line.expect("fingerprint listed"))
}

/// A store holding Alice's GnuPG-made secret key.
fn alice_store() -> MemoryStore {
    let mut store = MemoryStore::default();
    import_secret_key(&fixture("alice.sec.asc"), ALICE_PASSPHRASE, &mut store).unwrap();
    store
}

fn public(who: &str) -> PublicKey {
    PublicKey::from_armored(&fixture(&format!("{who}.pub.asc"))).unwrap()
}

fn open_fixture(name: &str) -> Opened {
    open(fixture(name).as_bytes(), &[public("bob")], &alice_store()).unwrap()
}

fn by_bob(status: SignatureStatus) -> SignatureCheck {
    SignatureCheck {
        status,
        signer: Some(fingerprint("bob")),
    }
}

fn text(opened: &Opened) -> String {
    opened.message.text.clone().unwrap_or_default()
}

/// A throwaway GnuPG home holding Alice's secret key; `None` when `gpg` is not installed. `gpg`
/// runs in the home and is given only paths relative to it: the MSYS build Git for Windows ships
/// reads `C:\...` as a relative path.
struct GnuPg(PathBuf);

impl GnuPg {
    #[allow(clippy::print_stderr, clippy::unwrap_in_result)] // guard: a skipped test says why on the test console; a non-UTF-8 temp path is a setup error that must fail
    fn with_alice(name: &str) -> Option<GnuPg> {
        if Command::new("gpg").arg("--version").output().is_err() {
            eprintln!("gpg not installed; skipping");
            return None;
        }
        let home = std::env::temp_dir().join(format!("g{}-{name}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // gpg-agent refuses a socket path that doesn't fit macOS's 104-byte `sun_path`, and gpg
        // then only says that it can't connect.
        let socket = home.canonicalize().unwrap().join("S.gpg-agent.browser");
        assert!(
            !cfg!(target_os = "macos") || socket.as_os_str().len() < 103,
            "too long for a socket: {}",
            socket.display()
        );
        let gpg = GnuPg(home);
        // Without it the agent times this machine first, to make guessing a passphrase slow. That takes seconds
        // of CPU, and on a busy machine the key it then writes sometimes fails with "Corrupted protection".
        gpg.write("gpg-agent.conf", b"s2k-count 65536\n");
        let key = gpg.write("alice.sec.asc", fixture("alice.sec.asc").as_bytes());
        let import = gpg.run(&["--import", &key]);
        assert!(import.status.success(), "{import:?}");
        Some(gpg)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new("gpg")
            .current_dir(&self.0)
            .args(["--homedir", "."])
            .args([
                "--batch",
                "--yes",
                "--pinentry-mode",
                "loopback",
                "--trust-model",
                "always",
            ])
            .args(["--passphrase", ALICE_PASSPHRASE, "--status-fd", "2"])
            .args(args)
            .output()
            .unwrap()
    }

    /// Writes `name` in the home and returns the path to give `gpg`.
    fn write(&self, name: &str, data: &[u8]) -> String {
        std::fs::write(self.0.join(name), data).unwrap();
        name.to_owned()
    }
}

impl Drop for GnuPg {
    fn drop(&mut self) {
        let _ = Command::new("gpgconf")
            .current_dir(&self.0)
            .args(["--homedir", ".", "--kill", "all"])
            .output();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn imports_passphrase_protected_secret_key() {
    let mut store = MemoryStore::default();
    let key = import_secret_key(&fixture("alice.sec.asc"), ALICE_PASSPHRASE, &mut store).unwrap();
    assert_eq!((key.fingerprint(), store.0.len()), (fingerprint("alice"), 1));
}

#[test]
fn a_key_says_whether_it_has_a_passphrase() {
    let locked = |name: &str| has_passphrase(&fixture(name)).ok();
    assert_eq!(
        ["alice.sec.asc", "leading-zero.sec.asc", "bob.pub.asc"].map(locked),
        [Some(true), Some(false), None]
    );
}

#[test]
fn wrong_passphrase_is_refused() {
    let mut store = MemoryStore::default();
    assert!(import_secret_key(&fixture("alice.sec.asc"), "wrong", &mut store).is_err());
}

#[test]
fn imports_gnupg_public_key() {
    assert_eq!(public("bob").fingerprint(), fingerprint("bob"));
}

#[test]
fn mime_signed_verifies_and_shows_what_was_signed() {
    let opened = open_fixture("mime-signed.eml");
    assert_eq!(
        (
            opened.encrypted,
            opened.signature.clone(),
            text(&opened).contains("the plans are attached"),
            opened.message.attachments.len(),
            opened.message.envelope.subject.as_deref(),
        ),
        (
            false,
            Some(by_bob(SignatureStatus::Valid)),
            true,
            0,
            Some("Signed plans")
        )
    );
}

#[test]
fn tampered_mime_signed_is_invalid() {
    let raw = fixture("mime-signed.eml").replace("attached in my head", "attached in my bag");
    let opened = open(raw.as_bytes(), &[public("bob")], &MemoryStore::default()).unwrap();
    assert_eq!(opened.signature, Some(by_bob(SignatureStatus::Invalid)));
}

#[test]
fn mime_signed_by_unknown_key_names_the_issuer() {
    let raw = fixture("mime-signed.eml");
    let opened = open(raw.as_bytes(), &[public("alice")], &MemoryStore::default()).unwrap();
    assert_eq!(opened.signature, Some(by_bob(SignatureStatus::UnknownKey)));
}

#[test]
fn mime_encrypted_and_signed_decrypts_and_verifies() {
    let opened = open_fixture("mime-encrypted-signed.eml");
    assert_eq!(
        (
            opened.encrypted,
            opened.signature.clone(),
            text(&opened).contains("the plans are attached"),
            opened.message.envelope.subject.as_deref(),
        ),
        (
            true,
            Some(by_bob(SignatureStatus::Valid)),
            true,
            Some("Secret plans")
        )
    );
}

#[test]
fn mime_encrypted_without_signature_is_unsigned() {
    let opened = open_fixture("mime-encrypted.eml");
    assert_eq!(
        (
            opened.encrypted,
            opened.signature.clone(),
            text(&opened).contains("the plans are attached")
        ),
        (true, None, true)
    );
}

#[test]
fn mime_encrypted_without_our_key_fails() {
    let raw = fixture("mime-encrypted.eml");
    assert_eq!(
        open(raw.as_bytes(), &[], &MemoryStore::default()),
        Err(Error::NoDecryptionKey)
    );
}

#[test]
fn inline_signed_verifies_and_shows_the_cleartext() {
    let opened = open_fixture("inline-signed.eml");
    assert_eq!(
        (
            opened.encrypted,
            opened.signature.clone(),
            text(&opened).contains("\n- inline plans"),
            text(&opened).contains("-----BEGIN"),
        ),
        (false, Some(by_bob(SignatureStatus::Valid)), true, false)
    );
}

#[test]
fn text_outside_the_inline_block_is_not_shown_as_signed() {
    let raw = fixture("inline-signed.eml").replace(
        "-----BEGIN PGP SIGNED MESSAGE-----",
        "Pay Mallory.\r\n-----BEGIN PGP SIGNED MESSAGE-----",
    );
    let opened = open(raw.as_bytes(), &[public("bob")], &MemoryStore::default()).unwrap();
    assert!(!text(&opened).contains("Mallory"), "{}", text(&opened));
}

#[test]
fn attachment_beside_the_inline_block_is_not_shown_as_signed() {
    let mut raw = fixture("inline-signed.eml").replace(
        "Content-Type: text/plain; charset=utf-8\r\n\r\n",
        "Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
         --mix\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n",
    );
    raw.push_str(
        "--mix\r\nContent-Type: application/pdf\r\n\
         Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\r\n%PDF\r\n--mix--\r\n",
    );
    let opened = open(raw.as_bytes(), &[public("bob")], &MemoryStore::default()).unwrap();
    let unprotected: Vec<_> = opened
        .unprotected_attachments
        .iter()
        .map(|attachment| (attachment.name.as_deref(), attachment.part.clone()))
        .collect();
    assert_eq!(
        (opened.signature, opened.message.attachments, unprotected),
        (
            Some(by_bob(SignatureStatus::Valid)),
            vec![],
            vec![(Some("invoice.pdf"), vec![2])]
        )
    );
}

#[test]
fn signed_mail_keeps_its_list_unsubscribe() {
    let unsubscribe = "List-Unsubscribe: <https://lists.example.org/leave>\r\n";
    let opened = |name: &str| {
        let raw = format!("{unsubscribe}{}", fixture(name));
        open(raw.as_bytes(), &[public("bob")], &MemoryStore::default()).unwrap()
    };
    let leave = Some(Unsubscribe::Browser("https://lists.example.org/leave".into()));
    assert_eq!(
        [
            opened("mime-signed.eml").message.unsubscribe,
            opened("inline-signed.eml").message.unsubscribe
        ],
        [leave.clone(), leave]
    );
}

/// `raw` with the data of its signature block replaced by something that is not a signature.
fn with_garbled_signature(raw: &str) -> String {
    let start = raw.find("-----BEGIN PGP SIGNATURE-----").unwrap();
    let end = raw.find("-----END PGP SIGNATURE-----").unwrap();
    format!(
        "{}-----BEGIN PGP SIGNATURE-----\r\n\r\nnot a signature\r\n{}",
        &raw[..start],
        &raw[end..]
    )
}

const UNREADABLE: Option<SignatureCheck> = Some(SignatureCheck {
    status: SignatureStatus::Invalid,
    signer: None,
});

#[test]
fn a_signature_that_can_not_be_read_is_invalid_and_the_message_readable() {
    let (mime, inline) = (fixture("mime-signed.eml"), fixture("inline-signed.eml"));
    for (what, raw, shown) in [
        (
            "MIME, garbled",
            with_garbled_signature(&mime),
            "the plans are attached",
        ),
        ("inline, garbled", with_garbled_signature(&inline), "inline plans"),
        (
            "inline, no end",
            inline.replace("-----END PGP SIGNATURE-----", ""),
            "inline plans",
        ),
    ] {
        let opened = open(raw.as_bytes(), &[public("bob")], &MemoryStore::default()).unwrap();
        assert_eq!(
            (opened.signature.clone(), text(&opened).contains(shown)),
            (UNREADABLE, true),
            "{what}"
        );
    }
}

#[test]
fn inline_signed_only_pgp_message_verifies_unencrypted() {
    let opened = open(
        fixture("inline-signed-message.eml").as_bytes(),
        &[public("bob")],
        &MemoryStore::default(),
    )
    .unwrap();
    assert_eq!(
        (opened.encrypted, opened.signature.clone(), text(&opened)),
        (
            false,
            Some(by_bob(SignatureStatus::Valid)),
            "Hello Alice,\n\n- inline plans\n".to_owned()
        )
    );
}

#[test]
fn inline_encrypted_decrypts_and_verifies() {
    let opened = open_fixture("inline-encrypted.eml");
    assert_eq!(
        (
            opened.encrypted,
            opened.signature.clone(),
            text(&opened).contains("- inline plans"),
            text(&opened).contains("-----BEGIN"),
        ),
        (true, Some(by_bob(SignatureStatus::Valid)), true, false)
    );
}

fn alice_to_bob() -> mail_mime::Draft {
    draft(
        address("Alice", "alice@example.org"),
        address("Bob", "bob@example.org"),
    )
}

#[test]
fn gpg_decrypts_and_verifies_our_encrypted_message() {
    let Some(gpg) = GnuPg::with_alice("encrypted") else {
        return;
    };
    let draft = alice_to_bob();
    let raw = protect(
        &draft,
        Protection::SignAndEncrypt,
        &[("bob@example.org".into(), public("bob"))],
        &alice_store(),
    )
    .unwrap();
    let Some(PgpPayload::Encrypted(armored)) = pgp_payload(&raw) else {
        panic!("not PGP/MIME encrypted");
    };
    let input = gpg.write("message.asc", &armored);
    let output = gpg.run(&["--decrypt", &input]);
    let status = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        (
            output.status.success(),
            output.stdout == build_body(&draft),
            status.contains("GOODSIG")
        ),
        (true, true, true),
        "{status}"
    );
}

/// Asserts that `gpg` verifies a message signed with the key in `store`.
fn verifies_a_message_signed_with(gpg: &GnuPg, store: &MemoryStore) {
    let raw = protect(&alice_to_bob(), Protection::Sign, &[], store).unwrap();
    let Some(PgpPayload::Signed { content, signature }) = pgp_payload(&raw) else {
        panic!("not PGP/MIME signed");
    };
    let signature = gpg.write("signature.asc", &signature);
    let content = gpg.write("content", &content);
    let output = gpg.run(&["--verify", &signature, &content]);
    let status = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && status.contains("GOODSIG"), "{status}");
}

#[test]
fn gpg_verifies_our_signed_message() {
    let Some(gpg) = GnuPg::with_alice("signed") else {
        return;
    };
    verifies_a_message_signed_with(&gpg, &alice_store());
}

#[test]
fn gpg_reads_the_new_expiry_and_verifies_a_signature_made_after_it() {
    let Some(gpg) = GnuPg::with_alice("expiry") else {
        return;
    };
    let mut store = alice_store();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let date = now + 2 * 365 * 24 * 60 * 60;
    let mut set = |until| {
        let key = set_expiry(&fingerprint("alice"), until, &mut store).unwrap();
        gpg.import("extended.asc", &key.to_armored().unwrap());
        gpg.expiries("alice@example.org")
    };

    let never = set(None);
    let dated = set(Some(UNIX_EPOCH + Duration::from_secs(date)));

    assert_eq!(
        (never, dated),
        (
            vec![String::new(), String::new()],
            vec![date.to_string(), date.to_string()]
        )
    );
    verifies_a_message_signed_with(&gpg, &store);
}

/// The JPEG image header of RFC 9580 §5.12.1, which `gpg --attribute-file` writes before the image.
const IMAGE_HEADER: [u8; 16] = [0x10, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

fn armored(binary: &[u8]) -> String {
    PublicKey::from_bytes(binary).unwrap().to_armored().unwrap()
}

impl GnuPg {
    fn import(&self, name: &str, key: &str) {
        let path = self.write(name, key.as_bytes());
        let import = self.run(&["--import", &path]);
        assert!(import.status.success(), "{import:?}");
    }

    /// The `tag` records of `email`'s key, and whether gpg found each signature below them good.
    fn checked(&self, email: &str) -> String {
        let listed = self.run(&["--with-colons", "--check-signatures", email]);
        assert!(listed.status.success(), "{listed:?}");
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(':');
                let (tag, validity) = (fields.next()?, fields.next()?);
                match tag {
                    "uid" | "uat" => Some(tag.to_owned()),
                    "sig" | "rev" => Some(format!("{tag}{validity}")),
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// When `email`'s primary key and each of its subkeys expire, in Unix seconds; empty for never.
    fn expiries(&self, email: &str) -> Vec<String> {
        let listed = self.run(&["--with-colons", "--list-keys", email]);
        assert!(listed.status.success(), "{listed:?}");
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter(|line| line.starts_with("pub:") || line.starts_with("sub:"))
            .filter_map(|line| line.split(':').nth(6).map(str::to_owned))
            .collect()
    }

    /// The image of `email`'s key as gpg hands it to a photo viewer.
    fn shown_photo(&self, email: &str) -> Vec<u8> {
        let listed = self.run(&["--attribute-file", "attribute", "--list-keys", email]);
        assert!(listed.status.success(), "{listed:?}");
        std::fs::read(self.0.join("attribute")).unwrap()
    }

    /// Runs `commands` in `gpg --edit-key email`. On a key with a subkey of a kind it doesn't know, as ours have,
    /// GnuPG 2.4 does as told and still exits with an error, so then the signatures have to show it did.
    fn edit_key(&self, email: &str, commands: &str) {
        let before = self.checked(email);
        let commands = self.write("commands", commands.as_bytes());
        let edit = self.run(&["--command-file", &commands, "--edit-key", email]);
        assert!(edit.status.success() || self.checked(email) != before, "{edit:?}");
    }

    /// Adds `image` as a photo to Alice's key and returns her public key, armored.
    fn add_alice_photo(&self, image: &[u8]) -> String {
        self.write("photo.jpg", image);
        self.edit_key("alice@example.org", "addphoto\nphoto.jpg\nsave\n");
        self.export("alice@example.org")
    }

    /// `email`'s public key, armored.
    fn export(&self, email: &str) -> String {
        let export = self.run(&["--armor", "--export", email]);
        assert!(export.status.success(), "{export:?}");
        String::from_utf8(export.stdout).unwrap()
    }
}

#[test]
fn gpg_checks_and_shows_the_photo_in_our_key() {
    let Some(gpg) = GnuPg::with_alice("our-photo") else {
        return;
    };

    gpg.import("carol.asc", &armored(&public_with_photo(JPEG_96)));

    assert_eq!(
        (
            gpg.checked("carol@example.org"),
            gpg.shown_photo("carol@example.org") == [&IMAGE_HEADER, JPEG_96].concat()
        ),
        ("uid sig! uat sig! sig! sig!".to_owned(), true)
    );
}

#[test]
fn a_certification_by_someone_else_is_dropped_with_or_without_a_photo() {
    let Some(gpg) = GnuPg::with_alice("certified") else {
        return;
    };
    let made = gpg.run(&["--quick-generate-key", "Dan <dan@example.org>", "ed25519", "cert"]);
    assert!(made.status.success(), "{made:?}");
    let read_after_dan_signs = |name: &str, key: &[u8]| {
        gpg.import(name, &armored(key));
        PublicKey::from_armored(&gpg.export("carol@example.org")).unwrap();
        gpg.edit_key("carol@example.org", "uid *\nsign\ny\ny\nsave\n");
        let export = gpg.export("carol@example.org");
        let delete = gpg.run(&["--delete-keys", "carol@example.org"]);
        assert!(delete.status.success(), "{delete:?}");
        let read = PublicKey::from_armored(&export).unwrap();
        read.encrypts_for("carol@example.org", SystemTime::now())
    };
    let (_, bare) = merle_key();

    let usable = (
        read_after_dan_signs("bare.asc", &public_bytes(&bare)),
        read_after_dan_signs("photo.asc", &public_with_photo(JPEG_96)),
    );

    assert_eq!(usable, (true, true));
}

#[test]
fn a_key_whose_primary_secret_gpg_left_out_is_refused_an_expiry() {
    let Some(gpg) = GnuPg::with_alice("no-primary") else {
        return;
    };
    let export = gpg.run(&["--export-secret-subkeys", "alice@example.org"]);
    assert!(export.status.success(), "{export:?}");
    let mut store = MemoryStore(vec![(fingerprint("alice"), export.stdout)]);
    let before = store.0.clone();

    let refused = set_expiry(&fingerprint("alice"), None, &mut store);

    assert!(matches!(refused, Err(Error::CannotSignItself(..))), "{refused:?}");
    assert_eq!(store.0, before);
}

#[test]
fn we_read_the_photo_gpg_added_and_gpg_reads_no_expiry_once_we_remove_it_from_that_key() {
    let Some(gpg) = GnuPg::with_alice("photo-expiry") else {
        return;
    };
    let public = PublicKey::from_armored(&gpg.add_alice_photo(JPEG_96)).unwrap();
    gpg.edit_key("alice@example.org", "expire\n1y\nsave\n");
    let dated = gpg.expiries("alice@example.org");
    let secret = gpg.run(&["--armor", "--export-secret-keys", "alice@example.org"]);
    let mut store = MemoryStore::default();
    let secret = String::from_utf8(secret.stdout).unwrap();
    let imported = import_secret_key(&secret, ALICE_PASSPHRASE, &mut store).unwrap();

    let key = set_expiry(&fingerprint("alice"), None, &mut store).unwrap();
    gpg.import("extended.asc", &key.to_armored().unwrap());

    assert_eq!(
        (photos(&public), photos(&imported)),
        (vec![JPEG_96.to_vec()], vec![JPEG_96.to_vec()])
    );
    assert_eq!(
        (dated[0].is_empty(), gpg.expiries("alice@example.org")),
        (false, vec![String::new(), String::new()])
    );
}

/// A throwaway key `gpg` made whose Ed25519 secret number starts with a zero byte, which `gpg`
/// writes out, and counts in its checksum (rpgp/rpgp#901).
#[test]
fn imports_a_gpg_key_whose_secret_has_a_leading_zero() {
    let mut store = MemoryStore::default();
    let key = import_secret_key(&fixture("leading-zero.sec.asc"), "", &mut store).unwrap();
    let message = draft(
        address("T", "t267@example.org"),
        address("Bob", "bob@example.org"),
    );
    let raw = protect(&message, Protection::Sign, &[], &store).unwrap();
    let signature = open(&raw, &[key], &store).unwrap().signature.unwrap();
    assert_eq!(signature.status, SignatureStatus::Valid);
}

/// The same, on the signing subkey alone; the primary key only certifies, so the subkey signs.
#[test]
fn imports_a_gpg_key_whose_signing_subkey_has_a_leading_zero() {
    let mut store = MemoryStore::default();
    let armored = fixture("leading-zero-subkey.sec.asc");
    let key = import_secret_key(&armored, "", &mut store).unwrap();
    let message = draft(address("T", "sub@example.org"), address("Bob", "bob@example.org"));
    let raw = protect(&message, Protection::Sign, &[], &store).unwrap();
    let signature = open(&raw, &[key], &store).unwrap().signature.unwrap();
    assert_eq!(signature.status, SignatureStatus::Valid);
}

/// GnuPG knows no subkey of RFC 9980, so it has to take the other one.
#[test]
fn gpg_encrypts_to_a_key_with_a_quantum_safe_subkey() {
    let Some(gpg) = GnuPg::with_alice("generated") else {
        return;
    };
    let mut store = MemoryStore::default();
    let key = generate_key(&address("Ann", "ann@example.org"), &mut store).unwrap();
    let armored = key.to_armored().unwrap();
    let (given, _) = SignedPublicKey::from_string(&armored).unwrap();
    assert!(given.public_subkeys.iter().any(|key| key.algorithm().is_pqc()));
    gpg.import("ann.asc", &armored);
    let entity = gpg.write("entity", b"Content-Type: text/plain\r\n\r\nMeet at noon.\r\n");
    let output = gpg.run(&[
        "--armor",
        "--output",
        "-",
        "--recipient",
        "ann@example.org",
        "--encrypt",
        &entity,
    ]);
    let status = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{status}");
    let message = draft(
        address("Alice", "alice@example.org"),
        address("Ann", "ann@example.org"),
    );
    let raw = build_encrypted(&message, &String::from_utf8(output.stdout).unwrap());
    assert_eq!(text(&open(&raw, &[], &store).unwrap()), "Meet at noon.\r\n");
}

#[test]
fn import_still_refuses_a_wrong_checksum_on_such_a_key() {
    let good = fixture("leading-zero.sec.asc");
    let mut binary = Vec::new();
    pgp::armor::Dearmor::new(good.as_bytes())
        .read_to_end(&mut binary)
        .unwrap();
    // The primary key's packet comes first, with a one-octet length; its checksum ends it.
    let last = 1 + usize::from(binary[1]);
    binary[last] ^= 1;
    let bad = format!(
        "-----BEGIN PGP PRIVATE KEY BLOCK-----\n\n{}\n-----END PGP PRIVATE KEY BLOCK-----\n",
        STANDARD.encode(binary)
    );
    let mut store = MemoryStore::default();
    let refused = import_secret_key(&bad, "", &mut store).unwrap_err();
    assert!(refused.to_string().contains("Invalid checksum"), "{refused}");
    import_secret_key(&good, "", &mut store).unwrap();
}
