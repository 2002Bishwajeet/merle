//! The requests to a WebDAV server that keeps contacts (CardDAV, RFC 6352) or calendars (CalDAV, RFC 4791), all to
//! the server the user named.
//!
//! Adapted from Overlook's `crates/overlook-provider/src/caldav/` (MIT), see THIRD_PARTY_NOTICES.md.

mod xml;

use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use engine::Credential;
use engine::oauth::Grant;
use ureq::http::{HeaderValue, Request, Response, StatusCode, header, request};
use url::Url;
use zeroize::Zeroizing;

use xml::{Multistatus, Resource};

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ANSWER: u64 = 32 << 20;
/// Twice the longest card there can be in the store, and what a slow connection still gets within [`TIMEOUT`].
const MAX_ITEMS: u64 = 8 << 20;
const MAX_REDIRECTS: usize = 5;

const VERSIONS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:getetag/><d:resourcetype/></d:prop></d:propfind>"#;
const TOKEN: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:sync-token/></d:prop></d:propfind>"#;

/// What a server is asked for.
#[derive(Debug)]
pub struct Kind {
    /// Its name in the well-known path (RFC 6764 §5), and in the SRV record with an `s` for TLS.
    service: &'static str,
    namespace: &'static str,
    home: &'static str,
    collection: &'static str,
    multiget: &'static str,
    data: &'static str,
    extension: &'static str,
    content_type: &'static str,
    /// Whether a collection that can't be changed is of use.
    read_only: bool,
    /// Whether iCloud's hosts for it count as one server.
    icloud: bool,
}

pub const CONTACTS: Kind = Kind {
    service: "carddav",
    namespace: "urn:ietf:params:xml:ns:carddav",
    home: "addressbook-home-set",
    collection: "addressbook",
    multiget: "addressbook-multiget",
    data: "address-data",
    extension: "vcf",
    content_type: "text/vcard; charset=utf-8",
    read_only: false,
    icloud: false,
};

pub const CALENDARS: Kind = Kind {
    service: "caldav",
    namespace: "urn:ietf:params:xml:ns:caldav",
    home: "calendar-home-set",
    collection: "calendar",
    multiget: "calendar-multiget",
    data: "calendar-data",
    extension: "ics",
    content_type: "text/calendar; charset=utf-8",
    read_only: true,
    icloud: true,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("not the address of a server: it must use https")]
    Address,
    #[error("the server doesn't take the sign-in")]
    SignIn,
    #[error("the server doesn't allow it")]
    Refused,
    #[error("couldn't reach the server")]
    Unreachable,
    /// The sign-in isn't sent to this URL unless the user names it as the server. It can hold their address, and
    /// errors are logged, so the message leaves it out.
    #[error("it is on another server")]
    Elsewhere(String),
    #[error("the server answered with HTTP status {0}")]
    Status(u16),
    #[error("the server's answer isn't complete")]
    Incomplete,
}

/// An address book or a calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub url: String,
    pub writable: bool,
}

/// What is in a collection now, or what is new there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub found: Found,
    /// What to ask with next time, if the server keeps track of changes.
    pub token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The href and version of everything there. What isn't in it is gone.
    All(Vec<(String, String)>),
    /// Only what changed: the href and version of what was added or changed, and the href of what was deleted.
    Since {
        changed: Vec<(String, String)>,
        deleted: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Done,
    /// What is on the server isn't the version the request was for.
    Changed,
    Missing,
    Refused,
}

/// A card or an event as the server has it.
#[derive(Debug)]
pub struct Item {
    pub href: String,
    pub etag: String,
    pub data: String,
}

/// What the server says of the items it was asked for. It may leave out some, or fail on them.
#[derive(Debug, Default)]
pub struct Items {
    pub served: Vec<Item>,
    /// It says that it doesn't have one of them.
    pub missing: bool,
}

#[derive(Debug)]
pub enum Answer {
    Items(Items),
    TooLong,
    /// Something in one of the items isn't XML, so none of them can be read.
    Unreadable,
}

enum Login {
    /// The whole header, for a password.
    Basic(Zeroizing<String>),
    Bearer(Grant),
}

pub struct Dav {
    agent: ureq::Agent,
    kind: &'static Kind,
    server: Url,
    login: Login,
}

