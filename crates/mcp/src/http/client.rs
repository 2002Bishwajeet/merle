//! What an OAuth client asks for, and the document it describes itself with (docs/SECURITY-SERVER.md, AUTH-3,
//! AUTH-5 and AUTH-6). Strangers write both.

use std::borrow::Cow;

use hyper::Uri;
use serde::Deserialize;

use crate::fence::one_line;
use crate::scope::{DEFAULT_SCOPE, offered};

/// The longest name of a client that is shown, and the longest label of a grant.
const NAME_MAX: usize = 64;
/// The SHA-256 of a verifier in base64url.
const CHALLENGE_LEN: usize = 43;

/// The fields of a form or a query, which borrow what isn't escaped in it.
pub(super) struct Form<'a>(Vec<(Cow<'a, str>, Cow<'a, str>)>);

impl<'a> Form<'a> {
    pub(super) fn read(text: &'a [u8]) -> Form<'a> {
        Form(form_urlencoded::parse(text).collect())
    }

    /// The only value of `name`. OAuth lets no field come twice, and an empty one counts as left out.
    pub(super) fn get(&self, name: &'static str) -> Result<&str, NotAsked> {
        self.find(name)?.ok_or(NotAsked::Missing(name))
    }

    pub(super) fn find(&self, name: &'static str) -> Result<Option<&str>, NotAsked> {
        let mut values = self.0.iter().filter(|(field, _)| field == name);
        let value = values.next().map(|(_, value)| &**value);
        if values.next().is_some() {
            return Err(NotAsked::Twice(name));
        }
        Ok(value.filter(|value| !value.is_empty()))
    }
}

/// Why a client's request goes no further, for whoever looks at the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum NotAsked {
    #[error("Its request has no {0}.")]
    Missing(&'static str),
    #[error("Its request has more than one {0}.")]
    Twice(&'static str),
    #[error("It has to ask for a code, with response_type=code.")]
    NoCode,
    #[error("It has to protect its code with PKCE, by the method S256.")]
    NoS256,
    #[error("Its request is for another server than this one.")]
    OtherResource,
    #[error("It asks for nothing an agent can be given here.")]
    NoScope,
    #[error("Its id is not an https address that has a path and no query.")]
    ClientId,
    #[error("It wants its code at an address that is neither https nor on this computer.")]
    RedirectUri,
}

/// What a client asks for in the authorization endpoint's query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Asked {
    pub client_id: String,
    pub redirect_uri: String,
    pub challenge: String,
    pub state: Option<String>,
    pub scopes: Vec<&'static str>,
}

impl Asked {
    /// Reads `query`, which has to be for `resource`.
    pub(super) fn read(query: &str, resource: &str) -> Result<Asked, NotAsked> {
        let form = Form::read(query.as_bytes());
        if form.get("response_type")? != "code" {
            return Err(NotAsked::NoCode);
        }
        let challenge = form.get("code_challenge")?;
        let is_base64url = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        if form.find("code_challenge_method")? != Some("S256")
            || challenge.len() != CHALLENGE_LEN
            || !challenge.bytes().all(is_base64url)
        {
            return Err(NotAsked::NoS256);
        }
        if form.get("resource")? != resource {
            return Err(NotAsked::OtherResource);
        }
        let client_id = form.get("client_id")?;
        if !is_client_id(client_id) {
            return Err(NotAsked::ClientId);
        }
        let redirect_uri = form.get("redirect_uri")?;
        if Address::read(redirect_uri).is_none() {
            return Err(NotAsked::RedirectUri);
        }
        let wanted = form.find("scope")?.unwrap_or(DEFAULT_SCOPE);
        let scopes: Vec<_> = offered()
            .into_iter()
            .filter(|scope| wanted.split(' ').any(|wanted| wanted == *scope))
            .collect();
        if scopes.is_empty() {
            return Err(NotAsked::NoScope);
        }
        Ok(Asked {
            client_id: client_id.to_owned(),
            redirect_uri: redirect_uri.to_owned(),
            challenge: challenge.to_owned(),
            state: form.find("state")?.map(str::to_owned),
            scopes,
        })
    }

