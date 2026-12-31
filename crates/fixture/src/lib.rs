//! Test support for the local IMAP/POP3/SMTP fixture in `scripts/fixture/` (ADR-0007).
//!
//! Tests that talk to the server live in test binaries named `fixture_*`, which nextest runs
//! one at a time in the `fixture` group (`.config/nextest.toml`), because [`reset`] wipes the
//! server for everyone. [`start`] also takes a host-wide lock, held until the test process
//! exits, so concurrent test runs in other worktrees on the same machine wait their turn. The ports and accounts here match `scripts/fixture/lib.sh` and `seed.sh`.

mod client;
mod http;
mod leak;

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};

pub use client::{Connection, Imap, Reply, Untagged, message, multiappend};
pub use http::{HttpServer, Request};
pub use leak::shows;

/// The fixture listens on localhost only.
pub const HOST: &str = "127.0.0.1";
/// IMAP with implicit TLS.
pub const IMAPS_PORT: u16 = 31993;
/// SMTP submission with implicit TLS.
pub const SMTPS_PORT: u16 = 31465;
/// POP3 with implicit TLS.
pub const POP3S_PORT: u16 = 31995;
/// POP3 in plain text until STLS.
pub const POP3_PORT: u16 = 31110;

/// CardDAV and CalDAV, in plain HTTP.
pub const HTTP_PORT: u16 = 31080;

/// A fixture login. The username is the email address.
#[derive(Debug, Clone, Copy)]
pub struct Account {
    pub email: &'static str,
    pub password: &'static str,
}

/// Holds the seed corpus after [`reset`].
pub const ALICE: Account = Account {
    email: "alice@rust-mail.test",
    password: "alice-fixture-pw",
};
/// Starts with empty mailboxes after [`reset`].
pub const BOB: Account = Account {
    email: "bob@rust-mail.test",
    password: "bob-fixture-pw",
};

/// The `scripts/fixture` directory of the checkout the test runs in, found from the working
/// directory (nextest and `cargo test` start in the package root). A compile-time path would
/// point at a deleted worktree when a shared `CARGO_TARGET_DIR` reuses another checkout's binary.
pub fn scripts() -> PathBuf {
    scripts_above(&std::env::current_dir().expect("the working directory exists"))
}

fn scripts_above(cwd: &std::path::Path) -> PathBuf {
    cwd.ancestors()
        .map(|dir| dir.join("scripts/fixture"))
        .find(|dir| dir.join("up.sh").is_file())
        .unwrap_or_else(|| panic!("no scripts/fixture above {}", cwd.display()))
}

fn run(script: &str) {
    run_with(script, &[]);
}

fn run_with(script: &str, arguments: &[&str]) {
    let path = scripts().join(script);
    let status = Command::new(&path)
        .args(arguments)
        .status()
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(status.success(), "{} failed: {status}", path.display());
}

/// Starts the fixture server if it isn't running. Returns `false`, after printing why, when
/// podman isn't installed: the caller should return early so the test is skipped. On CI (`CI` set)
/// it panics instead, unless `FIXTURE_OPTIONAL=1` says the runner has no podman.
#[allow(clippy::print_stderr)] // guard: a skipped test says why on the test console
pub fn start() -> bool {
    if Command::new("podman").arg("--version").output().is_err() {
        let [ci, optional] = ["CI", "FIXTURE_OPTIONAL"].map(std::env::var_os);
        assert!(
            !needs_podman(ci.as_deref(), optional.as_deref()),
            "podman not found; fixture tests need it on CI (FIXTURE_OPTIONAL=1 skips them)"
        );
        eprintln!("SKIP: podman not found; fixture tests need it (see scripts/fixture/README.md)");
        return false;
    }
    hold_host_lock();
    run("up.sh");
    true
}

/// Whether a missing podman fails the test, given the values of `CI` and `FIXTURE_OPTIONAL`.
fn needs_podman(ci: Option<&OsStr>, optional: Option<&OsStr>) -> bool {
    ci.is_some_and(|ci| !ci.is_empty()) && optional.is_none_or(|optional| optional != "1")
}

/// `scripts/ui-check.sh` takes the same file. It isn't in `$TMPDIR`, which differs per harness lane.
#[cfg(unix)]
const HOST_LOCK: &str = "/tmp/rust-mail-fixture.lock";