impl Dav {
    /// For `server`: a host name, or the `https` URL of a server or of a collection on it.
    pub fn new(
        kind: &'static Kind,
        server: &str,
        username: &str,
        credential: &Credential,
    ) -> Result<Self, Error> {
        let login = match credential {
            Credential::Password(password) => {
                let login = Zeroizing::new(format!("{username}:{}", password.expose()));
                Login::Basic(Zeroizing::new(format!(
                    "Basic {}",
                    BASE64_STANDARD.encode(&*login)
                )))
            }
            Credential::OAuth(grant) => Login::Bearer(grant.clone()),
        };
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(TIMEOUT))
                .max_redirects(0)
                .http_status_as_error(false)
                .allow_non_standard_methods(true)
                .build()
                .new_agent(),
            kind,
            server: typed(server)?,
            login,
        })
    }

    /// Finds the user's collections as RFC 6764 has it: the well-known path leads to the user's own page, and that
    /// to where their collections are. A server's name that leads nowhere, or to another host as a website's does,
    /// is looked up with `srv`, which gives the host and port of a service at a domain. DNS can be forged, so the
    /// password only goes there once the user names it: [`Error::Elsewhere`].
    pub fn find(
        &self,
        srv: impl FnOnce(&str, &str) -> Option<(String, u16)>,
    ) -> Result<Vec<Collection>, Error> {
        let Kind {
            service,
            namespace,
            home,
            ..
        } = self.kind;
        let find = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="{namespace}"><d:prop><d:current-user-principal/>
<c:{home}/><d:resourcetype/><d:current-user-privilege-set/></d:prop></d:propfind>"#
        );
        let bare = self.server.path() == "/";
        let mut found = Err(Error::Incomplete);
        if bare {
            let known = self.resolve(&self.server, &format!("/.well-known/{service}"))?;
            found = self.propfind(&known, "0", &find);
        }
        if matches!(found, Err(Error::Status(_) | Error::Incomplete)) {
            found = self.propfind(&self.server, "0", &find);
        }
        if bare
            && let Err(
                Error::Status(_)
                | Error::Incomplete
                | Error::Refused
                | Error::Unreachable
                | Error::Elsewhere(_),
            ) = found
            && let Some(domain) = self.server.domain()
            && let Some((host, port)) = srv(service, domain)
        {
            let named = self.resolve(&self.server, &format!("https://{host}:{port}/"))?;
            if !matches!(found, Err(Error::Elsewhere(_))) {
                found = self.propfind(&named, "0", &find);
            }
        }
        let (at, resources) = found?;
        if let Some(wanted) = resources.iter().find(|resource| resource.is_wanted) {
            return Ok(vec![self.collection(&at, wanted)?]);
        }
        let homes = |at: &Url, resources: &[Resource]| {
            let homes = resources.iter().flat_map(|resource| &resource.homes);
            homes
                .map(|home| self.resolve(at, home))
                .collect::<Result<Vec<_>, _>>()
        };
        let mut found = homes(&at, &resources)?;
        if found.is_empty()
            && let Some(principal) = resources
                .iter()
                .find_map(|resource| resource.principal.as_deref())
        {
            let (at, principal) = self.propfind(&self.resolve(&at, principal)?, "0", &find)?;
            found = homes(&at, &principal)?;
        }
        if found.is_empty() {
            found.push(at);
        }
        let mut collections = Vec::new();
        for home in found {
            let (at, resources) = self.propfind(&home, "1", &find)?;
            for resource in resources
                .iter()
                .filter(|resource| resource.is_wanted && (self.kind.read_only || resource.writable()))
            {
                collections.push(self.collection(&at, resource)?);
            }
        }
        Ok(collections)
    }

    fn collection(&self, at: &Url, resource: &Resource) -> Result<Collection, Error> {
        Ok(Collection {
            url: self.normal(at, &resource.href)?.into(),
            writable: resource.writable(),
        })
    }

    /// What the server says it can do, such as `calendar-auto-schedule` (RFC 4918 §10.1).
    pub fn features(&self) -> Result<Vec<String>, Error> {
        let (_, answer) = self.ask("OPTIONS", &self.server, "0", "")?;
        if !answer.status().is_success() {
            return Err(refusal(answer.status().as_u16()));
        }
        let lines = answer.headers().get_all("DAV").iter();
        let features = lines
            .filter_map(|line| line.to_str().ok())
            .flat_map(|line| line.split(','));
        Ok(features.map(|feature| feature.trim().to_owned()).collect())
    }

    /// What changed in the collection since the server gave `token` (RFC 6578). Without one, or when the server
    /// doesn't take it or doesn't tell everything, it is all there is.
    pub fn changes(&self, token: Option<&str>) -> Result<Changes, Error> {
        if let Some(token) = token {
            match self.since(token) {
                Err(
                    Error::Refused
                    | Error::Incomplete
                    | Error::Status(400 | 405 | 409 | 410 | 415 | 501 | 507),
                ) => {}
                changes => return changes,
            }
        }
        // Asked for first, so what changes while the list is made is told again next time and not missed.
        let (_, resources) = self.propfind(&self.server, "0", TOKEN)?;
        let token = resources.into_iter().find_map(|resource| resource.token);
        Ok(Changes {
            found: Found::All(self.versions()?),
            token,
        })
    }

    fn since(&self, token: &str) -> Result<Changes, Error> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<d:sync-collection xmlns:d="DAV:"><d:sync-token>{}</d:sync-token><d:sync-level>1</d:sync-level>
