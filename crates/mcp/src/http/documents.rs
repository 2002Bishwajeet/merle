//! Where the documents come from that OAuth clients describe themselves with (docs/SECURITY-SERVER.md, AUTH-6 and
//! OUT-3).

use std::sync::Arc;
use std::time::Duration;

use hyper::StatusCode;
use ureq::config::ConfigBuilder;
use ureq::typestate::AgentScope;

const TIME: Duration = Duration::from_secs(5);
const LONGEST: u64 = 64 << 10;

type Read = dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync;

/// Reads the document at an address that a stranger chose, from public addresses only.
#[derive(Clone)]
pub struct Documents(Arc<Read>);

impl Default for Documents {
    fn default() -> Documents {
        Documents::with(engine::public::agent(config(TIME), false))
    }
}

fn config(time: Duration) -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(time))
}

/// Whether `kind` is `application/json`, or a type of its own that is JSON too, such as `application/client+json`.
fn is_json(kind: &str) -> bool {
    let kind = kind.trim().to_ascii_lowercase();
    kind.strip_prefix("application/")
        .is_some_and(|kind| kind == "json" || kind.ends_with("+json"))
}

impl Documents {
    fn with(agent: ureq::Agent) -> Documents {
        Documents(Arc::new(move |address| {
            let answer = agent.get(address).header("accept", "application/json").call();
            let mut answer = answer.ok().filter(|answer| answer.status() == StatusCode::OK)?;
            answer.body().mime_type().filter(|kind| is_json(kind))?;
            answer.body_mut().with_config().limit(LONGEST).read_to_vec().ok()
        }))
    }

    /// Reads from this machine too, whatever its certificate.
    #[cfg(feature = "testing")]
    pub fn from_this_machine_too() -> Documents {
        Documents::from_this_machine_within(TIME)
    }

    #[cfg(feature = "testing")]
    fn from_this_machine_within(time: Duration) -> Documents {
        let any = ureq::tls::TlsConfig::builder().disable_verification(true).build();
        Documents::with(engine::public::agent(config(time).tls_config(any), true))
    }

    /// Those that `read` gives for an address.
    #[cfg(feature = "testing")]
    pub fn given_by(read: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static) -> Documents {
        Documents(Arc::new(read))
    }

    pub(super) async fn read(&self, address: &str) -> Option<Vec<u8>> {
        let (read, address) = (self.clone(), address.to_owned());
        let read = tokio::task::spawn_blocking(move || (read.0)(&address));
        read.await.ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::thread;

    use rustls::{ServerConnection, StreamOwned};

    use super::*;

    type Client = StreamOwned<ServerConnection, TcpStream>;

    /// The address of a server on this machine that has `answer` reply to each request for a path.
    fn serve(answer: impl Fn(&str, &mut Client) -> std::io::Result<()> + Send + 'static) -> String {
        let identity = mail_smime::testing::self_signed("client@rust-mail.test");
        let certificate = identity.certificate().to_der().unwrap();
        let tls = fixture::server_tls_config(certificate, identity.key_der().to_vec());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = format!("https://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let connection = ServerConnection::new(Arc::clone(&tls)).unwrap();
                let mut client = BufReader::new(StreamOwned::new(connection, stream.unwrap()));
                let mut head = String::new();
                while client.read_line(&mut head).is_ok_and(|read| read > 2) {}
                let path = head.split(' ').nth(1).unwrap_or_default();
                // The client hangs up early when it refuses the answer.
                answer(path, client.get_mut()).ok();
            }
        });
        address
    }

    #[tokio::test]
    async fn a_document_is_not_asked_of_this_machine() {
        let private = TcpListener::bind("127.0.0.1:0").unwrap();
        private.set_nonblocking(true).unwrap();
        let port = private.local_addr().unwrap().port();
        for scheme in ["http", "https"] {
            let address = format!("{scheme}://127.0.0.1:{port}/client.json");
            assert_eq!(Documents::default().read(&address).await, None);
        }
        assert!(private.accept().is_err(), "nothing connected");
    }

    #[tokio::test]
    async fn a_document_has_at_most_64_kib_and_is_where_its_address_says() {
        let site = serve(|path, client| match path {
            "/moved" => client.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: /65536\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ),
            length => {
                let length: usize = length[1..].parse().unwrap();
                write!(
                    client,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\
                     Connection: close\r\n\r\n"
                )?;
                client.write_all(&vec![b' '; length])
            }
        });
        let documents = Documents::from_this_machine_too();
        let length = async |path: &str| {
            let document = documents.read(&format!("{site}/{path}")).await;
            document.map(|document| document.len())
        };
        assert_eq!(length("65536").await, Some(65_536));
        assert_eq!(length("65537").await, None);
        assert_eq!(length("moved").await, None);
    }

    #[tokio::test]
    async fn a_document_is_served_as_json() {
        let types = [
            ("Content-Type: application/json\r\n", true),
            ("Content-Type: Application/JSON ; charset=utf-8\r\n", true),
            ("Content-Type: application/client+json\r\n", true),
            ("Content-Type: text/html\r\n", false),
            ("Content-Type: text/plain; a=application/json\r\n", false),
            ("Content-Type: application/jsonp\r\n", false),
            ("Content-Type: image/x+json\r\n", false),
            ("", false),
        ];
        let site = serve(move |path, client| {
            let (kind, _) = types[path[1..].parse::<usize>().unwrap()];
            write!(
                client,
                "HTTP/1.1 200 OK\r\n{kind}Content-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            )
        });
        let documents = Documents::from_this_machine_too();
        for (n, (kind, is_read)) in types.iter().enumerate() {
            let document = documents.read(&format!("{site}/{n}")).await;
            assert_eq!(document.is_some(), *is_read, "{kind}");
        }
    }

    #[tokio::test]
    async fn a_document_that_comes_too_slowly_is_given_up() {
        let site = serve(|_, client| {
            client.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 40\r\n\r\n",
            )?;
            for _ in 0..40 {
                client.write_all(b" ")?;
                thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        });
        let documents = Documents::from_this_machine_within(Duration::from_millis(500));
        assert_eq!(documents.read(&site).await, None);
    }
}