    /// The address that hands the client `answer`, with the state it sent and who `issuer` is (RFC 9207).
    pub(super) fn redirect(&self, answer: (&str, &str), issuer: &str) -> String {
        let start = if self.redirect_uri.contains('?') { '&' } else { '?' };
        let mut query = form_urlencoded::Serializer::new(String::new());
        query.append_pair(answer.0, answer.1);
        if let Some(state) = &self.state {
            query.append_pair("state", state);
        }
        query.append_pair("iss", issuer);
        format!("{}{start}{}", self.redirect_uri, query.finish())
    }
}

/// An address a client may name: https, or http on the computer that opens it.
struct Address {
    uri: Uri,
    /// Any program there could be the one that answers.
    is_local: bool,
}

impl Address {
    fn read(address: &str) -> Option<Address> {
        // Browsers read a backslash as a slash, which would give the address another host.
        let plain = address
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'\\' && byte != b'#');
        let uri: Uri = address.parse().ok().filter(|_| plain)?;
        let authority = uri.authority()?;
        let (whole, host) = (authority.as_str(), authority.host());
        let is_local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
        let fits = match uri.scheme_str()? {
            "https" => true,
            "http" => is_local,
            _ => false,
        };
        let has_host = !host.is_empty() && !whole.contains('@');
        let has_port = whole == host || authority.port_u16().is_some();
        (fits && has_host && has_port).then_some(Address { uri, is_local })
    }

    fn host(&self) -> String {
        self.uri.host().unwrap_or_default().to_ascii_lowercase()
    }
}

/// Whether `id` is an address a client metadata document can be at.
fn is_client_id(id: &str) -> bool {
    Address::read(id).is_some_and(|address| {
        let path = address.uri.path();
        let climbs = |part: &str| {
            let part = part.to_ascii_lowercase().replace("%2e", ".");
            part == "." || part == ".."
        };
        address.uri.scheme_str() == Some("https")
            && path.len() > 1
            && address.uri.query().is_none()
            && !path.split('/').any(climbs)
    })
}

#[derive(Deserialize)]
struct Document {
    client_id: String,
    #[serde(default)]
    client_name: String,
    redirect_uris: Vec<String>,
}

/// A client whose document says that a request is its own.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Client {
    pub name: String,
    /// The host that speaks for the name.
    pub host: String,
    /// The host the code goes to.
    pub redirect_host: String,
    /// The code goes to the computer it is asked from, where any program could pose as the client.
    pub is_local: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum NotKnown {
    #[error("The document at the agent's address can't be read, so Merle can't tell who asks.")]
    Unread,
    #[error("The document at the agent's address is another one's, so Merle can't tell who asks.")]
    OtherId,
    #[error(
        "The agent wants its code at an address its own document doesn't list. Someone else may be asking."
    )]
    OtherRedirect,
}

impl Client {
    /// The client that `document` describes, if it is the one that `asked`.
    pub(super) fn read(document: &[u8], asked: &Asked) -> Result<Client, NotKnown> {
        let document: Document = serde_json::from_slice(document).map_err(|_| NotKnown::Unread)?;
        if document.client_id != asked.client_id {
            return Err(NotKnown::OtherId);
        }
        let listed = document
            .redirect_uris
            .iter()
            .any(|entry| is_same(entry, &asked.redirect_uri));
        let redirect = Address::read(&asked.redirect_uri).filter(|_| listed);
        let redirect = redirect.ok_or(NotKnown::OtherRedirect)?;
        let host = Address::read(&asked.client_id).map(|address| address.host());
        let host = host.ok_or(NotKnown::OtherId)?;
        let name = label(&document.client_name);
        Ok(Client {
            name: if name.is_empty() { host.clone() } else { name },
            host,
            redirect_host: redirect.host(),
            is_local: redirect.is_local,
        })
    }
}

/// Whether a code for `asked` may go there because the document lists `entry`. A program on the user's computer
/// gets a port only as it starts, so there the port may differ (OAuth 2.1, 8.4.2).
fn is_same(entry: &str, asked: &str) -> bool {
    if entry == asked {
        return true;
    }
    let (Some(entry), Some(asked)) = (Address::read(entry), Address::read(asked)) else {
        return false;
    };
    let same = |part: fn(&Uri) -> Option<&str>| part(&entry.uri) == part(&asked.uri);
    entry.is_local
        && same(Uri::scheme_str)
        && same(Uri::host)
        && entry.uri.path_and_query() == asked.uri.path_and_query()
}

