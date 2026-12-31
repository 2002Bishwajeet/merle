use engine::{Account, AccountId, BookContact, ContactId};
use mail_mime::vcard;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::{Error, Result, Store};

/// The first of `Store::suggest`'s queries.
pub(crate) const SUGGEST: &str = "SELECT nullif(b.name, ''), e.email
     FROM address_book_emails e
     JOIN address_book b ON b.id = e.contact_id
     LEFT JOIN contacts c ON c.address = e.address
     WHERE e.words GLOB ?1 AND b.waiting != 2
       AND NOT EXISTS (SELECT 1 FROM forgotten_contacts f WHERE f.address = e.address)
     GROUP BY e.address
     ORDER BY coalesce(c.sent_count, 0) > 0 DESC, coalesce(c.rank, 0) DESC, b.sorts, e.position LIMIT ?2";

const SAME_CARD: &str = "SELECT id, card FROM address_book WHERE uid = ?1 AND waiting != 2";

/// The contact a card of the server is of: the one at its href, or else one with its UID the server doesn't have.
const HAD_CARD: &str = "SELECT id, card, served, waiting, href IS NULL FROM address_book
     WHERE account_id = ?1 AND href = ?2
        OR href IS NULL AND uid = ?3 AND (account_id IS NULL OR account_id = ?1)
     ORDER BY href IS NULL LIMIT 1";

const NO_LONGER_SYNCED: &str =
    "account_id IS NOT NULL AND account_id NOT IN (SELECT account_id FROM contacts_servers)";

const NOTHING: u8 = 0;
const UPLOAD: u8 = 1;
const DELETE: u8 = 2;

/// A contact in the list of the address book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookRow {
    pub id: ContactId,
    /// See [`BookContact::called`].
    pub name: String,
    /// Their first address, or else their phone or organisation; empty if that is their name.
    pub detail: String,
}

/// A contact of the address book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptContact {
    pub id: ContactId,
    /// The account whose server has it too.
    pub account: Option<AccountId>,
    pub contact: BookContact,
}

/// What [`Store::import_cards`] did with the cards of a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BookImport {
    pub added: usize,
    pub updated: usize,
    /// In the address book already, as they are.
    pub had: usize,
    /// Groups, and cards that say nothing Merle shows.
    pub skipped: usize,
}

/// A contact the server is still to be told of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingCard {
    pub id: ContactId,
    pub card: String,
    /// `None` until it is first sent.
    pub href: Option<String>,
    pub etag: Option<String>,
    /// It was deleted here.
    pub deleted: bool,
}

/// A card as its server has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedCard {
    pub href: String,
    pub etag: String,
    pub card: String,
}

