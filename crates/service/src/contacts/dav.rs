//! The requests to a CardDAV server, all to one origin.

use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use engine::Secret;
use mail_store::ServedCard;
use ureq::http::{Request, Response, header};
use url::Url;
use zeroize::Zeroizing;

use super::Error;
use super::xml::{self, Resource};

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ANSWER: u64 = 32 << 20;
/// Twice the longest card there can be here, and what a slow connection still gets within [`TIMEOUT`].
const MAX_CARDS: u64 = 8 << 20;
const MAX_REDIRECTS: usize = 5;

const FIND: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav"><d:prop><d:current-user-principal/>
<c:addressbook-home-set/><d:resourcetype/><d:current-user-privilege-set/></d:prop></d:propfind>"#;
const VERSIONS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:getetag/><d:resourcetype/></d:prop></d:propfind>"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Written {
    Done,
    /// The card on the server isn't the version the request was for.
    Changed,
    Missing,
    Refused,
}

/// What the server says of the cards it was asked for. It may leave out some, or fail on them.
#[derive(Debug, Default)]
pub(super) struct Cards {
    pub(super) served: Vec<ServedCard>,
    /// It says that it doesn't have one of them.
    pub(super) missing: bool,
}

#[derive(Debug)]
pub(super) enum Answer {
    Cards(Cards),
    TooLong,
    /// Something in one of the cards isn't XML, so none of them can be read.
    Unreadable,
}

pub(super) struct Dav {
    agent: ureq::Agent,
    server: Url,
    authorization: Zeroizing<String>,
}

