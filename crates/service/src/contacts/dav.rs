//! The requests to a CardDAV server.

use engine::{Credential, Secret};
use mail_store::ServedCard;

use super::Error;
pub(super) use crate::dav::Written;
use crate::dav::{self, CONTACTS};

/// What the server says of the cards it was asked for. It may leave out some, or fail on them.
#[derive(Debug)]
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

pub(super) struct Dav(dav::Dav);

impl Dav {
    pub(super) fn new(server: &str, username: &str, password: &Secret) -> Result<Self, Error> {
        let password = Credential::Password(password.clone());
        Ok(Self(dav::Dav::new(&CONTACTS, server, username, &password)?))
    }

    pub(super) fn find_book(&self) -> Result<String, Error> {
        let books = self.0.find(|_, _| None)?.into_iter().map(|book| book.url);
        books
            .min_by_key(|book| !book.trim_end_matches('/').ends_with("/default"))
            .ok_or(Error::NoBook)
    }

    pub(super) fn versions(&self) -> Result<Vec<(String, String)>, Error> {
        Ok(self.0.versions()?)
    }

    pub(super) fn cards<'a>(&self, hrefs: impl IntoIterator<Item = &'a String>) -> Result<Answer, Error> {
        Ok(match self.0.multiget(hrefs)? {
            dav::Answer::Items(items) => {
                let served = items.served.into_iter().map(|item| ServedCard {
                    href: item.href,
                    etag: item.etag,
                    card: item.data,
                });
                Answer::Cards(Cards {
                    served: served.collect(),
                    missing: items.missing,
                })
            }
            dav::Answer::TooLong => Answer::TooLong,
            dav::Answer::Unreadable => Answer::Unreadable,
        })
    }

    pub(super) fn new_href(&self, name: &str) -> Result<String, Error> {
        Ok(self.0.new_href(name)?)
    }

    pub(super) fn put(&self, href: &str, etag: Option<&str>, card: &str) -> Result<Written, Error> {
        Ok(self.0.put(href, etag, card)?)
    }

    pub(super) fn delete(&self, href: &str, etag: Option<&str>) -> Result<Written, Error> {
        Ok(self.0.delete(href, etag)?)
    }
}

impl From<dav::Error> for Error {
    fn from(error: dav::Error) -> Self {
        match error {
            dav::Error::Address => Self::Address,
            dav::Error::SignIn => Self::SignIn,
            dav::Error::Refused => Self::Refused,
            dav::Error::Unreachable => Self::Unreachable,
            dav::Error::Elsewhere(url) => Self::Elsewhere(url),
            dav::Error::Status(status) => Self::Status(status),
            dav::Error::Incomplete => Self::Incomplete,
        }
    }
}
