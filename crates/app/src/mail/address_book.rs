//! The address book: its contacts, and their sync with the servers of the accounts (docs/DESIGN.md, "Contacts").

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use engine::{Account, AccountId, BookContact, ContactId, Secret};
use gpui_kit::{AppContext as _, Context, Task, TaskExt as _};
use mail_service::contacts::{self, Error};
use mail_store::{BookImport, KeptContact, Store};

use super::{Mail, MailEvent};
use crate::reasons::said;

/// How long after a sync the contacts sync again.
const SYNC_EVERY: Duration = Duration::from_mins(15);
/// More than any address book, so a file chosen by mistake isn't read into memory.
const MAX_FILE: u64 = 256 << 20;

/// How it stands with the contacts of each account that syncs them.
#[derive(Default)]
pub(crate) struct ContactsSync {
    running: HashSet<AccountId>,
    /// Those with an edit made since their sync began.
    again: HashSet<AccountId>,
    /// Those the user gave a password since their sync began, which may have had the one of before.
    given_password: HashSet<AccountId>,
    failed: HashMap<AccountId, Error>,
    synced_at: HashMap<AccountId, SystemTime>,
    next: Option<Task<()>>,
}

impl ContactsSync {
    pub(crate) fn running(&self, account: AccountId) -> bool {
        self.running.contains(&account)
    }

    /// Why the last sync of `account` stopped, if it did.
    pub(crate) fn failed(&self, account: AccountId) -> Option<&Error> {
        self.failed.get(&account)
    }

    pub(crate) fn synced_at(&self, account: AccountId) -> Option<SystemTime> {
        self.synced_at.get(&account).copied()
    }
}

impl Mail {
    pub(crate) fn contacts_sync(&self) -> &ContactsSync {
        &self.contacts
    }

    pub(crate) fn in_address_book(&self, email: &str) -> bool {
        self.store.in_book(email).is_ok_and(|contact| contact.is_some())
    }

    /// Adds `contact`, or makes the changes since `edited` was read to that one. It is added too if that one
    /// is gone by now, as when its server deleted it. The addresses that are new are of someone the user knows.
    pub(crate) fn save_contact(
        &mut self,
        edited: Option<&KeptContact>,
        contact: &BookContact,
        cx: &mut Context<Self>,
    ) -> Result<ContactId, String> {
        let edited = edited.filter(|edited| {
            self.store
                .book_contact(edited.id)
                .is_ok_and(|kept| kept.is_some())
        });
        let saved = match edited {
            Some(edited) => {
                let saved = self.store.edit_book_contact(edited.id, &edited.contact, contact);
                saved.map(|()| edited.id)
            }
            None => self.store.add_to_book(contact),
        };
        if saved.is_ok() {
            let had = edited.map_or(&[][..], |edited| &edited.contact.emails);
            let is_new = |email: &&String| !had.iter().any(|had| had.eq_ignore_ascii_case(email));
            for email in contact.emails.iter().filter(is_new) {
                self.know_sender(email.clone(), cx).detach_and_log_err(cx);
            }
        }
        self.contacts_edited(cx);
        saved.map_err(said)
    }

    pub(crate) fn delete_contact(&mut self, id: ContactId, cx: &mut Context<Self>) -> Result<(), String> {
        let deleted = self.store.delete_book_contact(id);
        self.contacts_edited(cx);
        deleted.map_err(said)
    }

    fn contacts_edited(&mut self, cx: &mut Context<Self>) {
        cx.emit(MailEvent::Contacts);
        self.sync_contacts(cx);
    }

    /// Adds the contacts of the `.vcf` files at `paths`, off the UI thread.
    pub(crate) fn import_contacts(
        &self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Task<Result<BookImport, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let importing = cx.background_spawn(async move {
            let mut store = Store::open(&database, &key).map_err(said)?;
            let mut all = BookImport::default();
            for path in paths {
                let size = std::fs::metadata(&path).map_err(said)?.len();
                if size > MAX_FILE {
                    return Err(text!("address_book.file_too_large").into());
                }
                let file = std::fs::read(&path).map_err(said)?;
                let came = store
                    .import_cards(&String::from_utf8_lossy(&file))
                    .map_err(said)?;
                all.added += came.added;
                all.updated += came.updated;
                all.had += came.had;
                all.skipped += came.skipped;
            }
            Ok(all)
        });
        cx.spawn(async move |this, cx| {
            let came = importing.await;
            this.update(cx, Mail::contacts_edited).ok();
            came
        })
    }

