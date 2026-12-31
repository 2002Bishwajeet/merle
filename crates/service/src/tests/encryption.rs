//! What mail and web connections agree on their keys with (#993).

use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use engine::{Account, Credential, Error, TlsMode};
use mail_smtp::{Smtp, SmtpServer};
use rustls::crypto::aws_lc_rs::kx_group::{X25519, X25519MLKEM768};
use rustls::crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{NamedGroup, ServerConfig, ServerConnection};

use super::handed_over;

/// A server on this machine that can only agree on keys with `offered`. Returns its port, and what its first
/// client agreed on once that client is gone.
fn server(offered: Vec<&'static dyn SupportedKxGroup>) -> (u16, thread::JoinHandle<NamedGroup>) {
    let identity = mail_smime::testing::self_signed("server@rust-mail.test");
    let certificate = identity.certificate().to_der().unwrap().into();
    let provider = CryptoProvider {
        kx_groups: offered,
        ..aws_lc_rs::default_provider()
    };
    let tls = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate],
            PrivatePkcs8KeyDer::from(identity.key_der().to_vec()).into(),
        )
        .unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let serving = thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut connection = ServerConnection::new(Arc::new(tls)).unwrap();
        // Ends when the client refuses the certificate, which nobody vouches for.
        while connection
            .complete_io(&mut client)
            .is_ok_and(|(read, _)| read > 0)
        {}
        connection.negotiated_key_exchange_group().unwrap().name()
    });
    (port, serving)
}

/// Reads mail, sends it and asks for a web page, each from a server that has only `offered`, and checks that all
/// three agree on `expected`. Each goes on to read the server's certificate, so the keys work, and refuses it.
async fn all_agree_on(offered: &'static dyn SupportedKxGroup, expected: NamedGroup) {
    let secret = Credential::Password("secret".into());

    let (port, serving) = server(vec![offered]);
    let account = Account {
        host: "127.0.0.1".into(),
        port,
        ..handed_over().3.account
    };
    let reading = imap::sign_in(&account, &secret, imap::web_tls(), Duration::from_secs(10)).await;
    assert!(
        matches!(reading, Err(Error::Certificate(_))),
        "{:?}",
        reading.err()
    );
    assert_eq!(serving.join().unwrap(), expected, "reading mail");

    let (port, serving) = server(vec![offered]);
    let submission = SmtpServer {
        host: "127.0.0.1".into(),
        port,
        tls: TlsMode::Implicit,
        username: "demo1".into(),
    };
    let sending = Smtp::new(&submission, &secret).unwrap().sign_in().await;
    assert!(
        matches!(sending, Err(Error::Certificate(_))),
        "{:?}",
        sending.err()
    );
    assert_eq!(serving.join().unwrap(), expected, "sending mail");

    let (port, serving) = server(vec![offered]);
    let page = ureq::get(format!("https://127.0.0.1:{port}/")).call();
    assert!(
        matches!(page, Err(ureq::Error::Rustls(_) | ureq::Error::Io(_))),
        "{page:?}"
    );
    assert_eq!(serving.join().unwrap(), expected, "a web page");
}

#[tokio::test]
async fn connections_use_a_quantum_safe_key_exchange_with_a_server_that_has_one() {
    all_agree_on(X25519MLKEM768, NamedGroup::X25519MLKEM768).await;
}

#[tokio::test]
async fn connections_still_work_with_a_server_that_has_no_quantum_safe_key_exchange() {
    all_agree_on(X25519, NamedGroup::X25519).await;
}
