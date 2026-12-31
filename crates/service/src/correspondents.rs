//! The people whose OpenPGP key or S/MIME certificate is kept, one entry an address, as Settings lists
//! them.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::SystemTime;

use mail_smime::Certificate;
use mail_store::Store;

use crate::keyring::{ContactKey, contact_keys, read_contact_key};
use crate::openpgp::key_status;
use crate::smime;

pub struct Correspondent {
    pub email: String,
    pub name: Option<String>,
    /// The date of the last mail from them, if they ever wrote.
    pub wrote_at: Option<SystemTime>,
    pub key: Option<ContactKey>,
    pub certificate: Option<Certificate>,
    /// Whether mail to them could be encrypted, from an address of the user's, when they were read from
    /// the store.
    pub encrypts: bool,
}

impl Correspondent {
    fn new(email: String) -> Self {
        Self {
            email,
            name: None,
            wrote_at: None,
            key: None,
            certificate: None,
            encrypts: false,
        }
    }

    /// Their name, or else their address.
    pub fn called(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.email)
    }

    /// Whether their mail offered another key than the one the user decided on.
    pub fn sent_new_key(&self) -> bool {
        self.key.as_ref().is_some_and(|key| key.pending.is_some())
    }

    /// Whether their name or address holds `typed`, which is in lower case.
    pub fn matches(&self, typed: &str) -> bool {
        let name = self.name.as_ref();
        self.email.contains(typed) || name.is_some_and(|name| name.to_lowercase().contains(typed))
    }
}

/// The keys and certificates Settings lists, beside the user's own keys.
pub struct KeptKeys {
    /// The user's own certificates.
    pub own: Vec<Certificate>,
    pub others: Vec<Correspondent>,
}

/// Every certificate and key kept now. Call it off the UI thread, as [`correspondents`].
pub fn kept_keys(store: &mut Store) -> mail_store::Result<KeptKeys> {
    Ok(KeptKeys {
        own: smime::own_certificates(store)?,
        others: correspondents(store)?,
    })
}

/// Everyone with a key or a certificate: those who sent a new key first, then who wrote last. Reads and
/// checks each key and certificate, and one is kept for every sender that offers it: call it off the UI
/// thread.
pub fn correspondents(store: &mut Store) -> mail_store::Result<Vec<Correspondent>> {
    let now = SystemTime::now();
    let (openpgp, smime) = encrypts_with(store)?;
    let mut kept: BTreeMap<String, Correspondent> = BTreeMap::new();
    for key in contact_keys(store)? {
        let person = entry(&mut kept, &key.email);
        person.encrypts = openpgp && key.encrypts;
        person.key = Some(key);
    }
    for (email, certificate) in smime::certificates(store)? {
        let person = entry(&mut kept, &email);
        person.encrypts |= smime && certificate.encrypts() && certificate.valid_at(now);
        person.certificate = Some(certificate);
    }
    let mut listed: Vec<_> = kept.into_values().collect();
    for person in &mut listed {
        if let Some(contact) = store.contact(&person.email)? {
            person.name = contact.name;
            person.wrote_at = contact.wrote_at;
        }
    }
    listed.sort_by_key(|person| (!person.sent_new_key(), Reverse(person.wrote_at)));
    Ok(listed)
}

/// What is kept to encrypt to `email` and check their mail with, if anything is. Reads and checks it: call
/// it off the UI thread.
pub fn of(store: &Store, email: &str) -> Option<Correspondent> {
    let kept = store.public_key(email).ok().flatten();
    let certificate = store.smime_certificate(email).ok().flatten();
    let person = Correspondent {
        key: kept.and_then(|kept| read_contact_key(email.to_owned(), kept, SystemTime::now())),
        certificate: certificate.and_then(|der| Certificate::from_der(&der).ok()),
        ..Correspondent::new(email.to_owned())
    };
    (person.key.is_some() || person.certificate.is_some()).then_some(person)
}

/// Whether an address of the user's encrypts its mail with OpenPGP, and whether one does with S/MIME.
fn encrypts_with(store: &mut Store) -> mail_store::Result<(bool, bool)> {
    let (mut openpgp, mut smime) = (false, false);
    for account in store.accounts()? {
        for identity in account.identities.all() {
            let status = key_status(store, &identity.email, &[]);
            openpgp |= status.encrypts && !status.smime;
            smime |= status.encrypts && status.smime;
        }
    }
    Ok((openpgp, smime))
}

fn entry<'k>(kept: &'k mut BTreeMap<String, Correspondent>, email: &str) -> &'k mut Correspondent {
    kept.entry(email.to_owned())
        .or_insert_with(|| Correspondent::new(email.to_owned()))
}
