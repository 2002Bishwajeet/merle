//! The OpenPGP keys kept for other people. [`MailStore::decide_key`] marks one as checked or not used.

use std::time::SystemTime;

use engine::{Acceptance, Address};
use mail_pgp::{Fingerprint, PublicKey};
use mail_service::correspondents::{Correspondent, correspondents, of};
use mail_service::keyring::{self, ContactKey, holds_secret_key, read_public_key};
use mail_service::openpgp::{contact_key, origin_name};
use mail_store::Store;

use crate::filing::cannot;
use crate::protection::groups;
use crate::{LARGEST_PAGE, MailError, MailStore, Person};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TheirKeyState {
    /// Their mail offers another key than the one in use, and nobody compared it yet.
    SentNew,
    Checked,
    NotChecked,
    /// The user chose not to use it.
    NotUsed,
}

/// Someone whose key is kept, as a list shows them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TheirKeyRow {
    pub person: Person,
    pub state: TheirKeyState,
    /// The state in words: "Sent a new key".
    pub words: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TheirKey {
    pub row: TheirKeyRow,
    /// What to know and to do about it.
    pub advice: String,
    pub in_use: KeyToCompare,
    /// The one their mail offers since, for [`MailStore::decide_new_key`].
    pub new_key: Option<KeyToCompare>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyToCompare {
    /// The whole fingerprint, which the calls that decide on the key take back.
    pub fingerprint: String,
    /// The fingerprint in fours, to read out loud.
    pub groups: Vec<String>,
    /// Where it came from: "Autocrypt", "imported".
    pub origin: String,
    /// When the latest mail that offered it was sent.
    pub offered: Option<SystemTime>,
    pub checked: Option<SystemTime>,
}

/// A public key someone handed over, before any of it is kept. Whoever made it can have put any address in it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyToImport {
    pub fingerprint: String,
    /// The fingerprint in fours, to compare.
    pub groups: Vec<String>,
    pub addresses: Vec<NamedAddress>,
}

/// An address that a key to import names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NamedAddress {
    pub email: String,
    /// The different key it has already, which an import for this address replaces.
    pub other: Option<OtherKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OtherKey {
    pub fingerprint: String,
    pub state: TheirKeyState,
    /// "Has another key, which you checked."
    pub words: String,
}

#[uniffi::export]
impl MailStore {
    /// The addresses of those whose key is kept and whose name or address holds `search`: who sent a new key first,
    /// then who wrote last. [`MailStore::their_key_rows`] shows them, a page at a time.
    pub fn their_keys(&self, search: &str) -> Result<Vec<String>, MailError> {
        // A connection of its own, as every key is read.
        let mut store = Store::open(&self.place.0, &self.place.1)?;
        let search = search.trim().to_lowercase();
        let found = correspondents(&mut store)?.into_iter();
        let found = found.filter(|person| person.key.is_some() && person.matches(&search));
        Ok(found.map(|person| person.email).collect())
    }

    /// The rows of `emails`, in the order given and at most 200 of them. One whose key is gone is left out.
    pub fn their_key_rows(&self, emails: Vec<String>) -> Result<Vec<TheirKeyRow>, MailError> {
        // A connection of its own, as every key is checked.
        let store = Store::open(&self.place.0, &self.place.1)?;
        let page = usize::try_from(LARGEST_PAGE).unwrap_or(usize::MAX);
        let mut rows = Vec::new();
        for email in emails.into_iter().take(page) {
            if let Some((person, key)) = kept(&store, &email)? {
                rows.push(row(&person, &key));
            }
        }
        Ok(rows)
    }

    /// The key kept for `email`, and the one to compare with it if their mail offers another.
    pub fn their_key(&self, email: &str) -> Result<TheirKey, MailError> {
        let store = self.lock();
        let (person, key) = kept(&store, email)?.ok_or_else(|| none_kept(email))?;
        let (offered, new_offered) = store.keys_offered_at(email)?;
        let compared = |fingerprint: Fingerprint, origin: &str, offered, checked| KeyToCompare {
            groups: groups(&fingerprint.0),
            fingerprint: fingerprint.0,
            origin: origin.to_owned(),
            offered,
            checked,
        };
        let new = key.pending.clone();
        Ok(TheirKey {
            row: row(&person, &key),
            advice: advice(&person, &key),
            new_key: new
                .map(|new| compared(new, origin_name(engine::KeyOrigin::Autocrypt), new_offered, None)),
            in_use: compared(key.fingerprint, origin_name(key.origin), offered, key.checked_at),
        })
    }

    /// Uses the new key of `email` whose `fingerprint` they compared, as checked, or drops it and keeps the old one.
    /// Refused with [`MailError::KeyChanged`] when their mail has offered another since.
    pub fn decide_new_key(&self, email: &str, fingerprint: String, use_it: bool) -> Result<(), MailError> {
        let shown = Fingerprint(fingerprint);
        Ok(keyring::decide_pending_key(
            &mut self.lock(),
            email,
            &shown,
            use_it,
        )?)
    }

    /// The key kept for `email`, armored.
    pub fn their_public_key(&self, email: &str) -> Result<String, MailError> {
        Ok(keyring::armored_contact_key(&self.lock(), email)?)
    }