/// `text` as the label of a grant: one line of what is seen of it.
pub(super) fn label(text: &str) -> String {
    one_line(text)
        .chars()
        .take(NAME_MAX)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOURCE: &str = "https://mail.example.com/mcp";
    const QUERY: &str = "response_type=code&client_id=https%3A%2F%2Fagent.example%2Fclient.json&\
        redirect_uri=https%3A%2F%2Fagent.example%2Fcallback&code_challenge_method=S256&\
        code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&scope=read+draft&state=a%26b&\
        resource=https%3A%2F%2Fmail.example.com%2Fmcp";

    fn asked(redirect_uri: &str) -> Asked {
        Asked {
            redirect_uri: redirect_uri.into(),
            ..Asked::read(QUERY, RESOURCE).unwrap()
        }
    }

    #[test]
    fn the_answer_goes_back_with_the_state_and_the_issuer() {
        let asked = asked("https://agent.example/callback?from=merle");
        assert_eq!(asked.state.as_deref(), Some("a&b"));
        assert_eq!(
            asked.redirect(("code", "c d"), "https://mail.example.com"),
            "https://agent.example/callback?from=merle&code=c+d&state=a%26b&iss=https%3A%2F%2Fmail.example.com"
        );
    }

    #[test]
    fn a_request_is_read_whole_or_not_at_all() {
        let changed = |from: &str, to: &str| {
            assert!(QUERY.contains(from), "{from}");
            Asked::read(&QUERY.replace(from, to), RESOURCE).unwrap_err()
        };
        assert_eq!(
            changed("response_type=code", "response_type=token"),
            NotAsked::NoCode
        );
        assert_eq!(
            changed("response_type=code&", ""),
            NotAsked::Missing("response_type")
        );
        assert_eq!(changed("=a%26b", "=1&state=2"), NotAsked::Twice("state"));
        assert_eq!(changed("=S256", "=plain"), NotAsked::NoS256);
        assert_eq!(changed("code_challenge_method=S256&", ""), NotAsked::NoS256);
        assert_eq!(changed("-cM", "-c"), NotAsked::NoS256);
        assert_eq!(changed("-cM", "-c%3D"), NotAsked::NoS256);
        assert_eq!(changed("%2Fmcp", "%2Fmcp%2F"), NotAsked::OtherResource);
        assert_eq!(
            changed("&scope=read+draft", "&scope=trash+move"),
            NotAsked::NoScope
        );
        for client_id in [
            "http%3A%2F%2Fagent.example%2Fc",
            "http%3A%2F%2Flocalhost%2Fc",
            "https%3A%2F%2Fagent.example",
            "https%3A%2F%2Fagent.example%2F",
            "https%3A%2F%2Fagent.example%2Fa%2F..%2Fc",
            "https%3A%2F%2Fagent.example%2F%252e%252E%2Fc",
            "https%3A%2F%2Fowner%40agent.example%2Fc",
            "https%3A%2F%2Fagent.example%2Fc%23top",
            "https%3A%2F%2Fagent.example%2Fc%3Fa%3Db",
            "https%3A%2F%2Fagent.example%2Fc%3F",
            "notes",
        ] {
            let refused = changed("https%3A%2F%2Fagent.example%2Fclient.json", client_id);
            assert_eq!(refused, NotAsked::ClientId, "{client_id}");
        }
    }

    #[test]
    fn a_scope_that_is_not_offered_is_left_out() {
        let scopes = |scope: &str| {
            let query = QUERY.replace("&scope=read+draft", scope);
            Asked::read(&query, RESOURCE).unwrap().scopes
        };
        assert_eq!(scopes("&scope=send+draft+read+trash"), ["read", "draft", "send"]);
        assert_eq!(scopes("&scope=draft"), ["draft"]);
        assert_eq!(scopes(""), ["read"]);
    }

    #[test]
    fn a_redirect_uri_is_https_or_on_the_same_computer() {
        for (uri, fits) in [
            ("https://agent.example/callback", true),
            ("https://agent.example:8443/callback?a=b", true),
            ("http://localhost:3118/callback", true),
            ("http://127.0.0.1/callback", true),
            ("http://[::1]:3118/callback", true),
            ("http://agent.example/callback", false),
            ("http://localhost.agent.example/callback", false),
            ("http://127.0.0.2/callback", false),
            ("https://owner@agent.example/callback", false),
            ("https://agent.example\\@other.example/callback", false),
            ("https://agent.example/callback#part", false),
            ("https://agent.example:/callback", false),
            ("https://agent.example:99999/callback", false),
            ("https:///callback", false),
            ("javascript:alert(1)", false),
            ("agent://callback", false),
            ("/callback", false),
            ("//agent.example/callback", false),
            ("https://agent.example/ callback", false),
            ("https://agént.example/callback", false),
        ] {
            assert_eq!(Address::read(uri).is_some(), fits, "{uri}");
        }
    }

    #[test]
    fn only_a_listed_redirect_uri_gets_the_code() {
        let document = |uris: &str| {
            format!(r#"{{"client_id": "https://agent.example/client.json", "redirect_uris": [{uris}]}}"#)
        };
        let listed = document(
            r#""https://agent.example/callback", "http://localhost/callback", "http://127.0.0.1:1/callback""#,
        );
        for (uri, known) in [
            ("https://agent.example/callback", true),
            ("https://agent.example/callback/", false),
            ("https://agent.example/callback?a=b", false),
            ("https://agent.example:8443/callback", false),
            ("https://AGENT.example/callback", false),
            ("https://other.example/callback", false),
            ("http://localhost:3118/callback", true),
            ("http://127.0.0.1:3118/callback", true),
            ("http://127.0.0.1/callback", true),
            ("http://[::1]:3118/callback", false),
            ("http://localhost:3118/other", false),
            ("http://localhost:3118/callback?a=b", false),
            ("https://localhost:3118/callback", false),
        ] {
            let read = Client::read(listed.as_bytes(), &asked(uri));
            assert_eq!(read.is_ok(), known, "{uri}: {read:?}");
        }
    }

    #[test]
    fn a_client_is_shown_as_its_document_says_and_without_hidden_characters() {
        let asked = asked("https://agent.example/callback");
        let read = |name: &str, uris: &str| {
            let id = "https://agent.example/client.json";
            let document = format!(r#"{{"client_id": "{id}", {name} "redirect_uris": [{uris}]}}"#);
            Client::read(document.as_bytes(), &asked)
        };
        let own = r#""https://agent.example/callback""#;
        let client = read("\"client_name\": \"No\\u202etes\\n\\u200b\",", own).unwrap();
        assert_eq!((&*client.name, &*client.host), ("Notes", "agent.example"));
        assert_eq!(
            (&*client.redirect_host, client.is_local),
            ("agent.example", false)
        );
        assert_eq!(read("", own).unwrap().name, "agent.example");
        let long = format!("\"client_name\": \"{}\",", "ä".repeat(99));
        assert_eq!(read(&long, own).unwrap().name.chars().count(), NAME_MAX);

        for unread in ["\"client_name\": 1,", "\"redirect_uris\": [],", "}"] {
            assert_eq!(read(unread, own), Err(NotKnown::Unread), "{unread}");
        }
        let other = br#"{"client_id": "https://other.example/c", "redirect_uris": []}"#;
        assert_eq!(Client::read(other, &asked), Err(NotKnown::OtherId));
    }

    #[test]
    fn a_client_that_takes_its_code_on_the_users_computer_is_told_apart() {
        let id = "https://agent.example/client.json";
        let uris = r#""http://localhost/callback", "https://agent.example/callback""#;
        let document = format!(r#"{{"client_id": "{id}", "redirect_uris": [{uris}]}}"#);
        let is_local = |redirect_uri: &str| {
            let client = Client::read(document.as_bytes(), &asked(redirect_uri));
            client.unwrap().is_local
        };
        assert!(is_local("http://localhost:3118/callback"));
        assert!(!is_local("https://agent.example/callback"));
    }
}
