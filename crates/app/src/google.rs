//! The photo and the name of a Google account, asked for with the permission its sign-in gives
//! (docs/DESIGN.md, "Photos"). It lives in the app, so neither the MCP server nor `merle serve` can ask
//! (ADR-0008).

use std::time::Duration;

use engine::Secret;
use ureq::Body;
use ureq::http::header::{AUTHORIZATION, LOCATION};
use ureq::http::{Response, Uri};

use crate::gravatar::agent;

/// The page where the user changes the photo: Google lets no app do it.
pub(crate) const PERSONAL_INFO: &str = "https://myaccount.google.com/personal-info";
const USERINFO: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
/// The only host, with those under it, that a picture is taken from.
const PICTURES: &str = "googleusercontent.com";
/// How the address of a picture ends when Google makes it 96 pixels wide, too few for a sharp avatar, and
/// how it ends for one of 256.
const SMALL: &str = "=s96-c";
const LARGE: &str = "=s256-c";
const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest answer read about an account, and the largest picture.
const MAX_ABOUT: u64 = 64 * 1024;
const MAX_PICTURE: u64 = 1024 * 1024;
const MAX_REDIRECTS: usize = 3;

/// Why Google gave nothing.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Missing {
    /// The account's sign-in doesn't give the permission, or no longer.
    Refused,
    /// Google couldn't be reached, took too long, or gave an answer that isn't taken.
    Unusable,
}

/// What Google says of an account.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Person {
    pub(crate) name: Option<String>,
    /// Where its picture is, as Google says it: [`Google::picture`] checks it.
    pub(crate) picture: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Google {
    agent: ureq::Agent,
    /// Where every request goes instead, for tests against a local server.
    via: Option<String>,
}

impl Default for Google {
    fn default() -> Self {
        Self::new(None, TIMEOUT)
    }
}

impl Google {
    fn new(via: Option<String>, timeout: Duration) -> Self {
        Self {
            agent: agent(via.is_none(), timeout),
            via,
        }
    }

    /// Sends every request to `base` instead, as `{base}/{host}/{path}`: for tests against a local
    /// HTTP server.
    #[cfg(test)]
    pub(crate) fn via(base: &str) -> Self {
        Self::new(Some(base.to_owned()), TIMEOUT)
    }

    /// Reaches nothing, for scratch profiles.
    pub(crate) fn offline() -> Self {
        Self::new(Some("http://127.0.0.1:0".to_owned()), TIMEOUT)
    }

    /// The account that `token` was given for. Blocking: call it off the UI thread.
    pub(crate) fn person(&self, token: &Secret) -> Result<Person, Missing> {
        let mut response = self.get(&Uri::from_static(USERINFO), Some(token))?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err(Missing::Refused),
            _ => return Err(Missing::Unusable),
        }
        let about = read(&mut response, MAX_ABOUT)?;
        let about: serde_json::Value = serde_json::from_slice(&about).map_err(|_| Missing::Unusable)?;
        let text = |name: &str| {
            let text = about.get(name)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        Ok(Person {
            name: text("name"),
            picture: text("picture"),
        })
    }

    /// The picture at `address`, encoded, from Google's own hosts only. Blocking: call it off the UI
    /// thread.
    pub(crate) fn picture(&self, address: &str) -> Result<Vec<u8>, Missing> {
        let mut address = match address.strip_suffix(SMALL) {
            Some(picture) => format!("{picture}{LARGE}"),
            None => address.to_owned(),
        };
        for _ in 0..=MAX_REDIRECTS {
            let uri: Uri = address.parse().map_err(|_| Missing::Unusable)?;
            if !serves_pictures(&uri) {
                return Err(Missing::Unusable);
            }
            let mut response = self.get(&uri, None)?;
            if response.status().as_u16() == 200 {
                return read(&mut response, MAX_PICTURE);
            }
            if !response.status().is_redirection() {
                return Err(Missing::Unusable);
            }
            let next = response.headers().get(LOCATION);
            let next = next.and_then(|next| next.to_str().ok());
            address = next.ok_or(Missing::Unusable)?.to_owned();
        }
        Err(Missing::Unusable)
    }

    fn get(&self, uri: &Uri, token: Option<&Secret>) -> Result<Response<Body>, Missing> {
        let url = match &self.via {
            Some(base) => {
                let path = uri.path_and_query().map_or("/", |path| path.as_str());
                format!("{base}/{}{path}", uri.host().unwrap_or_default())
            }
            None => uri.to_string(),
        };
        let mut request = self.agent.get(url);
        if let Some(token) = token {
            request = request.header(AUTHORIZATION, format!("Bearer {}", token.expose()));
        }
        request.call().map_err(|_| Missing::Unusable)
    }
}

fn read(response: &mut Response<Body>, limit: u64) -> Result<Vec<u8>, Missing> {
    let body = response.body_mut().with_config().limit(limit);
    body.read_to_vec().map_err(|_| Missing::Unusable)
}