/// One fixture server serves every checkout on the machine, so a test in one worktree could
/// otherwise reset or stop it under a test in another. The lock is released when the process
/// exits, and nextest runs each test in its own process.
fn hold_host_lock() {
    static LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| {
        #[cfg(unix)]
        let path = PathBuf::from(HOST_LOCK);
        #[cfg(not(unix))]
        let path = std::env::temp_dir().join("rust-mail-fixture.lock");
        let file = std::fs::File::create(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        file.lock().unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        file
    });
}

/// Resets the server to the seed state: alice holds the corpus, bob is empty.
pub fn reset() {
    run("seed.sh");
}

/// Adds the account `name@rust-mail.test` with `password`, until the next [`reset`].
pub fn add_account(name: &str, password: &str) {
    run_with("account.sh", &[name, password]);
}

/// Stops the server, keeping its data, as an outage would: connections drop and new ones are
/// refused until [`start`].
pub fn stop() {
    run("stop.sh");
}

/// Number of messages [`reset`] puts in alice's `mailbox` (`INBOX`, `Archive` or `Sent`).
pub fn seeded(mailbox: &str) -> usize {
    let dir = scripts().join("corpus").join(mailbox);
    std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|e| e.path().extension().is_some_and(|x| x == "eml"))
        })
        .count()
}

/// Gives reqwest, which brings no TLS provider of its own, one for this process.
pub fn give_reqwest_tls() {
    // It is there already when tests share a process.
    aws_lc_rs::default_provider().install_default().ok();
}

/// TLS client config that accepts the fixture's self-signed certificate. Tests only.
pub fn tls_config() -> Arc<ClientConfig> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    Arc::new(config)
}

/// TLS server config for a mail server a test scripts, which shows `certificate` and has its PKCS#8 `key`.
/// [`tls_config`] accepts it.
pub fn server_tls_config(certificate: Vec<u8>, key: Vec<u8>) -> Arc<ServerConfig> {
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports the default protocol versions")
        .with_no_client_auth()
        .with_single_cert(vec![certificate.into()], PrivatePkcs8KeyDer::from(key).into())
        .expect("a certificate and its key");
    Arc::new(config)
}

/// Skips the certificate chain and name checks but still verifies handshake signatures.
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use rustls::NamedGroup;
    use rustls::crypto::{CryptoProvider, aws_lc_rs};

    use super::{needs_podman, tls_config};

    #[test]
    fn missing_podman_fails_on_ci_unless_the_fixture_is_optional() {
        for (ci, optional, fails) in [
            (Some("true"), None, true),
            (Some("true"), Some("0"), true),
            (Some("true"), Some("1"), false),
            (Some(""), None, false),
            (None, None, false),
        ] {
            assert_eq!(
                needs_podman(ci.map(AsRef::as_ref), optional.map(AsRef::as_ref)),
                fails,
                "CI={ci:?} FIXTURE_OPTIONAL={optional:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_ui_check_takes_the_lock_the_tests_hold() {
        let ui_check = std::fs::read_to_string(super::scripts().join("../ui-check.sh")).unwrap();
        assert!(ui_check.contains(&format!("exec 9>{}\n", super::HOST_LOCK)));
    }

    #[test]
    fn scripts_resolve_to_the_checkout_of_the_working_directory_not_the_build_path() {
        let root = std::env::temp_dir().join(format!("fixture-scripts-{}", std::process::id()));
        let scripts = root.join("scripts/fixture");
        let package = root.join("crates/x");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(scripts.join("up.sh"), "").unwrap();
        let found = super::scripts_above(&package);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, scripts);
    }

    #[test]
    fn tls_config_ignores_the_process_default_provider() {
        let unusable = CryptoProvider {
            cipher_suites: Vec::new(),
            ..aws_lc_rs::default_provider()
        };
        unusable.install_default().expect("no provider installed yet");
        let config = tls_config();
        let provider = config.crypto_provider();
        assert!(!provider.cipher_suites.is_empty());
        let first = provider.kx_groups.first().map(|group| group.name());
        assert_eq!(first, Some(NamedGroup::X25519MLKEM768), "as the apps do");
    }
}
