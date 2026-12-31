//! The `multistatus` answers of WebDAV (RFC 4918 §13).

use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::{Namespace, ResolveResult};

use super::Error;

const DAV: Namespace = Namespace(b"DAV:");
const CARDDAV: Namespace = Namespace(b"urn:ietf:params:xml:ns:carddav");
const MAX_DEPTH: usize = 32;

/// What a server says of one URL.
#[derive(Debug, Default)]
pub(super) struct Resource {
    pub(super) href: String,
    /// What it says of the URL as a whole, if anything.
    pub(super) status: Option<u16>,
    pub(super) principal: Option<String>,
    /// Where the user's address books are.
    pub(super) homes: Vec<String>,
    pub(super) is_collection: bool,
    pub(super) is_book: bool,
    pub(super) etag: Option<String>,
    pub(super) card: Option<String>,
    rights: Option<Vec<Element>>,
}

impl Resource {
    /// Whether the server says there is nothing there.
    pub(super) fn missing(&self) -> bool {
        matches!(self.status, Some(404 | 410))
    }

    /// Whether the server says it can't tell what is there.
    pub(super) fn failed(&self) -> bool {
        !self.missing() && self.status.is_some_and(|status| !(200..=299).contains(&status))
    }

    /// Whether its cards can be added, changed and removed. Servers that don't say are asked by trying.
    pub(super) fn writable(&self) -> bool {
        let Some(rights) = &self.rights else { return true };
        let has = |right| rights.contains(&right);
        has(Element::All)
            || has(Element::Write)
            || has(Element::Bind) && has(Element::WriteContent) && has(Element::Unbind)
    }

    /// Takes what `other` says of the same URL.
    fn add(&mut self, other: Resource) {
        self.principal = other.principal.or(self.principal.take());
        self.homes.extend(other.homes);
        self.is_collection |= other.is_collection;
        self.is_book |= other.is_book;
        self.etag = other.etag.or(self.etag.take());
        self.card = other.card.or(self.card.take());
        self.rights = other.rights.or(self.rights.take());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Element {
    Multistatus,
    Response,
    Href,
    Status,
    Propstat,
    Principal,
    Home,
    ResourceType,
    Collection,
    AddressBook,
    Etag,
    AddressData,
    Rights,
    Privilege,
    All,
    Write,
    WriteContent,
    Bind,
    Unbind,
    Other,
}

fn element(namespace: &ResolveResult, name: &[u8]) -> Element {
    match (namespace, name) {
        (ResolveResult::Bound(DAV), name) => match name {
            b"multistatus" => Element::Multistatus,
            b"response" => Element::Response,
            b"href" => Element::Href,
            b"status" => Element::Status,
            b"propstat" => Element::Propstat,
            b"current-user-principal" => Element::Principal,
            b"resourcetype" => Element::ResourceType,
            b"collection" => Element::Collection,
            b"getetag" => Element::Etag,
            b"current-user-privilege-set" => Element::Rights,
            b"privilege" => Element::Privilege,
            b"all" => Element::All,
            b"write" => Element::Write,
            b"write-content" => Element::WriteContent,
            b"bind" => Element::Bind,
            b"unbind" => Element::Unbind,
            _ => Element::Other,
        },
        (ResolveResult::Bound(CARDDAV), b"addressbook-home-set") => Element::Home,
        (ResolveResult::Bound(CARDDAV), b"addressbook") => Element::AddressBook,
        (ResolveResult::Bound(CARDDAV), b"address-data") => Element::AddressData,
        _ => Element::Other,
    }
}

/// Reads all of `answer`, or fails if it ends early.
pub(super) fn resources(answer: &str) -> Result<Vec<Resource>, Error> {
    let mut reader = NsReader::from_str(answer);
    let mut open: Vec<Element> = Vec::new();
    let mut resources = Vec::new();
    let mut resource = Resource::default();
    // Of the propstat being read, whose status may come last.
    let (mut found, mut status) = (Resource::default(), None);
    let mut text = String::new();
    let mut whole = false;
    loop {
        let (namespace, event) = reader.read_resolved_event().map_err(|_| Error::Incomplete)?;
        match event {
            Event::Start(start) => {
                let element = element(&namespace, start.local_name().as_ref());
                if open.is_empty() && element != Element::Multistatus || open.len() == MAX_DEPTH {
                    return Err(Error::Incomplete);
                }
                match element {
                    Element::Response => resource = Resource::default(),
                    Element::Propstat => (found, status) = (Resource::default(), None),
                    Element::Rights => found.rights = Some(Vec::new()),
                    _ => mark(&mut found, open.last(), element),
                }
                open.push(element);
                text.clear();
            }
            Event::Empty(empty) => {
                let element = element(&namespace, empty.local_name().as_ref());
                mark(&mut found, open.last(), element);
                whole |= open.is_empty() && element == Element::Multistatus;
            }
            Event::End(_) => {
                let element = open.pop().ok_or(Error::Incomplete)?;
                let text = std::mem::take(&mut text);
                match (open.last(), element) {
                    (None, _) => whole = true,
                    (Some(Element::Multistatus), Element::Response) => {
                        if resource.href.is_empty() {
                            return Err(Error::Incomplete);
                        }
                        resources.push(std::mem::take(&mut resource));
                    }
                    (Some(Element::Response), Element::Href) => text.trim().clone_into(&mut resource.href),
                    (Some(Element::Response), Element::Status) => {
                        resource.status = Some(code(&text)?);
                    }
                    (Some(Element::Response), Element::Propstat) => {
                        if status == Some(200) {
                            resource.add(std::mem::take(&mut found));
                        }
                    }
                    (Some(Element::Propstat), Element::Status) => status = Some(code(&text)?),
                    (Some(Element::Principal), Element::Href) => {
                        found.principal = Some(text.trim().to_owned());
                    }
                    (Some(Element::Home), Element::Href) => found.homes.push(text.trim().to_owned()),
                    (_, Element::Etag) => found.etag = Some(text.trim().to_owned()),
                    (_, Element::AddressData) => found.card = Some(text),
                    _ => {}
                }
            }
            Event::Text(more) => text.push_str(&more.decode().map_err(|_| Error::Incomplete)?),
            Event::CData(more) => text.push_str(&more.decode().map_err(|_| Error::Incomplete)?),
            Event::GeneralRef(reference) => {
                let name = reference.decode().map_err(|_| Error::Incomplete)?;
                match reference.resolve_char_ref() {
                    Ok(Some(c)) => text.push(c),
                    _ => text.push_str(
                        quick_xml::escape::resolve_predefined_entity(&name).ok_or(Error::Incomplete)?,
                    ),
                }
            }
            Event::Eof if whole => return Ok(resources),
            Event::Eof => return Err(Error::Incomplete),
            _ => {}
        }
    }
}

/// Notes an element that says something by being there.
fn mark(found: &mut Resource, within: Option<&Element>, element: Element) {
    match (within, element) {
        (Some(Element::ResourceType), Element::Collection) => found.is_collection = true,
        (Some(Element::ResourceType), Element::AddressBook) => found.is_book = true,
        (Some(Element::Privilege), right) => found.rights.get_or_insert_default().push(right),
        _ => {}
    }
}

/// The code of a status line, such as `HTTP/1.1 200 OK`.
fn code(line: &str) -> Result<u16, Error> {
    let code = line.split_whitespace().nth(1).and_then(|code| code.parse().ok());
    code.ok_or(Error::Incomplete)
}
