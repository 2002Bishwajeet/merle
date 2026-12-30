//! The picture an address has on gravatar.com, asked for only when the user clicks, or lets Merle ask
//! about the people who write to them (docs/DESIGN.md, "Photos"). It lives in the app, so neither the MCP server nor `merle serve` can ask (ADR-0008).

use std::time::Duration;

use sha2::{Digest as _, Sha256};

const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest picture read.
const MAX_BYTES: u64 = 1024 * 1024;

/// Why there is no picture for an address.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Missing {
    /// The address has none.
    None,
    /// The site couldn't be reached, took too long or failed.
    Unreachable,
    /// The answer is over [`MAX_BYTES`], or no picture Merle can open.
    Unfit,
}

impl Missing {
    /// Why there is no picture for `address`, in words.
    pub(crate) fn reason(&self, address: &str) -> String {
        match self {
            Self::None => text!("gravatar.none", address = address),
            Self::Unreachable => text!("gravatar.unreachable"),
            Self::Unfit => text!("gravatar.unfit"),
        }
        .into()
    }
}

/// Asks gravatar.com over HTTPS, and no other host: it follows no redirects. It sends a code made
/// from the address and the app's name.
#[derive(Clone)]
pub(crate) struct Gravatar {
    agent: ureq::Agent,
    /// Where every request goes instead, for tests against a local server.
    via: Option<String>,
}

/// Makes requests that each end within `timeout`, over HTTPS only if `https_only`, follow no redirects and
/// say nothing of the user but the app's name.
pub(crate) fn agent(https_only: bool, timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .https_only(https_only)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("Merle")
        .build()
        .into()
}

impl Default for Gravatar {
    fn default() -> Self {
        Self::new(None, TIMEOUT)
    }
}

impl Gravatar {
    fn new(via: Option<String>, timeout: Duration) -> Self {
        Self {
            agent: agent(via.is_none(), timeout),
            via,
        }
    }

    /// Sends every request to `base` instead, as `{base}/gravatar.com/{path}`: for tests against a
    /// local HTTP server.
    #[cfg(test)]
    pub(crate) fn via(base: &str) -> Self {
        Self::new(Some(base.to_owned()), TIMEOUT)
    }

    /// Reaches nothing, for scratch profiles.
    pub(crate) fn offline() -> Self {
        Self::new(Some("http://127.0.0.1:0".to_owned()), TIMEOUT)
    }

    /// What gravatar.com has for `address`, an encoded picture `side` pixels a side if it keeps its
    /// word. Blocking: call it off the UI thread.
    pub(crate) fn picture(&self, address: &str, side: u32) -> Result<Vec<u8>, Missing> {
        let path = format!("gravatar.com/avatar/{}?s={side}&d=404", code(address));
        let url = match &self.via {
            Some(base) => format!("{base}/{path}"),
            None => format!("https://{path}"),
        };
        let mut response = self.agent.get(&url).call().map_err(|_| Missing::Unreachable)?;
        match response.status().as_u16() {
            200 => response
                .body_mut()
                .with_config()
                .limit(MAX_BYTES)
                .read_to_vec()
                .map_err(|error| match error {
                    ureq::Error::BodyExceedsLimit(_) => Missing::Unfit,
                    _ => Missing::Unreachable,
                }),
            404 => Err(Missing::None),
            _ => Err(Missing::Unreachable),
        }
    }
}

/// What gravatar.com knows `address` by: the SHA-256 of it trimmed and in lower case.
pub(crate) fn code(address: &str) -> String {
    format!("{:x}", Sha256::digest(address.trim().to_lowercase()))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;

    use fixture::HttpServer;

    use super::*;

    /// The example in Gravatar's documentation, <https://docs.gravatar.com/rest/hash/>.
    const EXAMPLE: &str = "84059b07d4be67b806386c0aad8070a23f18836bbaae342275dc0a83414c32ee";

    fn served(status: u16, body: Vec<u8>) -> (HttpServer, Result<Vec<u8>, Missing>) {
        let route = format!("/gravatar.com/avatar/{EXAMPLE}?s=256&d=404");
        let server = HttpServer::start(vec![(route, status, body)]);
        let answer = Gravatar::via(&server.base()).picture("MyEmailAddress@example.com ", 256);
        (server, answer)
    }

    #[test]
    fn the_code_is_gravatars_documented_one_with_spaces_and_capitals_too() {
        let written = [
            "myemailaddress@example.com",
            "MyEmailAddress@example.com ",
            " MYEMAILADDRESS@EXAMPLE.COM\n",
        ];
        assert_eq!(written.map(code), [EXAMPLE; 3]);
    }

    #[test]
    fn an_address_without_a_gravatar_is_told_from_a_site_out_of_reach() {
        let answers = [200, 404, 500, 503, 302].map(|status| {
            let (server, answer) = served(status, b"picture".to_vec());
            (answer, server.requested().len())
        });
        assert_eq!(
            answers,
            [
                (Ok(b"picture".to_vec()), 1),
                (Err(Missing::None), 1),
                (Err(Missing::Unreachable), 1),
                (Err(Missing::Unreachable), 1),
                (Err(Missing::Unreachable), 1),
            ]
        );
        assert_eq!(
            Gravatar::offline().picture("bea@example.org", 256),
            Err(Missing::Unreachable)
        );
    }

    #[test]
    fn a_site_that_never_answers_is_out_of_reach() {
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", silent.local_addr().unwrap());
        let gravatar = Gravatar::new(Some(base), Duration::from_millis(50));
        assert_eq!(
            gravatar.picture("bea@example.org", 256),
            Err(Missing::Unreachable)
        );
    }

    #[test]
    fn a_body_over_the_limit_is_refused() {
        let limit = usize::try_from(MAX_BYTES).unwrap();
        let [largest, larger] = [limit, limit + 1].map(|length| served(200, vec![0; length]).1);
        assert_eq!(
            (largest.map(|body| body.len()), larger),
            (Ok(limit), Err(Missing::Unfit))
        );
    }

    #[test]
    fn a_request_names_the_app_and_nothing_of_the_user() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let asking = std::thread::spawn(move || {
            let gravatar = Gravatar::via(&format!("http://{address}"));
            [(); 2].map(|()| gravatar.picture("myemailaddress@example.com", 128))
        });
        // The first answer leads elsewhere and sets a cookie, and the second request shows no trace of it.
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut sent: Vec<String> = BufReader::new(&stream)
                .lines()
                .map(|line| line.unwrap().to_lowercase())
                .take_while(|line| !line.is_empty())
                .collect();
            sent[1..].sort();
            stream
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nSet-Cookie: who=me; Path=/\r\n\
                      Content-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            assert_eq!(
                sent,
                [
                    format!("get /gravatar.com/avatar/{EXAMPLE}?s=128&d=404 http/1.1"),
                    "accept: */*".into(),
                    format!("host: {address}"),
                    "user-agent: merle".into(),
                ]
            );
        }
        assert_eq!(
            asking.join().unwrap(),
            [Err(Missing::Unreachable), Err(Missing::Unreachable)]
        );
    }

    #[test]
    fn without_a_test_server_only_https_is_asked() {
        let gravatar = Gravatar::default();
        assert!(gravatar.agent.config().https_only() && gravatar.via.is_none());
    }
}
