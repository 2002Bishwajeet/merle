//! The network for `engine::autoconfig`: HTTP(S) with ureq, mail exchangers from the system's
//! DNS resolver.

use std::time::Duration;

use engine::autoconfig::{Net, Unanswered};
use ureq::config::ConfigBuilder;
use ureq::typestate::AgentScope;

const TIMEOUT: Duration = Duration::from_secs(8);
/// Autoconfig documents are a few KiB.
const MAX_DOCUMENT: u64 = 256 * 1024;

pub struct HttpNet {
    /// Refuses plain HTTP, redirects included, so an `https` answer can't come from the network.
    secure: ureq::Agent,
    /// Follows no redirects, so whoever answers in plain can't send the lookup elsewhere.
    plain: ureq::Agent,
}

impl HttpNet {
    /// For the desktop, whose user's own network may have the mail server.
    pub fn new() -> Self {
        Self::with(|config| config.build().new_agent())
    }

    /// For a server, which looks up at public addresses only (docs/SECURITY-SERVER.md, OUT-3).
    pub fn public_only() -> Self {
        Self::with(|config| engine::public::agent(config, false))
    }

    fn with(agent: impl Fn(ConfigBuilder<AgentScope>) -> ureq::Agent) -> Self {
        let config = || ureq::Agent::config_builder().timeout_global(Some(TIMEOUT));
        Self {
            secure: agent(config().https_only(true)),
            plain: agent(config().max_redirects(0)),
        }
    }
}

impl Default for HttpNet {
    fn default() -> Self {
        Self::new()
    }
}

/// A resolver with the system's settings as they are now: a laptop changes networks.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) fn system_resolver() -> Option<hickory_resolver::TokioResolver> {
    hickory_resolver::Resolver::builder_tokio().ok()?.build().ok()
}

impl Net for HttpNet {
    fn get(&self, url: &str) -> Result<Option<String>, Unanswered> {
        let agent = if url.starts_with("https://") {
            &self.secure
        } else {
            &self.plain
        };
        let mut response = match agent.get(url).call() {
            Ok(response) if response.status().is_success() => response,
            Err(ureq::Error::StatusCode(404 | 410)) => return Ok(None),
            _ => return Err(Unanswered),
        };
        let document = response
            .body_mut()
            .with_config()
            .limit(MAX_DOCUMENT)
            .read_to_string();
        document.map(Some).map_err(|_| Unanswered)
    }

    /// ponytail: no mail exchangers on phones, so a company's own domain hosted elsewhere is typed in by hand
    /// there. `NWPathMonitor` and `ConnectivityManager` can give the DNS servers when phones add accounts.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn mx(&self, _: &str) -> Option<String> {
        None
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn mx(&self, domain: &str) -> Option<String> {
        use hickory_resolver::proto::rr::{RData, RecordType};

        let exchanges = records(format!("{domain}."), RecordType::MX, |record| match record {
            RData::MX(mx) => Some((mx.preference, mx.exchange.to_utf8())),
            _ => None,
        });
        exchanges.into_iter().min().map(|(_, exchange)| exchange)
    }
}

/// The host and port that `domain` names for `service` over TLS (RFC 6764 §3), such as `caldav`.
///
/// ponytail: none on phones, as for [`HttpNet`]'s mail exchangers, so such a server is typed in by hand there.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn srv(_: &str, _: &str) -> Option<(String, u16)> {
    None
}

/// The host and port that `domain` names for `service` over TLS (RFC 6764 §3), such as `caldav`.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn srv(service: &str, domain: &str) -> Option<(String, u16)> {
    use std::cmp::Reverse;

    use hickory_resolver::proto::rr::{RData, RecordType};

    let name = format!("_{service}s._tcp.{domain}.");
    let servers = records(name, RecordType::SRV, |record| match record {
        RData::SRV(srv) => Some((srv.priority, Reverse(srv.weight), srv.target.to_utf8(), srv.port)),
        _ => None,
    });
    let (_, _, host, port) = servers.into_iter().min()?;
    let host = host.trim_end_matches('.');
    // The root as the target says there is no such service.
    (!host.is_empty()).then(|| (host.to_owned(), port))
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn records<T>(
    name: String,
    kind: hickory_resolver::proto::rr::RecordType,
    read: impl Fn(&hickory_resolver::proto::rr::RData) -> Option<T>,
) -> Vec<T> {
    let look_up = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        runtime.block_on(async {
            let resolver = system_resolver()?;
            let lookup = tokio::time::timeout(TIMEOUT, resolver.lookup(name, kind))
                .await
                .ok()?
                .ok()?;
            let records = lookup.answers().iter();
            Some(records.filter_map(|record| read(&record.data)).collect())
        })
    };
    look_up().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;

    use super::*;

    /// Answers one request on `listener` with `response`.
    fn answer_once(listener: TcpListener, response: String) {
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut request = BufReader::new(stream);
            let mut line = String::new();
            while request.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            request.get_mut().write_all(response.as_bytes()).unwrap();
        });
    }

    #[test]
    fn the_plain_http_agent_follows_no_redirects() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        let elsewhere_url = format!("http://{}/mail/config-v1.1.xml", elsewhere.local_addr().unwrap());
        let body = "<clientConfig/>";
        answer_once(
            elsewhere,
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        );
        let redirecting = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/mail/config-v1.1.xml",
            redirecting.local_addr().unwrap()
        );
        answer_once(
            redirecting,
            format!(
                "HTTP/1.1 302 Found\r\nLocation: {elsewhere_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(HttpNet::new().get(&url), Err(Unanswered));
    }

    #[test]
    fn a_document_that_is_not_there_is_told_apart_from_a_server_that_does_not_say() {
        let answered = |status: &str| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/v1.1/example.org", listener.local_addr().unwrap());
            answer_once(
                listener,
                format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nHi"),
            );
            HttpNet::new().get(&url)
        };
        assert_eq!(
            [
                "200 OK",
                "404 Not Found",
                "410 Gone",
                "403 Forbidden",
                "500 Error"
            ]
            .map(answered),
            [
                Ok(Some("Hi".into())),
                Ok(None),
                Ok(None),
                Err(Unanswered),
                Err(Unanswered)
            ]
        );
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(HttpNet::new().get(&format!("http://{closed}/")), Err(Unanswered));
    }

    #[test]
    fn a_server_looks_servers_up_at_public_addresses_only() {
        let private = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mail/config-v1.1.xml", private.local_addr().unwrap());
        private.set_nonblocking(true).unwrap();
        let found = HttpNet::public_only().get(&url);
        assert_eq!((found, private.accept().is_err()), (Err(Unanswered), true));
    }
}
