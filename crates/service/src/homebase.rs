//! Mail accounts that a Homebase identity sets up: what the identity gives, and what is kept to go back for
//! a new key and to take back the app password.

use std::sync::Arc;

use engine::autoconfig::{Found, Net, lookup};
use engine::oauth::{CancelSignIn, SIGN_IN_TIMEOUT};
use engine::{Account, Secret};
pub use homebase::{AppPassword, Error, Keyring, Mailbox, Mode};
use homebase::{Login, Result, SignIn};
use mail_store::{PasswordError, Passwords, Store};

use crate::openpgp::{Keys, own_keys};

/// What is asked of Homebase identities. A login travels as the secret that is kept of it. Every call blocks.
pub trait Homebase: Send + Sync {
    /// Starts a sign-in on `identity`, once the host there says that it is one. `device` names this one there.
    fn approve(&self, identity: &str, device: &str) -> Result<Approval>;
    fn mailbox(&self, login: &Secret) -> Result<Mailbox>;
    fn make_app_password(&self, login: &Secret, address: &str, device: &str) -> Result<AppPassword>;
    fn revoke_app_password(&self, login: &Secret, id: &str) -> Result<()>;
}

/// A sign-in that waits for its owner.
pub struct Approval {
    /// The identity's own page, for the system browser.
    pub url: String,
    pub canceller: CancelSignIn,
    /// Waits for the browser to come back with the login.
    pub finish: Box<dyn FnOnce() -> Result<Secret> + Send>,
}

/// The identities themselves, over HTTPS.
pub struct Online;

impl Homebase for Online {
    fn approve(&self, identity: &str, device: &str) -> Result<Approval> {
        let sign_in = SignIn::start(identity, device)?;
        sign_in.check()?;
        Ok(Approval {
            url: sign_in.url().to_owned(),
            canceller: sign_in.canceller(),
            finish: Box::new(move || Ok(sign_in.finish(SIGN_IN_TIMEOUT)?.to_secret())),
        })
    }

    fn mailbox(&self, login: &Secret) -> Result<Mailbox> {
        Login::from_secret(login)?.mailbox()
    }

    fn make_app_password(&self, login: &Secret, address: &str, device: &str) -> Result<AppPassword> {
        Login::from_secret(login)?.make_app_password(address, device)
    }

    fn revoke_app_password(&self, login: &Secret, id: &str) -> Result<()> {
        Login::from_secret(login)?.revoke_app_password(id)
    }
}

/// What an account is made of.
#[derive(Debug)]
pub struct Ready {
    pub mailbox: Mailbox,
    pub servers: Found,
    pub password: AppPassword,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotReady {
    #[error(transparent)]
    Homebase(#[from] Error),
    #[error("no mail servers were found over HTTPS for {address}")]
    NoServers { address: String },
}

/// The mailbox behind `login`, its servers, and an app password for `device`. The password comes last, so
/// what fails before it leaves nothing to revoke. It goes only to servers that nobody on the network could
/// have chosen.
pub fn set_up(
    homebase: &dyn Homebase,
    net: Arc<dyn Net>,
    login: &Secret,
    device: &str,
) -> std::result::Result<Ready, NotReady> {
    let mailbox = homebase.mailbox(login)?;
    let servers = lookup(&mailbox.address, net)
        .filter(Found::trusted)
        .ok_or_else(|| NotReady::NoServers {
            address: mailbox.address.clone(),
        })?;
    let password = homebase.make_app_password(login, &mailbox.address, device)?;
    Ok(Ready {
        mailbox,
        servers,
        password,
    })
}

/// What became of a mailbox's keyrings.
#[derive(Debug, Clone, Copy, Default)]
pub struct Imported {
    /// The ones in the store now.
    pub held: usize,
    /// The ones that weren't there before.
    pub new: usize,
    /// The ones that can't be read.
    pub unreadable: usize,
}

/// Puts `keyrings` among the user's own keys, the current one first. A key that is there already stays as it
/// is: its owner may have changed when it expires.
pub fn import_keyrings(store: &mut Store, keyrings: &[Keyring]) -> mail_pgp::Result<Imported> {
    let own = own_keys(store)?;
    let mut imported = Imported::default();
    for keyring in keyrings {
        let there = own
            .iter()
            .map(mail_pgp::PublicKey::fingerprint)
            .find(|there| there.0.eq_ignore_ascii_case(&keyring.fingerprint));
        let fingerprint = if let Some(there) = there {
            there
        } else {
            let armored = keyring.secret_key.expose();
            match mail_pgp::import_secret_key(armored, "", &mut Keys(store)) {
                Ok(key) => {
                    imported.new += 1;
                    key.fingerprint()
                }
                Err(error @ mail_pgp::Error::Store(_)) => return Err(error),
                Err(error) => {
                    log::warn!("a Homebase mail key can't be read: {error}");
                    imported.unreadable += 1;
                    continue;
                }
            }
        };
        imported.held += 1;
        if keyring.is_current {
            store
                .put_secret_key_first(&fingerprint.0)
                .map_err(|error| mail_pgp::Error::Store(error.to_string()))?;
        }
    }
    Ok(imported)
}

/// What is kept of the identity behind an account, beside the account's password and in the same place. An
/// account with one came from Homebase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub identity: String,
    /// What the mail server knows the account's app password by.
    pub password_id: String,
    /// What Homebase lists it as.
    pub password_label: String,
    pub login: Secret,
}

/// No host has a colon in its name, so this one is no account's.
fn host(account: &Account) -> String {
    format!("homebase:{}", account.host)
}

impl Kept {
    pub fn of(passwords: &Passwords, account: &Account) -> std::result::Result<Option<Kept>, PasswordError> {
        let Some(kept) = passwords.get(&host(account), &account.username)? else {
            return Ok(None);
        };
        let parts: Vec<_> = kept.expose().splitn(4, '\n').collect();
        let &[identity, password_id, password_label, login] = parts.as_slice() else {
            return Err(PasswordError::Read("it holds no Homebase login".into()));
        };
        Ok(Some(Kept {
            identity: identity.to_owned(),
            password_id: password_id.to_owned(),
            password_label: password_label.to_owned(),
            login: login.into(),
        }))
    }