<d:prop><d:getetag/><d:resourcetype/></d:prop></d:sync-collection>"#,
            quick_xml::escape::escape(token)
        );
        let (at, Multistatus { resources, token }) = self.whole("REPORT", &self.server, "0", &body)?;
        let token = Some(token.ok_or(Error::Incomplete)?);
        let (mut changed, mut deleted) = (Vec::new(), Vec::new());
        for resource in resources {
            let href = self.normal(&at, &resource.href)?.into();
            if resource.missing() {
                deleted.push(href);
            } else if !resource.is_collection {
                changed.push((href, resource.etag.ok_or(Error::Incomplete)?));
            }
        }
        Ok(Changes {
            found: Found::Since { changed, deleted },
            token,
        })
    }

    /// The href and version of everything in the collection, or an error if the list may not be whole.
    pub fn versions(&self) -> Result<Vec<(String, String)>, Error> {
        let (at, resources) = self.propfind(&self.server, "1", VERSIONS)?;
        let collection = self.normal(&at, at.as_str())?;
        let path = |url: &Url| url.path().trim_end_matches('/').to_owned();
        let mut whole = false;
        let mut versions = Vec::new();
        for Resource {
            href,
            etag,
            is_collection,
            ..
        } in resources
        {
            let href = self.normal(&at, &href)?;
            whole |= path(&href) == path(&collection);
            if !is_collection && path(&href) != path(&collection) {
                versions.push((href.into(), etag.ok_or(Error::Incomplete)?));
            }
        }
        if whole {
            Ok(versions)
        } else {
            Err(Error::Incomplete)
        }
    }

    /// The items at `hrefs`.
    pub fn multiget<'a>(&self, hrefs: impl IntoIterator<Item = &'a String>) -> Result<Answer, Error> {
        let Kind {
            namespace,
            multiget,
            data,
            ..
        } = self.kind;
        let mut body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<c:{multiget} xmlns:d="DAV:" xmlns:c="{namespace}">
<d:prop><d:getetag/><c:{data}/></d:prop>"#
        );
        for href in hrefs {
            let path = &self.resolve(&self.server, href)?[url::Position::BeforePath..];
            body.push_str(&format!("<d:href>{}</d:href>", quick_xml::escape::escape(path)));
        }
        body.push_str(&format!("</c:{multiget}>"));
        let answer = self.multistatus("REPORT", &self.server, "0", &body, MAX_ITEMS)?;
        let Some((at, text)) = answer else {
            return Ok(Answer::TooLong);
        };
        let Ok(Multistatus { resources, .. }) = xml::read(&text, self.kind) else {
            return Ok(Answer::Unreadable);
        };
        let mut items = Items::default();
        for resource in resources {
            items.missing |= resource.missing();
            let (Some(etag), Some(data)) = (resource.etag, resource.data) else {
                continue;
            };
            items.served.push(Item {
                href: self.normal(&at, &resource.href)?.into(),
                etag,
                data,
            });
        }
        Ok(Answer::Items(items))
    }

    /// Where a new item called `name` goes.
    pub fn new_href(&self, name: &str) -> Result<String, Error> {
        let mut href = self.server.clone();
        let mut path = href.path_segments_mut().map_err(|()| Error::Address)?;
        path.pop_if_empty()
            .push(&format!("{name}.{}", self.kind.extension));
        drop(path);
        Ok(self.normal(&self.server, href.as_str())?.into())
    }

    /// Writes `item` over the version `etag`, or without one only where there is none yet.
    pub fn put(&self, href: &str, etag: Option<&str>, item: &str) -> Result<Written, Error> {
        let condition = etag.map_or((header::IF_NONE_MATCH, "*"), |etag| {
            (header::IF_MATCH, strong(etag))
        });
        let item = item.replace("\r\n", "\n").replace('\n', "\r\n");
        self.write("PUT", href, Some(condition), &item)
    }

    pub fn delete(&self, href: &str, etag: Option<&str>) -> Result<Written, Error> {
        let condition = etag.map(|etag| (header::IF_MATCH, strong(etag)));
        self.write("DELETE", href, condition, "")
    }

    fn write(
        &self,
        method: &str,
        href: &str,
        condition: Option<(header::HeaderName, &str)>,
        body: &str,
    ) -> Result<Written, Error> {
        let url = self.resolve(&self.server, href)?;
        let mut request = Request::builder()
            .method(method)
            .uri(url.as_str())
            .header(header::CONTENT_TYPE, self.kind.content_type);
        if let Some((name, value)) = condition {
            request = request.header(name, value);
        }
        let answer = self.run(request, body)?;
        match answer.status().as_u16() {
            200..=299 => Ok(Written::Done),
            404 | 410 => Ok(Written::Missing),
            409 | 412 => Ok(Written::Changed),
            status @ (401 | 408 | 423 | 425 | 429 | 500..) => Err(refusal(status)),
            _ => Ok(Written::Refused),
        }
    }

    fn propfind(&self, url: &Url, depth: &str, body: &str) -> Result<(Url, Vec<Resource>), Error> {
        let (at, answer) = self.whole("PROPFIND", url, depth, body)?;
        Ok((at, answer.resources))
    }

    /// Fails if the server says that part of the answer is missing.
    fn whole(&self, method: &str, url: &Url, depth: &str, body: &str) -> Result<(Url, Multistatus), Error> {
        let answer = self.multistatus(method, url, depth, body, MAX_ANSWER)?;
        let (at, text) = answer.ok_or(Error::Incomplete)?;
        let answer = xml::read(&text, self.kind)?;
        if answer.resources.iter().any(Resource::failed) {
            return Err(Error::Incomplete);
        }
        Ok((at, answer))
    }

    /// The answer, and the URL it came from after redirects, or `None` if it is over `limit` bytes. What isn't
    /// UTF-8 in it is replaced, as one item in another encoding would otherwise lose the rest.
    fn multistatus(
        &self,
        method: &str,
        url: &Url,
        depth: &str,
        body: &str,
        limit: u64,
    ) -> Result<Option<(Url, String)>, Error> {
        let (at, mut answer) = self.ask(method, url, depth, body)?;
        if answer.status() != StatusCode::MULTI_STATUS {
            return Err(refusal(answer.status().as_u16()));
        }
        match answer.body_mut().with_config().limit(limit).read_to_vec() {
            Ok(bytes) => Ok(Some((at, lossy(bytes)))),
            Err(ureq::Error::BodyExceedsLimit(_)) => Ok(None),
            Err(_) => Err(Error::Incomplete),
        }
    }

    /// The answer after redirects, and the URL it came from.
    fn ask(
        &self,
        method: &str,
        url: &Url,
        depth: &str,
        body: &str,
    ) -> Result<(Url, Response<ureq::Body>), Error> {
        let mut url = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let request = Request::builder()
                .method(method)
                .uri(url.as_str())
                .header("Depth", depth)
                .header(header::CONTENT_TYPE, "application/xml; charset=utf-8");
            let answer = self.run(request, body)?;
            if !matches!(answer.status().as_u16(), 301 | 302 | 307 | 308) {
                return Ok((url, answer));
            }
            let to = answer.headers().get(header::LOCATION);
            let to = to.and_then(|to| to.to_str().ok()).ok_or(Error::Incomplete)?;
            url = self.resolve(&url, to)?;
        }
        Err(Error::Incomplete)
    }

    /// Sends `request` signed in, once more with a new token if the server refuses the one there was.
    fn run(&self, request: request::Builder, body: &str) -> Result<Response<ureq::Body>, Error> {
        let request = request.body(body).map_err(|_| Error::Incomplete)?;
        let grant = match &self.login {
            Login::Basic(login) => return self.send(request, login),
            Login::Bearer(grant) => grant,
        };
        let answer = self.send(request.clone(), &bearer(grant)?)?;
        if answer.status() != StatusCode::UNAUTHORIZED {
            return Ok(answer);
        }
        grant.refused();
        self.send(request, &bearer(grant)?)
    }

    fn send(&self, mut request: Request<&str>, login: &str) -> Result<Response<ureq::Body>, Error> {
        let login = HeaderValue::from_str(login).map_err(|_| Error::SignIn)?;
        request.headers_mut().insert(header::AUTHORIZATION, login);
        self.agent.run(request).map_err(|_| Error::Unreachable)
    }

    /// `href` from `base`, if it is on the server the sign-in is for.
    fn resolve(&self, base: &Url, href: &str) -> Result<Url, Error> {
        let url = base.join(href.trim()).map_err(|_| Error::Incomplete)?;
        if url.origin() == self.server.origin() || self.on_same_icloud(&url) {
            Ok(url)
        } else {
            Err(Error::Elsewhere(url.into()))
        }
    }

    /// Whether the user named an iCloud calendar server and `url` is on another one: `caldav.icloud.com` keeps each
    /// user's calendars on a host such as `p42-caldav.icloud.com`.
    fn on_same_icloud(&self, url: &Url) -> bool {
        self.kind.icloud
            && icloud_calendars(&self.server).is_some_and(|icloud| icloud_calendars(url) == Some(icloud))
    }

    /// As [`Self::resolve`], percent-encoded the one way, so the same item always has the same href.
    fn normal(&self, base: &Url, href: &str) -> Result<Url, Error> {
        let mut url = self.resolve(base, href)?;
        let decoded: Option<Vec<String>> = url.path_segments().and_then(|segments| {
            segments
                .map(|segment| {
                    let decoded = percent_encoding::percent_decode_str(segment).decode_utf8();
                    decoded.ok().map(Into::into)
                })
                .collect()
        });
        if let (Some(decoded), Ok(mut path)) = (decoded, url.path_segments_mut()) {
            path.clear().extend(decoded);
        }
        Ok(url)
    }
}

