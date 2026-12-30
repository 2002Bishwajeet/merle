//! The people whose OpenPGP key or S/MIME certificate is kept, one entry an address, as Settings lists
//! them.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::SystemTime;

use mail_smime::Certificate;
use mail_store::Store;

use crate::openpgp::{self, ContactKey};
use crate::reasons::said;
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

/// Everyone with a key or a certificate: those who sent a new key first, then who wrote last. Reads and
/// checks each key and certificate, and one is kept for every sender that offers it: call it off the UI
/// thread.
pub fn correspondents(store: &mut Store) -> Result<Vec<Correspondent>, String> {
    let now = SystemTime::now();
    let (openpgp, smime) = encrypts_with(store)?;
    let mut kept: BTreeMap<String, Correspondent> = BTreeMap::new();
    for key in openpgp::contact_keys(store)? {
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
        if let Some(contact) = store.contact(&person.email).map_err(said)? {
            person.name = contact.name;
            person.wrote_at = contact.wrote_at;
        }
    }
    listed.sort_by_key(|person| (!person.sent_new_key(), Reverse(person.wrote_at)));
    Ok(listed)
}

/// What is kept to encrypt to `email` and check their mail with, if anything is. Reads and checks it: call
/// it off the UI thread.
pub(crate) fn of(store: &Store, email: &str) -> Option<Correspondent> {
    let kept = store.public_key(email).ok().flatten();
    let certificate = store.smime_certificate(email).ok().flatten();
    let person = Correspondent {
        key: kept.and_then(|kept| openpgp::read_contact_key(email.to_owned(), kept, SystemTime::now())),
        certificate: certificate.and_then(|der| Certificate::from_der(&der).ok()),
        ..Correspondent::new(email.to_owned())
    };
    (person.key.is_some() || person.certificate.is_some()).then_some(person)
}

/// Whether an address of the user's encrypts its mail with OpenPGP, and whether one does with S/MIME.
fn encrypts_with(store: &mut Store) -> Result<(bool, bool), String> {
    let (mut openpgp, mut smime) = (false, false);
    for account in store.accounts().map_err(said)? {
        for identity in account.identities.all() {
            let status = openpgp::key_status(store, &identity.email, &[]);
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use engine::{Acceptance, Envelope, Flags, MailboxRole, MessageSummary, Uid};
    use mail_pgp::generate_key;
    use mail_pgp::testing::TestKey;
    use mail_smime::testing::{Ca, pkcs12};
    use mail_store::Key;

    use super::*;
    use crate::openpgp::Keys;

    #[test]
    fn new_keys_come_first_then_who_wrote_last() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        let account = store.accounts().unwrap()[0].id;
        let mailboxes = store.mailboxes(account).unwrap();
        let (inbox, _) = mailboxes
            .iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap();
        let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
        let wrote = [("both", 100), ("late", 300), ("changed", 50)];
        let mail: Vec<_> = wrote
            .iter()
            .zip(9_000..)
            .map(|(&(who, secs), uid)| MessageSummary {
                uid: Uid::new(uid).unwrap(),
                flags: Flags::default(),
                envelope: Envelope {
                    from: vec![engine::Address {
                        name: Some(who.to_uppercase()),
                        email: format!("{who}@example.org"),
                    }],
                    date: Some(at(secs)),
                    ..Envelope::default()
                },
                modseq: None,
            })
            .collect();
        store.add_messages(*inbox, &mail).unwrap();
        let answered = engine::Address {
            name: None,
            email: "both@example.org".to_owned(),
        };
        store.record_sent("answer", &[answered], at(400)).unwrap();
        for who in ["both", "late", "changed", "silent"] {
            let email = format!("{who}@example.org");
            let key = TestKey::new(&[&email]).public_key().to_bytes().unwrap();
            store.collect_autocrypt_key(&email, &key, at(10)).unwrap();
        }
        let changed = store.public_key("changed@example.org").unwrap().unwrap().key;
        store
            .set_acceptance("changed@example.org", &changed, Acceptance::Accepted)
            .unwrap();
        let new = TestKey::new(&["changed@example.org"]).public_key();
        store
            .collect_autocrypt_key("changed@example.org", &new.to_bytes().unwrap(), at(20))
            .unwrap();
        let ca = Ca::new("Test CA");
        for who in ["both", "certified"] {
            let email = format!("{who}@example.org");
            smime::keep(&mut store, &email, ca.issue(&email).certificate()).unwrap();
        }

        let listed: Vec<_> = correspondents(&mut store)
            .unwrap()
            .into_iter()
            .map(|person| {
                (
                    person.called().to_owned(),
                    person.sent_new_key(),
                    person.key.is_some(),
                    person.certificate.is_some(),
                )
            })
            .collect();
        let person = |called: &str, new, key, certificate| (called.to_owned(), new, key, certificate);
        assert_eq!(
            listed,
            [
                person("CHANGED", true, true, false),
                person("LATE", false, true, false),
                person("BOTH", false, true, true),
                person("certified@example.org", false, false, true),
                person("silent@example.org", false, true, false),
            ]
        );
    }

    #[test]
    fn mail_encrypts_only_to_those_with_what_the_users_own_addresses_encrypt_with() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        let mine = store.accounts().unwrap()[0]
            .identities
            .default_identity()
            .address();
        let ca = Ca::new("Test CA");
        for who in ["both", "certified"] {
            let email = format!("{who}@example.org");
            smime::keep(&mut store, &email, ca.issue(&email).certificate()).unwrap();
        }
        for who in ["both", "keyed"] {
            let email = format!("{who}@example.org");
            let key = TestKey::new(&[&email]).public_key().to_bytes().unwrap();
            store.collect_autocrypt_key(&email, &key, UNIX_EPOCH).unwrap();
        }
        let encrypts_to = |store: &mut Store| -> Vec<String> {
            let mut listed = correspondents(store).unwrap();
            listed.retain(|person| person.encrypts);
            listed.into_iter().map(|person| person.email).collect()
        };

        assert!(encrypts_to(&mut store).is_empty());
        smime::import_pkcs12(&mut store, &pkcs12(&ca.issue(&mine.email), "pw"), "pw").unwrap();
        assert_eq!(
            encrypts_to(&mut store),
            ["both@example.org", "certified@example.org"]
        );
        generate_key(&mine, &mut Keys(&mut store)).unwrap();
        assert_eq!(encrypts_to(&mut store), ["both@example.org", "keyed@example.org"]);
    }
}