    pub fn keep(&self, passwords: &Passwords, account: &Account) -> std::result::Result<(), PasswordError> {
        let parts = [
            &self.identity,
            &self.password_id,
            &self.password_label,
            self.login.expose(),
        ];
        let kept = Secret::from(parts.join("\n"));
        passwords.set(&host(account), &account.username, kept.expose())
    }

    pub fn forget(passwords: &Passwords, account: &Account) -> std::result::Result<(), PasswordError> {
        passwords.delete(&host(account), &account.username)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use engine::autoconfig::Unanswered;
    use engine::{Address, Identities, Identity, Protocol, SmtpServer, TlsMode};
    use mail_mime::Draft;
    use mail_pgp::testing::TestKey;
    use mail_pgp::{Protection, PublicKey};
    use mail_store::Key;

    use super::*;

    const ADDRESS: &str = "frodo@rust-mail.test";

    /// An identity whose mailbox is always there, and what was asked of it.
    #[derive(Default)]
    struct Frodo(Mutex<Vec<String>>);

    impl Homebase for Frodo {
        fn approve(&self, _: &str, _: &str) -> Result<Approval> {
            Err(Error::Declined)
        }

        fn mailbox(&self, _: &Secret) -> Result<Mailbox> {
            Ok(Mailbox {
                address: ADDRESS.into(),
                mode: Mode::Encrypted,
                keyrings: Vec::new(),
            })
        }

        fn make_app_password(&self, _: &Secret, address: &str, device: &str) -> Result<AppPassword> {
            if let Ok(mut asked) = self.0.lock() {
                asked.push(format!("{address} on {device}"));
            }
            Ok(AppPassword {
                id: "7/a".into(),
                label: format!("Merle on {device}"),
                secret: "app-password".into(),
            })
        }

        fn revoke_app_password(&self, _: &Secret, _: &str) -> Result<()> {
            Ok(())
        }
    }

    /// Answers autoconfig for the mailbox's domain where the URL starts with `.0`.
    struct Autoconfig(&'static str);

    impl Net for Autoconfig {
        fn get(&self, url: &str) -> std::result::Result<Option<String>, Unanswered> {
            Ok(url.starts_with(self.0).then(|| {
                "<clientConfig version=\"1.1\"><emailProvider id=\"rust-mail.test\"><incomingServer \
                 type=\"imap\"><hostname>mail.rust-mail.test</hostname><port>993</port><socketType>SSL\
                 </socketType><username>%EMAILADDRESS%</username></incomingServer><outgoingServer \
                 type=\"smtp\"><hostname>mail.rust-mail.test</hostname><port>465</port><socketType>SSL\
                 </socketType><username>%EMAILADDRESS%</username></outgoingServer></emailProvider>\
                 </clientConfig>"
                    .to_owned()
            }))
        }

        fn mx(&self, _: &str) -> Option<String> {
            None
        }
    }

    fn account() -> Account {
        Account {
            id: engine::AccountId(1),
            name: None,
            protocol: Protocol::Imap,
            host: "mail.rust-mail.test".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: ADDRESS.into(),
            smtp: SmtpServer {
                host: "mail.rust-mail.test".into(),
                port: 465,
                tls: TlsMode::Implicit,
                username: ADDRESS.into(),
            },
            identities: Identities::new(Identity {
                name: None,
                email: ADDRESS.into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: None,
        }
    }

    #[test]
    fn setting_up_takes_the_address_the_servers_and_a_password() {
        let login = Secret::from("login");
        let identity = Frodo::default();
        let https = Arc::new(Autoconfig("https://autoconfig.rust-mail.test/"));
        let ready = set_up(&identity, https, &login, "this laptop").unwrap();
        assert_eq!(
            (
                ready.mailbox.address.as_str(),
                ready.servers.host.as_str(),
                ready.servers.username.as_str(),
                ready.password.id.as_str(),
                identity.0.lock().unwrap().as_slice()
            ),
            (
                ADDRESS,
                "mail.rust-mail.test",
                ADDRESS,
                "7/a",
                [format!("{ADDRESS} on this laptop")].as_slice()
            )
        );
        for net in ["http://", "nowhere"] {
            let identity = Frodo::default();
            let refused = set_up(&identity, Arc::new(Autoconfig(net)), &login, "this laptop");
            assert_eq!(
                (refused.unwrap_err(), identity.0.lock().unwrap().len()),
                (
                    NotReady::NoServers {
                        address: ADDRESS.into()
                    },
                    0
                ),
                "{net}"
            );
        }
    }

    #[test]
    fn every_keyring_is_imported_so_mail_to_an_old_key_opens() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("mail.db"), &Key::generate().unwrap()).unwrap();
        let (old, current) = (TestKey::new(&[ADDRESS]), TestKey::new(&[ADDRESS]));
        let keyring = |key: &TestKey, is_current| Keyring {
            fingerprint: key.public_key().fingerprint().0.to_lowercase(),
            secret_key: key.to_armored().into(),
            is_current,
        };
        let unreadable = Keyring {
            fingerprint: "00".into(),
            secret_key: "not a key".into(),
            is_current: false,
        };
        let keyrings = [keyring(&old, false), unreadable, keyring(&current, true)];
        let imported = import_keyrings(&mut store, &keyrings).unwrap();
        assert_eq!((imported.held, imported.new, imported.unreadable), (2, 2, 1));
        let own: Vec<_> = own_keys(&store)
            .unwrap()
            .iter()
            .map(PublicKey::fingerprint)
            .collect();
        assert_eq!(own, [&current, &old].map(|key| key.public_key().fingerprint()));

        let address = Address {
            name: None,
            email: ADDRESS.into(),
        };
        let draft = Draft {
            from: address.clone(),
            to: vec![address],
            cc: Vec::new(),
            subject: "Before the key was replaced".into(),
            text: "To the old key".into(),
            signature: String::new(),
            quoted: String::new(),
            in_reply_to: None,
            references: Vec::new(),
            reply_to: None,
            attachments: Vec::new(),
            rich: false,
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
        };
        let mut before = Store::open(&dir.path().join("before.db"), &Key::generate().unwrap()).unwrap();
        old.save(&mut Keys(&mut before));
        let message = mail_pgp::protect(&draft, Protection::Encrypt, &[], &Keys(&mut before)).unwrap();
        assert!(mail_pgp::open(&message, &[], &Keys(&mut store)).is_ok());

        let again = import_keyrings(&mut store, &keyrings).unwrap();
        assert_eq!((again.held, again.new), (2, 0));
    }

    #[test]
    fn the_login_is_kept_with_the_passwords_and_nothing_shows_it() {
        let passwords = Passwords::in_memory();
        let account = account();
        assert_eq!(Kept::of(&passwords, &account).unwrap(), None);
        let kept = Kept {
            identity: "frodo.example.com".into(),
            password_id: "7/a".into(),
            password_label: "Merle on this laptop".into(),
            login: "token shared app".into(),
        };
        kept.keep(&passwords, &account).unwrap();
        assert_eq!(Kept::of(&passwords, &account).unwrap(), Some(kept.clone()));
        assert!(!format!("{kept:?}").contains("token"));
        assert!(passwords.get(&account.host, &account.username).unwrap().is_none());
        Kept::forget(&passwords, &account).unwrap();
        assert_eq!(Kept::of(&passwords, &account).unwrap(), None);
    }
}