/// The domain of the iCloud, the one for mainland China or the other, that `url` is a calendar server of.
fn icloud_calendars(url: &Url) -> Option<&str> {
    if url.scheme() != "https" || url.port().is_some() {
        return None;
    }
    let (name, icloud) = url.domain()?.split_once('.')?;
    let shard = name
        .strip_prefix('p')
        .and_then(|name| name.strip_suffix("-caldav"));
    let shard = shard.is_some_and(|n| (1..=4).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()));
    let calendars = name == "caldav" || shard;
    (calendars && matches!(icloud, "icloud.com" | "icloud.com.cn")).then_some(icloud)
}

fn bearer(grant: &Grant) -> Result<Zeroizing<String>, Error> {
    match grant.access_token() {
        Ok(token) => Ok(Zeroizing::new(format!("Bearer {}", token.expose()))),
        Err(engine::Error::Auth(_)) => Err(Error::SignIn),
        Err(_) => Err(Error::Unreachable),
    }
}

/// The server the user means. Only HTTPS keeps the password from the network; a server on this computer needs none.
fn typed(server: &str) -> Result<Url, Error> {
    let server = server.trim();
    let url = if server.contains("://") {
        Url::parse(server)
    } else {
        Url::parse(&format!("https://{server}"))
    };
    let url = url.map_err(|_| Error::Address)?;
    let here = match url.host().ok_or(Error::Address)? {
        url::Host::Domain(domain) => domain == "localhost",
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    let secure = url.scheme() == "https" || url.scheme() == "http" && here;
    if secure && url.username().is_empty() && url.password().is_none() {
        Ok(url)
    } else {
        Err(Error::Address)
    }
}

/// A weak version isn't matched by `If-Match` at all (RFC 9110 §13.1.1), though servers that give one check it.
fn strong(etag: &str) -> &str {
    etag.strip_prefix("W/").unwrap_or(etag)
}

/// As text. ureq replaces what isn't UTF-8 only in the `text/` types.
fn lossy(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

fn refusal(status: u16) -> Error {
    match status {
        401 => Error::SignIn,
        403 => Error::Refused,
        status => Error::Status(status),
    }
}

#[cfg(test)]
mod tests;
