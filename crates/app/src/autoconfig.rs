//! The network for `engine::autoconfig`: HTTP(S) with ureq, mail exchangers from the system's
//! DNS resolver.

use std::time::Duration;

use engine::autoconfig::Net;
use hickory_resolver::Resolver;
use hickory_resolver::proto::rr::RData;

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
    pub fn new() -> Self {
        let config = || ureq::Agent::config_builder().timeout_global(Some(TIMEOUT));
        Self {
            secure: config().https_only(true).build().new_agent(),
            plain: config().max_redirects(0).build().new_agent(),
        }
    }
}

impl Net for HttpNet {
    fn get(&self, url: &str) -> Option<String> {
        let agent = if url.starts_with("https://") {
            &self.secure
        } else {
            &self.plain
        };
        let mut response = agent.get(url).call().ok()?;
        if !response.status().is_success() {
            return None;
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_DOCUMENT)
            .read_to_string()
            .ok()
    }

    fn mx(&self, domain: &str) -> Option<String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        runtime.block_on(async {
            let resolver = Resolver::builder_tokio().ok()?.build().ok()?;
            let lookup = tokio::time::timeout(TIMEOUT, resolver.mx_lookup(format!("{domain}.")))
                .await
                .ok()?
                .ok()?;
            lookup
                .answers()
                .iter()
                .filter_map(|record| match &record.data {
                    RData::MX(mx) => Some((mx.preference, mx.exchange.to_utf8())),
                    _ => None,
                })
                .min()
                .map(|(_, exchange)| exchange)
        })
    }
}

/// Answers nothing, to autoconfig and key lookups: for tests and scratch profiles, which must not
/// reach the network.
pub struct Offline;

impl Net for Offline {
    fn get(&self, _: &str) -> Option<String> {
        None
    }

    fn mx(&self, _: &str) -> Option<String> {
        None
    }
}

impl mail_pgp::KeyClient for Offline {
    fn get(&self, _: &str) -> mail_pgp::Result<Option<Vec<u8>>> {
        Ok(None)
    }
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
        assert_eq!(HttpNet::new().get(&url), None);
    }
}