fn serves_pictures(uri: &Uri) -> bool {
    let host = uri.host().unwrap_or_default().to_ascii_lowercase();
    let is_googles = host
        .strip_suffix(PICTURES)
        .is_some_and(|under| under.is_empty() || under.ends_with('.'));
    is_googles && uri.scheme_str() == Some("https") && uri.port().is_none()
}

/// Google on this machine, for tests: it trades tokens, answers for the paths [`Google::via`] asks, and
/// keeps what it was asked.
#[cfg(test)]
pub(crate) mod testing {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    use engine::oauth::Client;
    use engine::testing::TokenEndpoint;

    pub(crate) const ABOUT: &str = "/www.googleapis.com/oauth2/v2/userinfo";
    pub(crate) const PICTURE: &str = "/lh3.googleusercontent.com/a/ada=s256-c";
    /// The refresh token of a sign-in that gives the permission to ask for the photo, the one a browser
    /// sign-in gets, and that of an older sign-in, which doesn't.
    pub(crate) const PERMITTED: &str = "permitted-refresh";
    pub(crate) const MAIL_ONLY: &str = "mail-only-refresh";
    /// The access tokens for mail, which is the password a test's mail server takes, and for the profile.
    pub(crate) const MAIL_TOKEN: &str = "secret";
    pub(crate) const PROFILE_TOKEN: &str = "profile-access";

    /// The path asked for, and its `Authorization` header.
    pub(crate) type Asked = (String, Option<String>);

    pub(crate) struct Answer {
        path: &'static str,
        status: u16,
        location: &'static str,
        body: Vec<u8>,
    }

    impl Answer {
        pub(crate) fn ok(path: &'static str, body: impl Into<Vec<u8>>) -> Self {
            Self {
                path,
                status: 200,
                location: "",
                body: body.into(),
            }
        }

        pub(crate) fn redirect(path: &'static str, location: &'static str) -> Self {
            Self {
                status: 302,
                location,
                ..Self::ok(path, "")
            }
        }

        pub(crate) fn failure(path: &'static str, status: u16) -> Self {
            Self {
                status,
                ..Self::ok(path, "")
            }
        }

        /// What Google says of Ada, whose picture is at [`PICTURE`].
        pub(crate) fn ada() -> Self {
            Self::ok(
                ABOUT,
                r#"{"id":"1","name":" Ada Lovelace ","picture":"https://lh3.googleusercontent.com/a/ada=s96-c"}"#,
            )
        }

        /// The answer to the token request `form`.
        fn token(form: &str) -> Self {
            let field = |name| TokenEndpoint::field(form, name);
            let for_profile = field("scope").as_deref() == Some("profile");
            if for_profile && field("refresh_token").as_deref() != Some(PERMITTED) {
                return Self {
                    body: br#"{"error":"invalid_scope"}"#.to_vec(),
                    ..Self::failure("", 400)
                };
            }
            let access = if for_profile { PROFILE_TOKEN } else { MAIL_TOKEN };
            let refresh = field("code").map(|_| PERMITTED);
            Self::ok("", TokenEndpoint::tokens(access, refresh, 3600))
        }
    }

    pub(crate) struct Server {
        pub(crate) base: String,
        asked: Arc<Mutex<Vec<Asked>>>,
    }