impl Dav {
    pub(super) fn new(server: &str, username: &str, password: &Secret) -> Result<Self, Error> {
        let login = Zeroizing::new(format!("{username}:{}", password.expose()));
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(TIMEOUT))
                .max_redirects(0)
                .http_status_as_error(false)
                .allow_non_standard_methods(true)
                .build()
                .new_agent(),
            server: typed(server)?,
            authorization: Zeroizing::new(format!("Basic {}", BASE64_STANDARD.encode(&*login))),
        })
    }

    /// Finds the address book as RFC 6764 has it: the well-known path leads to the user's own page, and that to
    /// where their address books are.
    pub(super) fn find_book(&self) -> Result<String, Error> {
        let mut starts = vec![self.server.clone()];
        if self.server.path() == "/" {
            starts.insert(0, self.resolve(&self.server, "/.well-known/carddav")?);
        }
        let mut found = Err(Error::NoBook);
        for start in starts {
            found = self.propfind(&start, "0", FIND);
            if !matches!(found, Err(Error::Status(_) | Error::Incomplete)) {
                break;
            }
        }
        let (at, mut resources) = found?;
        if let Some(book) = resources.iter().find(|resource| resource.is_book) {
            return Ok(self.normal(&at, &book.href)?.into());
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
            let (at, principal) = self.propfind(&self.resolve(&at, principal)?, "0", FIND)?;
            found = homes(&at, &principal)?;
        }
        if found.is_empty() {
            found.push(at);
        }
        let mut books = Vec::new();
        for home in found {
            let at;
            (at, resources) = self.propfind(&home, "1", FIND)?;
            for book in resources
                .iter()
                .filter(|resource| resource.is_book && resource.writable())
            {
                books.push(self.normal(&at, &book.href)?);
            }
        }
        let book = books
            .into_iter()
            .min_by_key(|book| !book.path().trim_end_matches('/').ends_with("/default"));
        book.map(String::from).ok_or(Error::NoBook)
    }

    /// The href and version of every card in the address book, or an error if the list may not be whole.
    pub(super) fn versions(&self) -> Result<Vec<(String, String)>, Error> {
        let (at, resources) = self.propfind(&self.server, "1", VERSIONS)?;
        let book = self.normal(&at, at.as_str())?;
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
            whole |= path(&href) == path(&book);
            if !is_collection && path(&href) != path(&book) {
                versions.push((href.into(), etag.ok_or(Error::Incomplete)?));
            }
        }
        if whole {
            Ok(versions)
        } else {
            Err(Error::Incomplete)
        }
    }

    pub(super) fn cards<'a>(&self, hrefs: impl IntoIterator<Item = &'a String>) -> Result<Answer, Error> {
        let mut body = String::from(
            r#"<?xml version="1.0" encoding="utf-8"?>
<c:addressbook-multiget xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav">
<d:prop><d:getetag/><c:address-data/></d:prop>"#,
        );
        for href in hrefs {
            let path = &self.resolve(&self.server, href)?[url::Position::BeforePath..];
            body.push_str(&format!("<d:href>{}</d:href>", quick_xml::escape::escape(path)));
        }
        body.push_str("</c:addressbook-multiget>");
        let answer = self.multistatus("REPORT", &self.server, "0", &body, MAX_CARDS)?;
        let Some((at, text)) = answer else {
            return Ok(Answer::TooLong);
        };
        let Ok(resources) = xml::resources(&text) else {
            return Ok(Answer::Unreadable);
        };
        let mut cards = Cards::default();
        for resource in resources {
            cards.missing |= resource.missing();
            let (Some(etag), Some(card)) = (resource.etag, resource.card) else {
                continue;
            };
            cards.served.push(ServedCard {
                href: self.normal(&at, &resource.href)?.into(),
                etag,
                card,
            });
        }
        Ok(Answer::Cards(cards))
    }

    /// Where a new card called `name` goes.
    pub(super) fn new_href(&self, name: &str) -> Result<String, Error> {
        let mut href = self.server.clone();
        let mut path = href.path_segments_mut().map_err(|()| Error::Address)?;
        path.pop_if_empty().push(&format!("{name}.vcf"));
        drop(path);
        Ok(self.normal(&self.server, href.as_str())?.into())
    }

    /// Writes `card` over the version `etag`, or without one only where there is none yet.
    pub(super) fn put(&self, href: &str, etag: Option<&str>, card: &str) -> Result<Written, Error> {
        let condition = etag.map_or((header::IF_NONE_MATCH, "*"), |etag| {
            (header::IF_MATCH, strong(etag))
        });
        let card = card.replace("\r\n", "\n").replace('\n', "\r\n");
        self.write("PUT", href, Some(condition), &card)
    }

    pub(super) fn delete(&self, href: &str, etag: Option<&str>) -> Result<Written, Error> {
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
            .header(header::CONTENT_TYPE, "text/vcard; charset=utf-8");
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

    /// Fails if the server says that part of the answer is missing.
    fn propfind(&self, url: &Url, depth: &str, body: &str) -> Result<(Url, Vec<Resource>), Error> {
        let answer = self.multistatus("PROPFIND", url, depth, body, MAX_ANSWER)?;
        let (at, text) = answer.ok_or(Error::Incomplete)?;
        let resources = xml::resources(&text)?;
        if resources.iter().any(Resource::failed) {
            return Err(Error::Incomplete);
        }
        Ok((at, resources))
    }

    /// The answer, and the URL it came from after redirects, or `None` if it is over `limit` bytes. What isn't
    /// UTF-8 in it is replaced, as one card in another encoding would otherwise lose the rest.
    fn multistatus(
        &self,
        method: &str,
        url: &Url,
        depth: &str,
        body: &str,
        limit: u64,
    ) -> Result<Option<(Url, String)>, Error> {
        let mut url = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let request = Request::builder()
                .method(method)
                .uri(url.as_str())
                .header("Depth", depth)
                .header(header::CONTENT_TYPE, "application/xml; charset=utf-8");
            let mut answer = self.run(request, body)?;
            match answer.status().as_u16() {
                207 => {
                    return match answer.body_mut().with_config().limit(limit).read_to_vec() {
                        Ok(bytes) => Ok(Some((url, lossy(bytes)))),
                        Err(ureq::Error::BodyExceedsLimit(_)) => Ok(None),
                        Err(_) => Err(Error::Incomplete),
                    };
                }
                301 | 302 | 307 | 308 => {
                    let to = answer.headers().get(header::LOCATION);
                    let to = to.and_then(|to| to.to_str().ok()).ok_or(Error::Incomplete)?;
                    url = self.resolve(&url, to)?;
                }
                status => return Err(refusal(status)),
            }
        }
        Err(Error::Incomplete)
    }

    fn run(&self, request: ureq::http::request::Builder, body: &str) -> Result<Response<ureq::Body>, Error> {
        let request = request
            .header(header::AUTHORIZATION, self.authorization.as_str())
            .body(body)
            .map_err(|_| Error::Incomplete)?;
        self.agent.run(request).map_err(|_| Error::Unreachable)
    }

    /// `href` from `base`, if it is on the server the password is for.
    fn resolve(&self, base: &Url, href: &str) -> Result<Url, Error> {
        let url = base.join(href.trim()).map_err(|_| Error::Incomplete)?;
        if url.origin() == self.server.origin() {
            Ok(url)
        } else {
            Err(Error::Elsewhere(url.into()))
        }
    }

    /// As [`Self::resolve`], percent-encoded the one way, so the same card always has the same href.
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