impl Store {
    /// The contacts with every word of `search` somewhere in them, by name.
    pub fn book(&self, search: &str) -> Result<Vec<BookRow>> {
        let search = folded(search);
        let words: Vec<&str> = search.split_whitespace().collect();
        let sql = format!(
            "SELECT id, name, organisation, phone,
                    (SELECT email FROM address_book_emails WHERE contact_id = id AND position = 0)
             FROM address_book WHERE waiting != {DELETE} {} ORDER BY sorts, id",
            "AND instr(words, ?) ".repeat(words.len())
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(words), |row| {
            let email: Option<String> = row.get(4)?;
            let contact = BookContact {
                name: row.get(1)?,
                emails: email.into_iter().collect(),
                organisation: row.get(2)?,
                phone: row.get(3)?,
                notes: String::new(),
            };
            let name = contact.called().to_owned();
            Ok(BookRow {
                id: ContactId(row.get(0)?),
                detail: contact
                    .emails
                    .into_iter()
                    .chain([contact.phone, contact.organisation])
                    .find(|text| !text.is_empty() && *text != name)
                    .unwrap_or_default(),
                name,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn book_contact(&self, id: ContactId) -> Result<Option<KeptContact>> {
        let kept = self
            .conn
            .prepare_cached(
                "SELECT s.account_id, b.name, b.phone, b.organisation, b.notes FROM address_book b
                 LEFT JOIN contacts_servers s ON s.account_id = b.account_id
                 WHERE b.id = ?1 AND b.waiting != 2",
            )?
            .query_row([id.0], |row| {
                Ok(KeptContact {
                    id,
                    account: row.get::<_, Option<u64>>(0)?.map(AccountId),
                    contact: BookContact {
                        name: row.get(1)?,
                        emails: Vec::new(),
                        phone: row.get(2)?,
                        organisation: row.get(3)?,
                        notes: row.get(4)?,
                    },
                })
            })
            .optional()?;
        let Some(mut kept) = kept else { return Ok(None) };
        kept.contact.emails = self
            .conn
            .prepare_cached("SELECT email FROM address_book_emails WHERE contact_id = ?1 ORDER BY position")?
            .query_map([id.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(kept))
    }

    /// Whom of the address book `email` belongs to.
    pub fn in_book(&self, email: &str) -> Result<Option<ContactId>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT b.id FROM address_book_emails e JOIN address_book b ON b.id = e.contact_id
                 WHERE e.address = ?1 AND b.waiting != 2 ORDER BY e.position, b.id LIMIT 1",
            )?
            .query_row([email.trim().to_lowercase()], |row| row.get(0).map(ContactId))
            .optional()?)
    }

    /// Adds `contact`, on the server of the first account whose contacts sync if there is one, and suggests its
    /// addresses again if they were forgotten.
    pub fn add_to_book(&mut self, contact: &BookContact) -> Result<ContactId> {
        let uid = random_name()?;
        let card = vcard::new(contact, &uid);
        let tx = self.write()?;
        let id = add(&tx, &card, &uid, contact)?;
        tx.commit()?;
        Ok(id)
    }

    /// Changes what differs from `before` to `after`; the rest of the contact stays as it is by now.
    pub fn edit_book_contact(
        &mut self,
        id: ContactId,
        before: &BookContact,
        after: &BookContact,
    ) -> Result<()> {
        let tx = self.write()?;
        let card: Option<String> = tx
            .query_row("SELECT card FROM address_book WHERE id = ?1", [id.0], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(card) = card.filter(|_| before != after) else {
            return Ok(());
        };
        let card = vcard::edited(&card, before, after);
        let uid = vcard::uid(&card).unwrap_or_default();
        change(&tx, id, &card, &uid, &vcard::read(&card).unwrap_or_default())?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_book_contact(&mut self, id: ContactId) -> Result<()> {
        let tx = self.write()?;
        tx.execute("DELETE FROM address_book WHERE id = ?1 AND href IS NULL", [id.0])?;
        tx.execute("UPDATE address_book SET waiting = 2 WHERE id = ?1", [id.0])?;
        tx.commit()?;
        Ok(())
    }

    /// Adds the cards of the `.vcf` file with the text `file`. One with the UID of a contact here replaces its
    /// card, and one that says the same as a contact here isn't added. Each card is in a transaction of its own, so
    /// mail is written in between, and importing a file again that stopped halfway goes on with the rest.
    pub fn import_cards(&mut self, file: &str) -> Result<BookImport> {
        let mut import = BookImport::default();
        for card in vcard::cards(file) {
            let Some(contact) = vcard::read(card) else {
                import.skipped += 1;
                continue;
            };
            let uid = vcard::uid(card);
            let new_uid = uid.clone().map_or_else(random_name, Ok)?;
            let named = vcard::with_uid(card, &new_uid);
            let tx = self.write()?;
            let same = tx
                .prepare_cached(SAME_CARD)?
                .query_row([&uid], |row| {
                    Ok((ContactId(row.get(0)?), row.get::<_, String>(1)?))
                })
                .optional()?;
            match same {
                Some((_, had)) if had == card => import.had += 1,
                Some((id, _)) => {
                    change(&tx, id, card, &new_uid, &contact)?;
                    import.updated += 1;
                }
                None if has_alike(&tx, &contact, None)? => import.had += 1,
                None => {
                    add(&tx, &named, &new_uid, &contact)?;
                    import.added += 1;
                }
            }
            tx.commit()?;
        }
        Ok(import)
    }

    /// Hands `write` the text of a `.vcf` file with the whole address book, or only `contact`, a card at a time.
    pub fn export_cards<E: From<Error>>(
        &self,
        contact: Option<ContactId>,
        mut write: impl FnMut(&str) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        let failed = |error: rusqlite::Error| E::from(error.into());
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT card FROM address_book WHERE waiting != 2 AND (?1 IS NULL OR id = ?1) ORDER BY sorts, id",
            )
            .map_err(failed)?;
        let mut rows = stmt.query([contact.map(|id| id.0)]).map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            let mut card: String = row.get(0).map_err(failed)?;
            if !card.ends_with('\n') {
                card.push_str("\r\n");
            }
            write(&card)?;
        }
        Ok(())
    }

    /// The URL of the address book `account`'s contacts sync with; `None` if they don't.
    pub fn contacts_server(&self, account: AccountId) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT url FROM contacts_servers WHERE account_id = ?1")?
            .query_row([account.0], |row| row.get(0))
            .optional()?)
    }

    /// Syncs `account`'s contacts with the address book at `url`, or no longer. The contacts it had stay here, and
    /// are the same ones if it syncs again. Follow the end of a sync with [`Store::let_go_of_contacts`].
    pub fn set_contacts_server(&mut self, account: AccountId, url: Option<&str>) -> Result<()> {
        let tx = self.write()?;
        if let Some(url) = url
            && syncs_with(&tx, account, url)?
        {
            return Ok(());
        }
        end_sync(&tx, account)?;
        if let Some(url) = url {
            let_all_go(&tx)?;
            tx.execute(
                "INSERT INTO contacts_servers (account_id, url) VALUES (?1, ?2)",
                params![account.0, url],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Has the contacts whose sync ended kept only here from now on. It writes each of their cards again, in a
    /// transaction of its own so that mail is written in between: call it off the UI thread.
    pub fn let_go_of_contacts(&mut self) -> Result<()> {
        for id in no_longer_synced(&self.conn)? {
            let tx = self.write()?;
            let_go(&tx, id)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The version last looked at of each of `account`'s cards on its server, by its href, passed over or kept.
    pub fn served_versions(&self, account: AccountId) -> Result<Vec<(String, Option<String>)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT href, etag FROM passed_over_cards WHERE account_id = ?1
             UNION ALL
             SELECT href, etag FROM address_book b WHERE account_id = ?1 AND href IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM passed_over_cards p WHERE p.account_id = ?1 AND p.href = b.href)",
        )?;
        let rows = stmt.query_map([account.0], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps cards as `account`'s address book at `url` has them now. An edit the server doesn't have yet is made on
    /// its new card, and a contact deleted here stays deleted. Nothing is kept once the account's contacts no longer
    /// sync with `url`.
    pub fn keep_served(&mut self, account: AccountId, url: &str, cards: &[ServedCard]) -> Result<()> {
        let tx = self.write()?;
        if !syncs_with(&tx, account, url)? {
            return Ok(());
        }
        for ServedCard { href, etag, card } in cards {
            let Some(theirs) = vcard::read(card) else {
                pass_over(&tx, account, href, etag)?;
                continue;
            };
            no_longer_passed_over(&tx, account, href)?;
            let uid = vcard::uid(card);
            let had = tx
                .prepare_cached(HAD_CARD)?
                .query_row(params![account.0, href, uid], Had::read)
                .optional()?;
            let mut mine = None;
            let id = match had {
                None => blank(&tx, None)?,
                Some(had) if had.waiting == DELETE => {
                    tx.execute(
                        "UPDATE address_book SET etag = ?2 WHERE id = ?1",
                        params![had.id.0, etag],
                    )?;
                    continue;
                }
                Some(had) => {
                    if let Some(after) = vcard::read(&had.card)
                        && (had.waiting == UPLOAD || had.found_by_uid)
                    {
                        let merged = match had.served.as_deref().and_then(vcard::read) {
                            Some(base) => vcard::edited(card, &base, &after),
                            None => vcard::edited(card, &theirs, &with_the_rest_of(after, &theirs)),
                        };
                        mine = vcard::read(&merged)
                            .filter(|merged| *merged != theirs)
                            .map(|contact| (merged, contact));
                    }
                    had.id
                }
            };
            let (kept, contact) = mine
                .as_ref()
                .map_or((card, &theirs), |(card, contact)| (card, contact));
            fill(&tx, id, kept, &uid.unwrap_or_default(), contact)?;
            tx.execute(
                "UPDATE address_book SET account_id = ?2, href = ?3, etag = ?4, served = ?5, waiting = ?6
                 WHERE id = ?1",
                params![
                    id.0,
                    account.0,
                    href,
                    etag,
                    mine.is_some().then_some(card),
                    if mine.is_some() { UPLOAD } else { NOTHING },
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes that the card at `href` in `account`'s address book at `url` can't be kept, in its version `etag`.
    pub fn pass_over_card(&mut self, account: AccountId, url: &str, href: &str, etag: &str) -> Result<()> {
        let tx = self.write()?;
        if syncs_with(&tx, account, url)? {
            pass_over(&tx, account, href, etag)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// `account`'s address book at `url` no longer has the cards at `hrefs`. Their contacts go, but one with an edit
    /// is sent again as a new one. Nothing goes once the account's contacts no longer sync with `url`.
    pub fn drop_served(&mut self, account: AccountId, url: &str, hrefs: &[String]) -> Result<()> {
        let tx = self.write()?;
        if !syncs_with(&tx, account, url)? {
            return Ok(());
        }
        for href in hrefs {
            no_longer_passed_over(&tx, account, href)?;
            tx.execute(
                "UPDATE address_book SET href = NULL, etag = NULL, served = NULL
                 WHERE account_id = ?1 AND href = ?2 AND waiting = 1",
                params![account.0, href],
            )?;
            tx.execute(
                "DELETE FROM address_book WHERE account_id = ?1 AND href = ?2",
                params![account.0, href],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Has the contacts kept only here sent to `account`'s address book at `url`, once each time it starts to sync.
    /// Call it after a whole download, which has found those the server has by their UID. One that says the same as
    /// a contact of the account stays only here.
    pub fn give_kept_here(&mut self, account: AccountId, url: &str) -> Result<()> {
        let tx = self.write()?;
        let first = tx.execute(
            "UPDATE contacts_servers SET given = 1 WHERE account_id = ?1 AND url = ?2 AND given = 0",
            params![account.0, url],
        )?;
        if first == 0 {
            return Ok(());
        }
        let here: Vec<ContactId> = tx
            .prepare("SELECT id FROM address_book WHERE account_id IS NULL ORDER BY id")?
            .query_map([], |row| row.get(0).map(ContactId))?
            .collect::<rusqlite::Result<_>>()?;
        for id in here {
            let card: String = tx
                .prepare_cached("SELECT card FROM address_book WHERE id = ?1")?
                .query_row([id.0], |row| row.get(0))?;
            let contact = vcard::read(&card).unwrap_or_default();
            if !has_alike(&tx, &contact, Some(account))? {
                tx.prepare_cached("UPDATE address_book SET account_id = ?2, waiting = 1 WHERE id = ?1")?
                    .execute([id.0, account.0])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The contacts `account`'s server is still to be told of, deletions first.
    pub fn waiting_contacts(&self, account: AccountId) -> Result<Vec<ContactId>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM address_book WHERE account_id = ?1 AND waiting != 0 ORDER BY waiting DESC, id",
        )?;
        let rows = stmt.query_map([account.0], |row| row.get(0).map(ContactId))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `id` as it waits now, or `None` if it no longer waits for `account`'s address book at `url`.
    pub fn waiting_card(&self, account: AccountId, url: &str, id: ContactId) -> Result<Option<WaitingCard>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT b.card, b.href, b.etag, b.waiting FROM address_book b
                 JOIN contacts_servers s ON s.account_id = b.account_id
                 WHERE b.id = ?1 AND b.account_id = ?2 AND s.url = ?3 AND b.waiting != 0",
            )?
            .query_row(params![id.0, account.0, url], |row| {
                Ok(WaitingCard {
                    id,
                    card: row.get(0)?,
                    href: row.get(1)?,
                    etag: row.get(2)?,
                    deleted: row.get::<_, u8>(3)? == DELETE,
                })
            })
            .optional()?)
    }

    /// Where the server has `id`, if it was ever sent.
    pub fn card_href(&self, id: ContactId) -> Result<Option<String>> {
        let href = self
            .conn
            .prepare_cached("SELECT href FROM address_book WHERE id = ?1")?
            .query_row([id.0], |row| row.get(0))
            .optional()?;
        Ok(href.flatten())
    }

    /// Notes that `card` is about to be created at `href`, so that a lost answer isn't taken for a new contact.
    /// `false` if it no longer is to be sent.
    pub fn sending_card(&mut self, id: ContactId, href: &str, card: &str) -> Result<bool> {
        let noted = self.conn.execute(
            "UPDATE address_book SET href = ?2, served = ?3
             WHERE id = ?1 AND account_id IN (SELECT account_id FROM contacts_servers)",
            params![id.0, href, card],
        )?;
        Ok(noted > 0)
    }

    /// The server took `card`. What it made of it is still to be read, so its version isn't known yet.
    pub fn card_sent(&mut self, id: ContactId, card: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE address_book SET etag = NULL, served = CASE WHEN card = ?2 THEN NULL ELSE ?2 END,
                 waiting = CASE WHEN waiting = 1 AND card = ?2 THEN 0 ELSE waiting END
             WHERE id = ?1 AND account_id IS NOT NULL",
            params![id.0, card],
        )?;
        Ok(())
    }

    /// The server no longer has the contact deleted here.
    pub fn deletion_sent(&mut self, id: ContactId) -> Result<()> {
        self.conn
            .execute("DELETE FROM address_book WHERE id = ?1 AND waiting = 2", [id.0])?;
        Ok(())
    }

    /// The server refuses what `id` waited with: its own card counts again, and a contact it never had stays here
    /// only.
    pub fn card_refused(&mut self, id: ContactId) -> Result<()> {
        let tx = self.write()?;
        let kept = tx
            .query_row(
                "SELECT iif(etag IS NULL, card, coalesce(served, card)), etag IS NOT NULL FROM address_book WHERE id = ?1",
                [id.0],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?;
        let Some((card, had)) = kept else { return Ok(()) };
        if let Some(contact) = vcard::read(&card) {
            fill(&tx, id, &card, &vcard::uid(&card).unwrap_or_default(), &contact)?;
        }
        tx.execute(
            "UPDATE address_book SET served = NULL, waiting = 0, account_id = iif(?2, account_id, NULL),
                 href = iif(?2, href, NULL)
             WHERE id = ?1",
            params![id.0, had],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Ends the sync of `account`'s contacts if it is about to sign in as `next`: the password kept for that login
/// was never meant for the server its contacts are on, and an OAuth token is no password.
pub(crate) fn end_sync_of_another_login(tx: &Transaction, next: &Account) -> Result<()> {
    let ends = tx
        .prepare_cached(
            "SELECT 1 FROM contacts_servers s JOIN accounts a ON a.id = s.account_id
             WHERE a.id = ?1 AND (?4 OR lower(a.host) != lower(?2) OR a.username != ?3)",
        )?
        .exists(params![next.id.0, next.host, next.username, next.oauth.is_some()])?;
    if ends { end_sync(tx, next.id) } else { Ok(()) }
}

fn syncs_with(tx: &Transaction, account: AccountId, url: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM contacts_servers WHERE account_id = ?1 AND url = ?2")?
        .exists(params![account.0, url])?)
}

fn pass_over(tx: &Transaction, account: AccountId, href: &str, etag: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO passed_over_cards (account_id, href, etag) VALUES (?1, ?2, ?3)",
    )?
    .execute(params![account.0, href, etag])?;
    Ok(())
}

fn no_longer_passed_over(tx: &Transaction, account: AccountId, href: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM passed_over_cards WHERE account_id = ?1 AND href = ?2")?
        .execute(params![account.0, href])?;
    Ok(())
}

/// The contacts `account` synced stay, and [`let_go`] is still to be called for them.
fn end_sync(tx: &Transaction, account: AccountId) -> Result<()> {
    tx.execute("DELETE FROM contacts_servers WHERE account_id = ?1", [account.0])?;
    Ok(())
}

/// Ends the sync of `account`'s contacts before the account goes, which would take those it synced with it.
pub(crate) fn end_sync_of_removed(tx: &Transaction, account: AccountId) -> Result<()> {
    end_sync(tx, account)?;
    let_all_go(tx)
}

fn let_all_go(tx: &Transaction) -> Result<()> {
    for id in no_longer_synced(tx)? {
        let_go(tx, id)?;
    }
    Ok(())
}

/// The contacts of an account whose sync ended.
fn no_longer_synced(conn: &Connection) -> Result<Vec<ContactId>> {
    let mut stmt = conn.prepare_cached(&format!("SELECT id FROM address_book WHERE {NO_LONGER_SYNCED}"))?;
    let rows = stmt.query_map([], |row| row.get(0).map(ContactId))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Keeps `id` only here if its sync ended, or deletes it if the server was still to be told of that.
fn let_go(tx: &Transaction, id: ContactId) -> Result<()> {
    tx.prepare_cached(&format!(
        "DELETE FROM address_book WHERE id = ?1 AND waiting = 2 AND {NO_LONGER_SYNCED}"
    ))?
    .execute([id.0])?;
    tx.prepare_cached(&format!(
        "UPDATE address_book SET served = CASE WHEN href IS NULL THEN NULL ELSE coalesce(served, card) END,
             account_id = NULL, href = NULL, etag = NULL, waiting = 0
         WHERE id = ?1 AND {NO_LONGER_SYNCED}"
    ))?
    .execute([id.0])?;
    Ok(())
}

struct Had {
    id: ContactId,
    card: String,
    served: Option<String>,
    waiting: u8,
    found_by_uid: bool,
}

impl Had {
    fn read(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: ContactId(row.get(0)?),
            card: row.get(1)?,
            served: row.get(2)?,
            waiting: row.get(3)?,
            found_by_uid: row.get(4)?,
        })
    }
}

/// A row for [`fill`], still to be sent to the server of `account` if it has one.
fn blank(tx: &Transaction, account: Option<u64>) -> Result<ContactId> {
    tx.execute(
        "INSERT INTO address_book (account_id, name, phone, organisation, notes, sorts, words, uid, card, waiting)
         VALUES (?1, '', '', '', '', '', '', '', '', ?2)",
        params![account, if account.is_some() { UPLOAD } else { NOTHING }],
    )?;
    Ok(ContactId(
        u64::try_from(tx.last_insert_rowid()).unwrap_or_default(),
    ))
}

/// A new contact with `card`, which is named `uid` and reads as `contact`.
fn add(tx: &Transaction, card: &str, uid: &str, contact: &BookContact) -> Result<ContactId> {
    let account: Option<u64> = tx
        .prepare_cached("SELECT min(account_id) FROM contacts_servers")?
        .query_row([], |row| row.get(0))?;
    let id = blank(tx, account)?;
    fill(tx, id, card, uid, contact)?;
    if account.is_none() {
        tx.execute("UPDATE address_book SET served = card WHERE id = ?1", [id.0])?;
    }
    for email in &contact.emails {
        tx.prepare_cached("DELETE FROM forgotten_contacts WHERE address = ?1")?
            .execute([email.to_lowercase()])?;
    }
    Ok(id)
}

/// `contact`, and what only `other` has. For two of one person of which neither is known to be the newer.
fn with_the_rest_of(contact: BookContact, other: &BookContact) -> BookContact {
    let or = |own: String, other: &String| if own.is_empty() { other.clone() } else { own };
    let mut emails = other.emails.clone();
    for email in contact.emails {
        if !emails.iter().any(|had| had.eq_ignore_ascii_case(&email)) {
            emails.push(email);
        }
    }
    BookContact {
        name: or(contact.name, &other.name),
        emails,
        phone: or(contact.phone, &other.phone),
        organisation: or(contact.organisation, &other.organisation),
        notes: or(contact.notes, &other.notes),
    }
}

/// An edit made here.
fn change(tx: &Transaction, id: ContactId, card: &str, uid: &str, contact: &BookContact) -> Result<()> {
    tx.execute(
        "UPDATE address_book SET served = iif(href IS NOT NULL AND waiting = 0, card, served),
             waiting = iif(account_id IS NULL, 0, 1)
         WHERE id = ?1",
        [id.0],
    )?;
    fill(tx, id, card, uid, contact)
}

fn fill(tx: &Transaction, id: ContactId, card: &str, uid: &str, contact: &BookContact) -> Result<()> {
    let digits: String = contact.phone.chars().filter(char::is_ascii_digit).collect();
    let mut words: Vec<&str> = vec![&contact.name, &contact.organisation, &contact.phone, &digits];
    words.extend(contact.emails.iter().map(String::as_str));
    words.push(&contact.notes);
    tx.prepare_cached(
        "UPDATE address_book SET name = ?2, phone = ?3, organisation = ?4, notes = ?5, sorts = ?6, words = ?7,
             uid = ?8, card = ?9
         WHERE id = ?1",
    )?
    .execute(params![
        id.0,
        contact.name,
        contact.phone,
        contact.organisation,
        contact.notes,
        folded(contact.called()),
        folded(&words.join("\n")),
        uid,
        card,
    ])?;
    tx.prepare_cached("DELETE FROM address_book_emails WHERE contact_id = ?1")?
        .execute([id.0])?;
    for (position, email) in contact.emails.iter().enumerate() {
        let address = email.to_lowercase();
        tx.prepare_cached(
            "INSERT INTO address_book_emails (contact_id, position, email, address, words)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![
            id.0,
            position,
            email,
            address,
            format!(" {} {address}", contact.name.to_lowercase()),
        ])?;
    }
    Ok(())
}

/// Whether a contact here, or one of those `account` syncs, says all that `contact` does and no more.
fn has_alike(tx: &Transaction, contact: &BookContact, account: Option<AccountId>) -> Result<bool> {
    let mut stmt = tx.prepare_cached(
        "SELECT card FROM address_book WHERE sorts = ?1 AND waiting != 2 AND (?2 IS NULL OR account_id = ?2)",
    )?;
    let same_name = params![folded(contact.called()), account.map(|account| account.0)];
    for card in stmt.query_map(same_name, |row| row.get::<_, String>(0))? {
        if vcard::read(&card?).as_ref() == Some(contact) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Lower case and without accents, for the search and the order of the list.
fn folded(text: &str) -> String {
    text.nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
}

/// A UUID (RFC 9562, version 4), which names a card everywhere.
pub fn random_name() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| Error::Key(error.to_string()))?;
    let random = u128::from_be_bytes(bytes) & !(0xf << 76) & !(0x3 << 62) | (0x4 << 76) | (0x2 << 62);
    let hex = format!("{random:032x}");
    Ok([&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-"))
}

#[cfg(test)]
mod tests {
    use engine::{Address, Identities, Identity, Protocol, Provider, SmtpServer, TlsMode};
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource as _, TestKey};

    const ACCOUNT: AccountId = AccountId(1);
    const BOOK: &str = "https://dav.example/book/";

    struct Book {
        store: Store,
        _dir: TempDir,
    }

    impl Book {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
            Self { store, _dir: dir }
        }

        fn syncing() -> Self {
            let mut book = Self::new();
            book.store
                .conn
                .execute_batch(
                    "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u')",
                )
                .unwrap();
            book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
            book
        }

        fn end_sync(&mut self) {
            self.store.set_contacts_server(ACCOUNT, None).unwrap();
            self.store.let_go_of_contacts().unwrap();
        }

        fn names(&self, search: &str) -> Vec<String> {
            let rows = self.store.book(search).unwrap();
            rows.into_iter().map(|row| row.name).collect()
        }

        fn only(&self) -> KeptContact {
            let rows = self.store.book("").unwrap();
            assert_eq!(rows.len(), 1, "{rows:?}");
            self.store.book_contact(rows[0].id).unwrap().unwrap()
        }

        fn edit(&mut self, change: impl FnOnce(&mut BookContact)) {
            let KeptContact { id, mut contact, .. } = self.only();
            let before = contact.clone();
            change(&mut contact);
            self.store.edit_book_contact(id, &before, &contact).unwrap();
        }

        fn serve(&mut self, href: &str, etag: &str, card: &str) {
            let card = ServedCard {
                href: href.to_owned(),
                etag: etag.to_owned(),
                card: card.to_owned(),
            };
            self.store.keep_served(ACCOUNT, BOOK, &[card]).unwrap();
        }

        fn export(&self, contact: Option<ContactId>) -> String {
            let mut file = String::new();
            let write = |card: &str| {
                file.push_str(card);
                Ok::<_, Error>(())
            };
            self.store.export_cards(contact, write).unwrap();
            file
        }

        fn waiting(&self) -> Vec<WaitingCard> {
            let url = self.store.contacts_server(ACCOUNT).unwrap().unwrap_or_default();
            let ids = self.store.waiting_contacts(ACCOUNT).unwrap();
            ids.into_iter()
                .map(|id| self.store.waiting_card(ACCOUNT, &url, id).unwrap().unwrap())
                .collect()
        }
    }

    fn contact(name: &str, emails: &[&str]) -> BookContact {
        BookContact {
            name: name.to_owned(),
            emails: emails.iter().map(ToString::to_string).collect(),
            ..BookContact::default()
        }
    }

    fn card(name: &str, phone: &str) -> String {
        format!(
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:{name}\r\nFN:{name}\r\nTEL:{phone}\r\nBDAY:1988\r\nEND:VCARD\r\n"
        )
    }

    #[test]
    fn a_contact_is_kept_changed_and_deleted() {
        let mut book = Book::new();
        let mut maya = contact("Maya Chen", &["Maya@northstar.example", "maya@home.example"]);
        maya.notes = "Prefers mornings".to_owned();
        let id = book.store.add_to_book(&maya).unwrap();
        let kept = |contact: &BookContact| KeptContact {
            id,
            account: None,
            contact: contact.clone(),
        };
        assert_eq!(book.only(), kept(&maya));
        assert_eq!(book.store.in_book("maya@NORTHSTAR.example").unwrap(), Some(id));

        let before = maya.clone();
        maya.emails.remove(0);
        maya.phone = "+1 555 0100".to_owned();
        book.store.edit_book_contact(id, &before, &maya).unwrap();
        assert_eq!(book.only(), kept(&maya));
        assert_eq!(book.store.in_book("maya@northstar.example").unwrap(), None);

        book.store.delete_book_contact(id).unwrap();
        assert!(book.names("").is_empty());
        assert_eq!(book.store.book_contact(id).unwrap(), None);
    }

    #[test]
    fn the_search_finds_every_word_in_any_field_without_accents() {
        let mut book = Book::new();
        let mut emile = contact("Émile Dvořák", &["e@studio.example"]);
        emile.phone = "+33 1 23-45".to_owned();
        emile.organisation = "Atelier Übersee".to_owned();
        emile.notes = "Bookbinder".to_owned();
        for contact in [
            emile,
            contact("Zoë", &[]),
            contact("adam", &["adam@studio.example"]),
        ] {
            book.store.add_to_book(&contact).unwrap();
        }
        assert_eq!(book.names(""), ["adam", "Émile Dvořák", "Zoë"]);
        for search in ["dvorak em", "ÉMILE", "ubersee", "binder", "studio 12345", "23-45"] {
            assert_eq!(book.names(search), ["Émile Dvořák"], "{search}");
        }
        assert_eq!(book.names("studio"), ["adam", "Émile Dvořák"]);
        assert!(book.names("emile adam").is_empty());
        assert!(book.names("%").is_empty());
    }

    #[test]
    fn contacts_come_before_people_only_known_from_mail() {
        let mut book = Book::new();
        let person = |email: &str| Address {
            name: Some("Sam Mail".to_owned()),
            email: email.to_owned(),
        };
        let now = std::time::SystemTime::now();
        for (id, email) in [
            ("1", "sam.often@mail.example"),
            ("2", "sam.often@mail.example"),
            ("3", "sam@b.example"),
        ] {
            book.store.record_sent(id, &[person(email)], now).unwrap();
        }
        let sams = contact("Sam Contact", &["sam@a.example", "Sam@b.example"]);
        book.store.add_to_book(&sams).unwrap();
        let suggested = |book: &Book, limit| {
            let found = book.store.suggest("sam", limit).unwrap();
            let named = |one: Address| format!("{} {}", one.name.unwrap_or_default(), one.email);
            found.into_iter().map(named).collect::<Vec<_>>()
        };
        let all = [
            "Sam Contact Sam@b.example",
            "Sam Contact sam@a.example",
            "Sam Mail sam.often@mail.example",
        ];
        assert_eq!(suggested(&book, 5), all);
        assert_eq!(suggested(&book, 1), all[..1]);

        book.store.forget_contact("sam@a.example").unwrap();
        assert!(!suggested(&book, 5).contains(&all[1].to_owned()));
        book.store
            .add_to_book(&contact("Sam Contact", &["sam@a.example"]))
            .unwrap();
        assert!(suggested(&book, 5).contains(&all[1].to_owned()));
    }

    #[test]
    fn cards_come_in_once_and_go_out_as_they_came() {
        let mut book = Book::new();
        let nameless = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Bea\r\nEND:VCARD\r\n";
        let group = "BEGIN:VCARD\r\nVERSION:4.0\r\nKIND:group\r\nFN:Choir\r\nEND:VCARD\r\n";
        let file = [&card("Ada", "1"), nameless, group].concat();
        let import = |added, updated, had, skipped| BookImport {
            added,
            updated,
            had,
            skipped,
        };
        assert_eq!(book.store.import_cards(&file).unwrap(), import(2, 0, 0, 1));
        assert_eq!(book.store.import_cards(&file).unwrap(), import(0, 0, 2, 1));
        assert_eq!(
            book.store.import_cards(&card("Ada", "2")).unwrap(),
            import(0, 1, 0, 0)
        );
        assert_eq!(book.names(""), ["Ada", "Bea"]);

        let ada = book.store.book("ada").unwrap()[0].id;
        assert_eq!(book.export(Some(ada)), card("Ada", "2"));
        let all = book.export(None);
        let mut copy = Book::new();
        assert_eq!(copy.store.import_cards(&all).unwrap(), import(2, 0, 0, 0));
        assert_eq!(copy.export(None), all);
    }

    #[test]
    fn an_import_that_stops_halfway_keeps_the_cards_before_and_goes_on_the_next_time() {
        let mut book = Book::new();
        let file = [card("Ada", "1"), card("Bea", "2"), card("Cleo", "3")].concat();
        book.store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER stop BEFORE UPDATE ON address_book WHEN NEW.name = 'Bea'
                 BEGIN SELECT raise(ABORT, 'stopped'); END",
            )
            .unwrap();
        assert!(book.store.import_cards(&file).is_err());
        assert_eq!(book.names(""), ["Ada"]);

        book.store.conn.execute_batch("DROP TRIGGER stop").unwrap();
        let import = book.store.import_cards(&file).unwrap();
        assert_eq!((import.added, import.had), (2, 1));
        assert_eq!(book.names(""), ["Ada", "Bea", "Cleo"]);
    }

    #[test]
    fn an_edit_here_and_one_on_the_server_are_both_kept() {
        let mut book = Book::syncing();
        book.serve("/a.vcf", "1", &card("Ada", "1"));
        assert_eq!(book.only().account, Some(ACCOUNT));
        assert!(book.waiting().is_empty());
        book.edit(|contact| contact.notes = "Mine".to_owned());
        assert_eq!(book.waiting()[0].etag.as_deref(), Some("1"));

        book.serve("/a.vcf", "2", &card("Ada", "2").replace("1988", "1989"));
        let ada = book.only().contact;
        assert_eq!((ada.notes.as_str(), ada.phone.as_str()), ("Mine", "2"));
        let waiting = book.waiting().remove(0);
        assert_eq!(waiting.etag.as_deref(), Some("2"));
        assert!(waiting.card.contains("BDAY:1989"), "{}", waiting.card);

        // Changed once more while the server took it.
        book.edit(|contact| contact.organisation = "Later".to_owned());
        book.store.card_sent(waiting.id, &waiting.card).unwrap();
        book.serve("/a.vcf", "3", &waiting.card);
        let ada = book.only().contact;
        assert_eq!((ada.notes.as_str(), ada.organisation.as_str()), ("Mine", "Later"));
        let waiting = book.waiting().remove(0);
        book.store.card_sent(waiting.id, &waiting.card).unwrap();
        book.serve("/a.vcf", "4", &waiting.card);
        assert!(book.waiting().is_empty());
    }

    #[test]
    fn what_the_server_deleted_goes_unless_it_was_edited_here() {
        let mut book = Book::syncing();
        for name in ["Ada", "Bea", "Cy"] {
            book.serve(&format!("/{name}.vcf"), "1", &card(name, "1"));
        }
        let ids: Vec<_> = book.store.book("").unwrap().iter().map(|row| row.id).collect();
        let before = book.store.book_contact(ids[1]).unwrap().unwrap().contact;
        let mut bea = before.clone();
        bea.phone = "2".to_owned();
        book.store.edit_book_contact(ids[1], &before, &bea).unwrap();
        book.store.delete_book_contact(ids[2]).unwrap();
        assert_eq!(book.names(""), ["Ada", "Bea"]);
        assert!(book.waiting()[0].deleted, "deletions are sent first");

        // Deleted here, changed there: it stays deleted.
        book.serve("/Cy.vcf", "2", &card("Cy", "2"));
        assert_eq!(book.waiting()[0].etag.as_deref(), Some("2"));
        assert_eq!(book.names(""), ["Ada", "Bea"]);

        let gone = ["Ada", "Bea", "Cy"].map(|name| format!("/{name}.vcf"));
        book.store.drop_served(ACCOUNT, BOOK, &gone).unwrap();
        assert_eq!(book.names(""), ["Bea"]);
        let waiting = book.waiting();
        assert_eq!((waiting.len(), waiting[0].href.as_deref()), (1, None));
    }

    #[test]
    fn a_card_that_says_nothing_is_passed_over_until_it_changes() {
        let mut book = Book::syncing();
        let group = card("Friends", "1").replace("BDAY:1988", "KIND:group");
        let versions = |book: &Book| {
            let mut versions = book.store.served_versions(ACCOUNT).unwrap();
            versions.sort();
            versions
        };
        let at = |href: &str, etag: &str| (href.to_owned(), Some(etag.to_owned()));
        book.serve("/a.vcf", "1", &card("Ada", "1"));
        book.serve("/a.vcf", "2", &group);
        book.serve("/b.vcf", "1", &group);
        assert_eq!(book.names(""), ["Ada"]);
        assert_eq!(versions(&book), [at("/a.vcf", "2"), at("/b.vcf", "1")]);

        book.serve("/a.vcf", "3", &card("Ada", "1"));
        assert_eq!(versions(&book), [at("/a.vcf", "3"), at("/b.vcf", "1")]);
        book.store
            .drop_served(ACCOUNT, BOOK, &["/b.vcf".to_owned()])
            .unwrap();
        assert_eq!(versions(&book), [at("/a.vcf", "3")]);

        book.store.pass_over_card(ACCOUNT, BOOK, "/b.vcf", "2").unwrap();
        book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
        assert_eq!(versions(&book), [at("/a.vcf", "3"), at("/b.vcf", "2")]);
        book.end_sync();
        book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
        assert!(
            versions(&book).is_empty(),
            "a sync that starts again looks at all"
        );
    }

    #[test]
    fn contacts_stay_when_their_sync_ends_and_are_the_same_when_it_starts_again() {
        let mut book = Book::syncing();
        book.serve("/a.vcf", "1", &card("Ada", "1"));
        book.end_sync();
        book.serve("/b.vcf", "1", &card("Too late", "1"));
        assert_eq!(book.only().account, None);
        book.edit(|contact| contact.notes = "While apart".to_owned());
        assert!(book.waiting().is_empty());

        book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
        book.serve("/a.vcf", "2", &card("Ada", "2"));
        let ada = book.only();
        assert_eq!(ada.account, Some(ACCOUNT));
        assert_eq!(
            (ada.contact.notes.as_str(), ada.contact.phone.as_str()),
            ("While apart", "2")
        );
        assert_eq!(book.waiting().len(), 1);
    }

    #[test]
    fn contacts_whose_sync_ended_can_be_changed_before_they_are_let_go() {
        for starts_again in [false, true] {
            let mut book = Book::syncing();
            for name in ["Ada", "Bea"] {
                book.serve(&format!("/{name}.vcf"), "1", &card(name, "1"));
            }
            let cy = book.store.add_to_book(&contact("Cy", &[])).unwrap();
            let sent = book.waiting().remove(0).card;
            book.store.set_contacts_server(ACCOUNT, None).unwrap();
            assert!(!book.store.sending_card(cy, "/cy.vcf", &sent).unwrap());
            book.store.delete_book_contact(cy).unwrap();
            let bea = book.store.book("bea").unwrap()[0].id;
            book.store.delete_book_contact(bea).unwrap();
            assert_eq!(book.only().account, None);
            book.edit(|contact| contact.notes = "While apart".to_owned());

            if starts_again {
                book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
            }
            book.store.let_go_of_contacts().unwrap();
            assert!(book.waiting().is_empty());
            let rows = "SELECT count(*), count(account_id) FROM address_book";
            let count = |row: &Row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?));
            assert_eq!(book.store.conn.query_row(rows, [], count).unwrap(), (1, 0));

            book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
            book.serve("/Ada.vcf", "2", &card("Ada", "2"));
            let ada = book.only().contact;
            assert_eq!((ada.notes.as_str(), ada.phone.as_str()), ("While apart", "2"));
        }
    }

    #[test]
    fn ending_a_sync_writes_no_card() {
        let mut book = Book::syncing();
        book.serve("/a.vcf", "1", &card("Ada", "1"));
        book.store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER card_written BEFORE UPDATE ON address_book
                 BEGIN SELECT raise(ABORT, 'a card was written'); END",
            )
            .unwrap();
        book.store.set_contacts_server(ACCOUNT, None).unwrap();
        assert_eq!(book.only().account, None);
    }

    #[test]
    fn a_sync_with_the_server_before_changes_nothing() {
        let mut book = Book::syncing();
        book.serve("/a.vcf", "1", &card("Ada", "1"));
        let next = "https://next.example/book/";
        book.store.set_contacts_server(ACCOUNT, Some(next)).unwrap();
        book.serve("/a.vcf", "2", &card("Ada", "2"));
        let ada = book.only();
        assert_eq!((ada.account, ada.contact.phone.as_str()), (None, "1"));

        let served = ServedCard {
            href: "/a.vcf".to_owned(),
            etag: "1".to_owned(),
            card: card("Ada", "1"),
        };
        book.store.keep_served(ACCOUNT, next, &[served]).unwrap();
        book.store
            .drop_served(ACCOUNT, BOOK, &["/a.vcf".to_owned()])
            .unwrap();
        assert_eq!(book.only().account, Some(ACCOUNT));
    }

    #[test]
    fn edits_of_an_imported_contact_outlast_the_first_sync() {
        for edited in [true, false] {
            let mut book = Book::syncing();
            book.end_sync();
            book.store.import_cards(&card("Ada", "1")).unwrap();
            if edited {
                book.edit(|contact| contact.notes = "Mine".to_owned());
            }
            book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
            book.serve("/a.vcf", "1", &card("Ada", "2"));
            let ada = book.only().contact;
            let notes = if edited { "Mine" } else { "" };
            assert_eq!((ada.notes.as_str(), ada.phone.as_str()), (notes, "2"));
            assert_eq!(book.waiting().len(), usize::from(edited));
        }
    }

    #[test]
    fn a_file_imported_before_the_first_sync_adds_to_the_servers_card() {
        let mut book = Book::syncing();
        let with = |line: &str| card("Ada", "1").replace("END:", &format!("{line}\r\nEND:"));
        book.store
            .import_cards(&with("EMAIL:new@a.example").replace("TEL:1", "TEL:2"))
            .unwrap();
        book.serve(
            "/a.vcf",
            "1",
            &with("EMAIL:old@a.example\r\nNOTE:Theirs\r\nX-THEIRS:1"),
        );
        let ada = book.only().contact;
        assert_eq!((ada.phone.as_str(), ada.notes.as_str()), ("2", "Theirs"));
        assert_eq!(ada.emails, ["old@a.example", "new@a.example"]);
        let waiting = book.waiting().remove(0);
        assert_eq!(waiting.etag.as_deref(), Some("1"));
        assert!(waiting.card.contains("X-THEIRS:1"), "{}", waiting.card);
    }

    #[test]
    fn contacts_kept_here_are_given_to_the_server_once_it_starts_to_sync() {
        let mut book = Book::syncing();
        book.end_sync();
        let file = ["Ada", "Bea", "Cy"].map(|name| card(name, "1")).concat();
        book.store.import_cards(&file).unwrap();
        book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
        book.serve("/a.vcf", "1", &card("Ada", "1"));
        // Bea under a UID of the server's own.
        book.serve("/b.vcf", "1", &card("Bea", "1").replace("UID:Bea", "UID:other"));
        book.store
            .give_kept_here(ACCOUNT, "https://before.example/book/")
            .unwrap();
        assert!(book.waiting().is_empty());

        book.store.give_kept_here(ACCOUNT, BOOK).unwrap();
        let waiting = book.waiting();
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        assert_eq!((&waiting[0].href, &waiting[0].card), (&None, &card("Cy", "1")));

        book.store
            .sending_card(waiting[0].id, "/c.vcf", &waiting[0].card)
            .unwrap();
        book.store.card_refused(waiting[0].id).unwrap();
        book.store.give_kept_here(ACCOUNT, BOOK).unwrap();
        assert!(
            book.waiting().is_empty(),
            "a refused one isn't sent at every sync"
        );
    }

    #[test]
    fn contacts_stay_when_their_account_is_removed() {
        let mut book = Book::syncing();
        for name in ["Ada", "Bea"] {
            book.serve(&format!("/{name}.vcf"), "1", &card(name, "1"));
        }
        book.store.add_to_book(&contact("Cy", &["cy@c.example"])).unwrap();
        let bea = book.store.book("bea").unwrap()[0].id;
        book.store.delete_book_contact(bea).unwrap();
        book.store.remove_account(ACCOUNT).unwrap();
        assert_eq!(book.names(""), ["Ada", "Cy"]);
        for row in book.store.book("").unwrap() {
            assert_eq!(book.store.book_contact(row.id).unwrap().unwrap().account, None);
        }
    }

    #[test]
    fn a_contact_that_no_longer_waits_is_not_sent() {
        let mut book = Book::syncing();
        let id = book.store.add_to_book(&contact("Ada", &[])).unwrap();
        let elsewhere = book.store.waiting_card(ACCOUNT, "https://other.example/", id);
        assert_eq!(elsewhere.unwrap(), None);
        let waiting = book.waiting().remove(0);
        book.store.delete_book_contact(id).unwrap();
        assert!(!book.store.sending_card(id, "/new.vcf", &waiting.card).unwrap());

        let id = book.store.add_to_book(&contact("Bea", &[])).unwrap();
        book.end_sync();
        assert!(!book.store.sending_card(id, "/new.vcf", &waiting.card).unwrap());
    }

    #[test]
    fn contacts_sync_ends_when_the_account_signs_in_as_another() {
        let account = |change: &dyn Fn(&mut Account)| {
            let mut account = Account {
                id: ACCOUNT,
                name: None,
                protocol: Protocol::Pop3 {
                    delete_after_days: None,
                },
                host: "Mail.example".to_owned(),
                port: 995,
                tls: TlsMode::Implicit,
                username: "me".to_owned(),
                smtp: SmtpServer::named_like("mail.example", "me"),
                identities: Identities::new(Identity {
                    name: None,
                    email: "me@mail.example".to_owned(),
                    reply_to: None,
                    signature: String::new(),
                }),
                oauth: None,
            };
            change(&mut account);
            account
        };
        for (how, next, ends) in [
            ("a new port", account(&|next| next.port = 1995), false),
            (
                "the same host",
                account(&|next| next.host.make_ascii_lowercase()),
                false,
            ),
            (
                "another host",
                account(&|next| next.host = "new.example".to_owned()),
                true,
            ),
            (
                "another user",
                account(&|next| next.username = "Me".to_owned()),
                true,
            ),
            (
                "OAuth",
                account(&|next| next.oauth = Some(Provider::Google)),
                true,
            ),
        ] {
            let mut book = Book::new();
            book.store.save_account(&account(&|_| ())).unwrap();
            book.store.set_contacts_server(ACCOUNT, Some(BOOK)).unwrap();
            book.serve("/a.vcf", "1", &card("Ada", "1"));
            book.edit(|contact| contact.phone = "2".to_owned());
            book.store.save_account(&next).unwrap();
            book.store.let_go_of_contacts().unwrap();
            let server = book.store.contacts_server(ACCOUNT).unwrap();
            assert_eq!(server.as_deref(), (!ends).then_some(BOOK), "{how}");
            assert_eq!(book.waiting().len(), usize::from(!ends), "{how}");
            assert_eq!(book.only().contact.phone, "2", "{how}");
        }
    }

    #[test]
    fn a_card_is_looked_up_without_reading_the_whole_book() {
        let book = Book::new();
        for (sql, params) in [(SAME_CARD, 1), (HAD_CARD, 3)] {
            let plan = crate::query_plan(&book.store, sql, vec!["1"; params]).join("\n");
            assert!(
                !plan.contains("SCAN") && plan.contains("address_book_uid"),
                "{plan}"
            );
        }
    }

    #[test]
    fn a_new_contact_whose_answer_was_lost_is_not_made_twice() {
        let mut book = Book::syncing();
        let id = book
            .store
            .add_to_book(&contact("Ada", &["ada@a.example"]))
            .unwrap();
        let waiting = book.waiting().remove(0);
        assert_eq!(waiting.href, None);
        book.store.sending_card(id, "/new.vcf", &waiting.card).unwrap();
        book.edit(|contact| contact.phone = "7".to_owned());
        book.serve("/new.vcf", "1", &waiting.card.replace("Ada", "Ada L"));
        let ada = book.only();
        assert_eq!(
            (ada.id, ada.contact.name.as_str(), ada.contact.phone.as_str()),
            (id, "Ada L", "7")
        );
    }

    #[test]
    fn a_refused_edit_gives_the_servers_card_back() {
        let mut book = Book::syncing();
        book.serve("/a.vcf", "1", &card("Ada", "1"));
        book.edit(|contact| contact.phone = "2".to_owned());
        let id = book.only().id;
        book.store.card_refused(id).unwrap();
        assert_eq!(book.only().contact.phone, "1");
        assert!(book.waiting().is_empty());

        book.store.delete_book_contact(id).unwrap();
        book.store.card_refused(id).unwrap();
        assert_eq!(book.names(""), ["Ada"]);

        let bea = contact("Bea", &[]);
        let new = book.store.add_to_book(&bea).unwrap();
        let sent = book.waiting().remove(0).card;
        book.store.sending_card(new, "/new.vcf", &sent).unwrap();
        let changed = contact("Bea", &["bea@b.example"]);
        book.store.edit_book_contact(new, &bea, &changed).unwrap();
        book.store.card_refused(new).unwrap();
        let kept = book.store.book_contact(new).unwrap().unwrap();
        assert_eq!((kept.account, kept.contact), (None, changed));
        assert_eq!(book.store.served_versions(ACCOUNT).unwrap().len(), 1);
    }
}