    impl Server {
        pub(crate) fn start(answers: Vec<Answer>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let asked = Arc::default();
            let log = Arc::clone(&asked);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    serve(&stream.unwrap(), &answers, &log);
                }
            });
            Self { base, asked }
        }

        /// The OAuth client that trades its tokens here.
        pub(crate) fn client(&self) -> Client {
            Client {
                authorize_url: "https://login.invalid/authorize".into(),
                token_url: format!("{}/token", self.base),
                device_url: None,
                client_id: "test-client".into(),
                client_secret: None,
                scope: "mail".into(),
                profile_scope: Some("profile".into()),
                extra: Vec::new(),
                redirect_host: "127.0.0.1".into(),
            }
        }

        /// What it was asked for so far but tokens, in order.
        pub(crate) fn asked(&self) -> Vec<Asked> {
            self.asked.lock().unwrap().clone()
        }

        /// The paths of [`Server::asked`].
        pub(crate) fn paths(&self) -> Vec<String> {
            self.asked().into_iter().map(|(path, _)| path).collect()
        }
    }

    fn serve(mut stream: &TcpStream, answers: &[Answer], log: &Mutex<Vec<Asked>>) {
        let mut reader = BufReader::new(stream);
        let head: Vec<String> = reader
            .by_ref()
            .lines()
            .map_while(Result::ok)
            .take_while(|line| !line.is_empty())
            .collect();
        let header = |wanted: &str| {
            head.iter().find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                name.eq_ignore_ascii_case(wanted).then(|| value.to_owned())
            })
        };
        let path = head.first().and_then(|request| request.split(' ').nth(1));
        let path = path.unwrap_or_default().to_owned();
        let token;
        let missing = Answer::failure("", 404);
        let answer = if path == "/token" {
            let mut form = String::new();
            let length = header("content-length").map_or(0, |length| length.parse().unwrap());
            reader.take(length).read_to_string(&mut form).unwrap();
            token = Answer::token(&form);
            &token
        } else {
            let answer = answers.iter().find(|answer| answer.path == path);
            log.lock().unwrap().push((path, header("authorization")));
            answer.unwrap_or(&missing)
        };
        let head = format!(
            "HTTP/1.1 {} Google\r\nContent-Length: {}\r\nLocation: {}\r\nConnection: close\r\n\r\n",
            answer.status,
            answer.body.len(),
            answer.location
        );
        drop(stream.write_all(&[head.as_bytes(), &answer.body].concat()));
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::testing::{ABOUT, Answer, PICTURE, Server};
    use super::*;

    const ADAS: &str = "https://lh3.googleusercontent.com/a/ada=s96-c";

    #[test]
    fn the_token_goes_to_userinfo_and_never_to_the_pictures_host() {
        let server = Server::start(vec![Answer::ada(), Answer::ok(PICTURE, "picture")]);
        let google = Google::via(&server.base);
        let ada = google.person(&"token".into()).unwrap();
        assert_eq!(
            ada,
            Person {
                name: Some("Ada Lovelace".into()),
                picture: Some(ADAS.into()),
            }
        );
        assert_eq!(google.picture(ADAS), Ok(b"picture".to_vec()));
        assert_eq!(
            server.asked(),
            [
                (ABOUT.to_owned(), Some("Bearer token".to_owned())),
                (PICTURE.to_owned(), None),
            ]
        );
    }

    #[test]
    fn a_picture_comes_only_over_https_from_googleusercontent_redirects_included() {
        let near = "https://lh3.googleusercontent.com";
        let refused = [
            "http://lh3.googleusercontent.com/a",
            "https://example.org/a",
            "https://evilgoogleusercontent.com/a",
            "https://googleusercontent.com.example.org/a",
            "https://googleusercontent.com@example.org/a",
            "https://lh3.googleusercontent.com:8443/a",
            "file:///googleusercontent.com/a",
            "/a",
            "",
        ];
        for address in refused {
            let server = Server::start(vec![Answer::redirect(
                "/lh3.googleusercontent.com/there",
                address,
            )]);
            let google = Google::via(&server.base);
            assert_eq!(google.picture(address), Err(Missing::Unusable), "{address}");
            assert_eq!(server.paths(), [""; 0], "{address}");
            let redirected = google.picture(&format!("{near}/there"));
            assert_eq!(redirected, Err(Missing::Unusable), "{address}");
            assert_eq!(server.paths(), ["/lh3.googleusercontent.com/there"], "{address}");
        }
        let server = Server::start(vec![
            Answer::redirect(
                "/lh3.googleusercontent.com/there",
                "https://LH4.googleusercontent.com/here",
            ),
            Answer::ok("/LH4.googleusercontent.com/here", "picture"),
            Answer::redirect(
                "/lh3.googleusercontent.com/round",
                "https://lh3.googleusercontent.com/round",
            ),
        ]);
        let google = Google::via(&server.base);
        assert_eq!(google.picture(&format!("{near}/there")), Ok(b"picture".to_vec()));
        assert_eq!(google.picture(&format!("{near}/round")), Err(Missing::Unusable));
        assert_eq!(server.paths().len(), 2 + 1 + MAX_REDIRECTS);
    }

    #[test]
    fn answers_over_the_limits_are_refused() {
        let sized = |limit: u64, over: usize| vec![b' '; usize::try_from(limit).unwrap() + over];
        let pictures = [0, 1].map(|over| {
            let server = Server::start(vec![Answer::ok(PICTURE, sized(MAX_PICTURE, over))]);
            Google::via(&server.base).picture(ADAS).is_ok()
        });
        assert_eq!(pictures, [true, false]);
        let mut about = sized(MAX_ABOUT, 0);
        about[..2].copy_from_slice(b"{}");
        let abouts = [about.clone(), [about, vec![b' ']].concat()].map(|about| {
            let server = Server::start(vec![Answer::ok(ABOUT, about)]);
            Google::via(&server.base).person(&"token".into())
        });
        assert_eq!(abouts, [Ok(Person::default()), Err(Missing::Unusable)]);

        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", silent.local_addr().unwrap());
        let google = Google::new(Some(base), Duration::from_millis(50));
        assert_eq!(google.person(&"token".into()), Err(Missing::Unusable));
        assert_eq!(google.picture(ADAS), Err(Missing::Unusable));
    }

    #[test]
    fn a_missing_permission_is_told_from_an_answer_that_is_no_use() {
        let answers = [401, 403, 500, 302, 404].map(|status| {
            let server = Server::start(vec![Answer::failure(ABOUT, status)]);
            Google::via(&server.base).person(&"token".into()).unwrap_err()
        });
        use Missing::{Refused, Unusable};
        assert_eq!(answers, [Refused, Refused, Unusable, Unusable, Unusable]);
        let server = Server::start(vec![Answer::ok(ABOUT, "<html>")]);
        let google = Google::via(&server.base);
        assert_eq!(google.person(&"token".into()), Err(Unusable));
    }

    #[test]
    fn without_a_test_server_only_https_is_asked() {
        let google = Google::default();
        assert!(google.agent.config().https_only() && google.via.is_none());
    }
}