    /// Writes the contacts to a `.vcf` file at `to`, or only `contact`, off the UI thread.
    pub(crate) fn export_contacts(
        &self,
        contact: Option<ContactId>,
        to: PathBuf,
        cx: &Context<Self>,
    ) -> Task<Result<(), String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        cx.background_spawn(async move {
            let store = Store::open(&database, &key).map_err(said)?;
            contacts::export(&store, contact, &to).map_err(said)
        })
    }

    /// The accounts whose contacts sync.
    pub(crate) fn syncs_contacts(&self) -> Vec<AccountId> {
        let accounts = self.accounts.iter().map(|state| &state.account);
        accounts
            .filter(|account| account.oauth.is_none())
            .map(|account| account.id)
            .filter(|&id| self.store.contacts_server(id).is_ok_and(|url| url.is_some()))
            .collect()
    }

    /// Syncs the contacts of every account that syncs them, and again after [`SYNC_EVERY`]. A server that
    /// refused the password isn't given it again before the user says so: some lock an account for that.
    pub(crate) fn sync_contacts(&mut self, cx: &mut Context<Self>) {
        let syncing = self.syncs_contacts();
        self.contacts.next = (!syncing.is_empty()).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SYNC_EVERY).await;
                this.update(cx, Mail::sync_contacts).ok();
            })
        });
        for account in syncing {
            if self.contacts.failed(account) != Some(&Error::SignIn) {
                self.sync_contacts_of(account, cx);
            }
        }
    }

    pub(crate) fn sync_contacts_of(&mut self, account: AccountId, cx: &mut Context<Self>) {
        let Some((login, password)) = self.contacts_login(account, cx) else {
            return;
        };
        if !self.contacts.running.insert(account) {
            self.contacts.again.insert(account);
            return;
        }
        cx.emit(MailEvent::Contacts);
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let syncing = cx.background_spawn(async move {
            let password = password.await?;
            contacts::sync(
                &mut Store::open(&database, &key)?,
                account,
                &login.username,
                &password,
            )
        });
        cx.spawn(async move |this, cx| {
            let synced = syncing.await;
            this.update(cx, |mail, cx| {
                mail.contacts.running.remove(&account);
                let given_password = mail.contacts.given_password.remove(&account);
                match synced {
                    // It ended while this one ran, which then says nothing about it.
                    _ if !mail.syncs_contacts().contains(&account) => mail.contacts_sync_ended(account, cx),
                    Ok(()) => {
                        mail.contacts.failed.remove(&account);
                        mail.contacts.synced_at.insert(account, SystemTime::now());
                    }
                    Err(Error::SignIn) if given_password => {}
                    Err(error) => {
                        log::warn!("the contacts of an account didn't sync: {error}");
                        mail.contacts.failed.insert(account, error);
                    }
                }
                cx.emit(MailEvent::Contacts);
                cx.notify();
                let again = mail.contacts.again.remove(&account);
                if again && mail.contacts.failed(account) != Some(&Error::SignIn) {
                    mail.sync_contacts_of(account, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Its server may be asked again: the user gave a password for `account`.
    pub(super) fn contacts_password_given(&mut self, account: AccountId) {
        self.contacts.failed.remove(&account);
        if self.contacts.running(account) {
            self.contacts.given_password.insert(account);
        }
    }

    /// `account`, and its password, which is read off the UI thread. `None` for one signed in with OAuth, whose
    /// token isn't for the contacts server.
    fn contacts_login(
        &self,
        account: AccountId,
        cx: &Context<Self>,
    ) -> Option<(Account, Task<Result<Secret, Error>>)> {
        let login = self
            .account(account)
            .filter(|saved| saved.oauth.is_none())?
            .clone();
        let (host, username) = (login.host.clone(), login.username.clone());
        let passwords = self.profile.passwords.clone();
        let password =
            cx.background_spawn(async move { passwords.get(&host, &username)?.ok_or(Error::SignIn) });
        Some((login, password))
    }

    /// Finds `account`'s address book on `server` and syncs its contacts from now on.
    pub(crate) fn start_contacts_sync(
        &self,
        account: AccountId,
        server: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), Error>> {
        let Some((login, password)) = self.contacts_login(account, cx) else {
            return Task::ready(Err(Error::SignIn));
        };
        let username = login.username.clone();
        let bodies = self.bodies.clone();
        let finding = cx.background_spawn(async move {
            let password = password.await?;
            let book = contacts::find_book(&server, &username, &password)?;
            // What a sync that ended just now left, or keeping `book` would do it on the UI thread.
            bodies.own_store()?.let_go_of_contacts()?;
            Ok::<_, Error>(book)
        });
        cx.spawn(async move |this, cx| {
            let book = finding.await?;
            this.update(cx, |mail, cx| {
                let now = mail.account(account).filter(|now| now.oauth.is_none());
                if !now.is_some_and(|now| now.same_login(&login)) {
                    return Err(Error::SignIn);
                }
                mail.store.set_contacts_server(account, Some(&book))?;
                mail.contacts_password_given(account);
                mail.sync_contacts(cx);
                Ok(())
            })
            .unwrap_or(Ok(()))
        })
    }

    /// Syncs `account`'s contacts no longer. They stay here and on the server.
    pub(crate) fn stop_contacts_sync(
        &mut self,
        account: AccountId,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let stopped = self.store.set_contacts_server(account, None);
        self.contacts_sync_ended(account, cx);
        stopped.map_err(said)
    }

    pub(super) fn contacts_sync_ended(&mut self, account: AccountId, cx: &mut Context<Self>) {
        self.contacts.failed.remove(&account);
        self.contacts.synced_at.remove(&account);
        let bodies = self.bodies.clone();
        cx.background_spawn(async move {
            let let_go = bodies
                .own_store()
                .and_then(|mut store| store.let_go_of_contacts());
            if let Err(error) = let_go {
                log::warn!("contacts that no longer sync are let go at the next sync: {error}");
            }
        })
        .detach();
        cx.emit(MailEvent::Contacts);
        cx.notify();
    }
}

/// Where the contacts of `account` most likely are. The password goes to its own mail server already.
pub(crate) fn usual_server(account: &Account) -> &str {
    match account.host.as_str() {
        "imap.fastmail.com" => "carddav.fastmail.com",
        "imap.mail.me.com" => "contacts.icloud.com",
        host => host,
    }
}
