//! The address book of an account kept in step with one on its server, over CardDAV (RFC 6352).
//!
//! The server's list of versions says what changed there. Nothing is removed here unless that list came whole, and
//! an edit is only written over the version it was made from.
//!
//! Adapted from Overlook's `crates/overlook-provider/src/caldav/` and `crates/overlook-app/src/carddav_sync.rs`
//! (MIT), see THIRD_PARTY_NOTICES.md.

mod dav;
mod xml;

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::Path;

use engine::{AccountId, ContactId, Secret};
use mail_store::{PasswordError, Store, WaitingCard};

use crate::download::{put_in_place, staged, unwritten};
use dav::{Answer, Dav, Written};

/// Cards asked for in one request, which is also how many are in memory at once.
const BATCH: usize = 25;
/// How often an edit is made again on a card that changed on the server meanwhile.
const TRIES: usize = 3;
const TOO_MANY_REQUESTS: u16 = 429;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("not the address of a contacts server: it must use https")]
    Address,
    #[error("the contacts server doesn't take the username and password")]
    SignIn,
    #[error("the contacts server doesn't allow it")]
    Refused,
    #[error("couldn't reach the contacts server")]
    Unreachable,
    /// The password isn't sent to this URL unless the user names it as the server. It can hold their address, and
    /// errors are logged, so the message leaves it out.
    #[error("the contacts are on another server")]
    Elsewhere(String),
    #[error("the server has no address book that can be changed")]
    NoBook,
    #[error("the contacts server answered with HTTP status {0}")]
    Status(u16),
    #[error("the contacts server's answer isn't complete")]
    Incomplete,
    #[error(transparent)]
    Keyring(#[from] PasswordError),
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

/// The URL of the address book of `username` on `server`: a host name, or the `https` URL of a server or of an
/// address book on it.
pub fn find_book(server: &str, username: &str, password: &Secret) -> Result<String, Error> {
    Dav::new(server, username, password)?.find_book()
}

/// Brings `account`'s contacts here and on its server in step, if they sync.
pub fn sync(store: &mut Store, account: AccountId, username: &str, password: &Secret) -> Result<(), Error> {
    let Some(book) = store.contacts_server(account)? else {
        return Ok(());
    };
    let dav = Dav::new(&book, username, password)?;
    // Of an account whose sync ended, so that they are matched and given to this one.
    store.let_go_of_contacts()?;
    pull(&dav, store, account, &book)?;
    store.give_kept_here(account, &book)?;
    push(&dav, store, account, &book)
}

/// Writes the whole address book, or only `contact`, to the `.vcf` file `to`, which stays as it was if that fails.
pub fn export(store: &Store, contact: Option<ContactId>, to: &Path) -> engine::Result<()> {
    let mut file = staged(to)?;
    store.export_cards(contact, |card| file.write_all(card.as_bytes()).map_err(unwritten))?;
    put_in_place(file, to)
}

fn pull(dav: &Dav, store: &mut Store, account: AccountId, book: &str) -> Result<(), Error> {
    let mut had: HashMap<String, Option<String>> = store.served_versions(account)?.into_iter().collect();
    let mut changed = dav.versions()?;
    changed.retain(|(href, etag)| had.remove(href).flatten().as_ref() != Some(etag));
    let mut batches: Vec<&[(String, String)]> = changed.chunks(BATCH).collect();
    while let Some(batch) = batches.pop() {
        match (dav.cards(batch.iter().map(|(href, _)| href))?, batch) {
            // One the server failed on is asked for again at the next sync.
            (Answer::Cards(cards), _) => store.keep_served(account, book, &cards.served)?,
            // It is longer than any card that can be kept, and mustn't hold up the rest.
            (Answer::TooLong, [(href, etag)]) => store.pass_over_card(account, book, href, etag)?,
            // Nor must this one, which is asked for again at the next sync.
            (Answer::Unreadable, [_]) => {}
            (Answer::TooLong | Answer::Unreadable, _) => {
                let (some, others) = batch.split_at(batch.len() / 2);
                batches.extend([some, others]);
            }
        }
    }
    let gone: Vec<String> = had.into_keys().collect();
    Ok(store.drop_served(account, book, &gone)?)
}

fn push(dav: &Dav, store: &mut Store, account: AccountId, book: &str) -> Result<(), Error> {
    let mut refused = false;
    let mut failed = None;
    let mut later = HashSet::new();
    for _ in 0..TRIES {
        for id in store.waiting_contacts(account)? {
            if later.contains(&id) {
                continue;
            }
            // The user may have deleted it, or ended the sync, while those before it were sent.
            let Some(waiting) = store.waiting_card(account, book, id)? else {
                continue;
            };
            match tell(dav, store, account, book, &waiting) {
                Ok(written) => refused |= written == Some(Written::Refused),
                // It waits for the next sync, and mustn't hold up the rest.
                Err(error @ Error::Status(status)) if status != TOO_MANY_REQUESTS => {
                    later.insert(id);
                    failed.get_or_insert(error);
                }
                Err(error) => return Err(error),
            }
        }
    }
    match failed {
        Some(error) => Err(error),
        None if refused => Err(Error::Refused),
        None => Ok(()),
    }
}

/// Tells the server of `waiting` and keeps what it made of it. `None` if it isn't to be sent after all.
fn tell(
    dav: &Dav,
    store: &mut Store,
    account: AccountId,
    book: &str,
    waiting: &WaitingCard,
) -> Result<Option<Written>, Error> {
    let Some(written) = send(dav, store, waiting)? else {
        return Ok(None);
    };
    match written {
        Written::Refused => store.card_refused(waiting.id)?,
        Written::Done | Written::Missing if waiting.deleted => store.deletion_sent(waiting.id)?,
        _ => {
            if written == Written::Done {
                store.card_sent(waiting.id, &waiting.card)?;
            }
            if let Some(href) = store.card_href(waiting.id)? {
                match dav.cards([&href])? {
                    Answer::Cards(cards) if cards.missing => store.drop_served(account, book, &[href])?,
                    Answer::Cards(cards) => store.keep_served(account, book, &cards.served)?,
                    Answer::TooLong | Answer::Unreadable => {}
                }
            }
        }
    }
    Ok(Some(written))
}

fn send(dav: &Dav, store: &mut Store, waiting: &WaitingCard) -> Result<Option<Written>, Error> {
    let etag = waiting.etag.as_deref();
    let written = match &waiting.href {
        Some(href) if waiting.deleted => dav.delete(href, etag),
        Some(href) => dav.put(href, etag, &waiting.card),
        None => {
            let href = dav.new_href(&mail_store::random_name()?)?;
            if !store.sending_card(waiting.id, &href, &waiting.card)? {
                return Ok(None);
            }
            dav.put(&href, None, &waiting.card)
        }
    };
    written.map(Some)
}

#[cfg(test)]
mod tests;