    /// Forgets the key of `email`; when their mail offers one again, that one is used without being checked. Refused
    /// while a new key waits, which would come in so.
    pub fn remove_their_key(&self, email: &str) -> Result<(), MailError> {
        let mut store = self.lock();
        let kept = store.public_key(email)?.ok_or_else(|| none_kept(email))?;
        if kept.pending.is_some() {
            return Err(cannot(
                "They sent a new key. Compare it first, then you can remove it.",
            ));
        }
        Ok(store.remove_public_key(email)?)
    }

    /// What the armored public key says of itself, to ask which of its addresses to keep it for. Keeps nothing.
    pub fn their_key_to_import(&self, armored: &str) -> Result<KeyToImport, MailError> {
        let key = to_import(armored)?;
        let fingerprint = key.fingerprint();
        let store = self.lock();
        let mut emails = key.emails();
        emails.sort();
        emails.dedup();
        let named = emails.into_iter().map(|email| {
            let kept = contact_key(&store, &email).filter(|kept| kept.key.fingerprint() != fingerprint);
            NamedAddress {
                other: kept.map(|kept| other_key(kept.key.fingerprint(), kept.acceptance)),
                email,
            }
        });
        Ok(KeyToImport {
            addresses: named.collect(),
            groups: groups(&fingerprint.0),
            fingerprint: fingerprint.0,
        })
    }

    /// Keeps the armored public key, as checked, for those of its addresses the person confirmed, in place of any
    /// other key of theirs, and says for whom. Its other addresses get nothing.
    pub fn import_their_key(&self, armored: &str, confirmed: Vec<String>) -> Result<String, MailError> {
        let key = to_import(armored)?;
        if confirmed.is_empty() {
            return Err(cannot("Choose whose key it is."));
        }
        if let Some(email) = confirmed.iter().find(|email| !key.has_email(email)) {
            return Err(cannot(&format!("The key doesn't name {email}.")));
        }
        let bytes = key.to_bytes().map_err(keyring::Error::from)?;
        let mut store = self.lock();
        let told = format!("Imported the key for {}.", confirmed.join(", "));
        for email in confirmed {
            store.import_public_key(&email, &bytes)?;
        }
        Ok(told)
    }
}

fn to_import(armored: &str) -> Result<PublicKey, MailError> {
    if holds_secret_key(armored) {
        return Err(cannot("That is a secret key. Import it with your own keys."));
    }
    Ok(read_public_key(armored)?)
}

fn other_key(Fingerprint(fingerprint): Fingerprint, acceptance: Acceptance) -> OtherKey {
    let (state, words) = match acceptance {
        Acceptance::Verified => (TheirKeyState::Checked, "Has another key, which you checked."),
        Acceptance::Accepted => (
            TheirKeyState::NotChecked,
            "Has another key, which you use without having checked it.",
        ),
        Acceptance::Undecided => (
            TheirKeyState::NotChecked,
            "Has another key, which you haven't checked.",
        ),
        Acceptance::Rejected => (TheirKeyState::NotUsed, "Has another key, which you don't use."),
    };
    OtherKey {
        fingerprint,
        state,
        words: words.to_owned(),
    }
}

fn none_kept(email: &str) -> MailError {
    keyring::Error::NoneKept(email.to_owned()).into()
}

/// Whoever has the address `email` and the key kept for them.
fn kept(store: &Store, email: &str) -> Result<Option<(Correspondent, ContactKey)>, MailError> {
    let Some(mut person) = of(store, email) else {
        return Ok(None);
    };
    person.name = store.contact(email)?.and_then(|contact| contact.name);
    Ok(person.key.take().map(|key| (person, key)))
}

fn row(person: &Correspondent, key: &ContactKey) -> TheirKeyRow {
    let (state, words) = match key.acceptance {
        _ if key.pending.is_some() => (TheirKeyState::SentNew, "Sent a new key"),
        Acceptance::Verified => (TheirKeyState::Checked, "Checked"),
        Acceptance::Accepted | Acceptance::Undecided => (TheirKeyState::NotChecked, "Not checked"),
        Acceptance::Rejected => (TheirKeyState::NotUsed, "Not used"),
    };
    let address = Address {
        name: person.name.clone(),
        email: person.email.clone(),
    };
    TheirKeyRow {
        person: Person::of(Some(&address)),
        state,
        words: words.to_owned(),
    }
}

fn advice(person: &Correspondent, key: &ContactKey) -> String {
    let name = person.called();
    if key.pending.is_some() {
        return format!("Compare them with {name} on the phone or in person. Never by mail.");
    }
    let used = key.acceptance.encrypts(key.origin);
    let said = match key.acceptance {
        Acceptance::Verified => "Checked, or imported by you.".to_owned(),
        Acceptance::Rejected => {
            return "You chose not to use this key, so Merle doesn't encrypt to it.".to_owned();
        }
        _ if !used => format!(
            "Merle found this key online and doesn't use it yet. Compare it with {name} on the phone or in person. \
             Never by mail."
        ),
        _ => format!("Compare it with {name} on the phone or in person. Never by mail."),
    };
    match key.encrypts || !used {
        true => said,
        false => format!(
            "{said} Mail can't be encrypted to it now: it has expired, was revoked, or isn't made for that."
        ),
    }
}
