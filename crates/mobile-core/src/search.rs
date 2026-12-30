//! Searching: what is on the phone at once, then what the servers add below it, and the last searches.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use engine::{
    Account, AccountId, Envelope, Flags, ImapSession, Mailbox, MailboxId, MessageId, MessageSummary, Query,
    ServerHit, ServerSearch,
};
use mail_service::{next_page_on, runtime};
use mail_store::{Found, Order, Store, StoredMessage};
use tokio::sync::watch;

use crate::reader::{copies_of, preview, shown_as};
use crate::sync::explain;
use crate::{LARGEST_PAGE, MailError, MailStore, Person, count, place_of};

/// What a search has found so far.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchResults {
    /// What the phone has, best match first, then what the servers added, in the order it came. It only
    /// grows, at its end, so no row on screen moves.
    pub ids: Vec<u64>,
    /// No email on the phone has every word typed, so those listed first have any of them.
    pub any_word: bool,
    /// The accounts whose server may have more. A search has found nothing only once this and `ids` are
    /// both empty.
    pub unfinished: Vec<u64>,
}

/// An email a search found, as its row shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundEmail {
    /// Its id in [`SearchResults::ids`], which means nothing outside this search.
    pub id: u64,
    pub folder: u64,
    /// What opens it. `None` while only the server has it: it opens once its folder has synced, and asking
    /// for its row again tells.
    pub opens: Option<FoundPlace>,
    pub sender: Person,
    pub subject: Option<String>,
    pub date: Option<SystemTime>,
    /// The start of its text; empty when it is encrypted or not here yet.
    pub snippet: String,
    pub encrypted: bool,
    pub unread: bool,
    pub starred: bool,
}

/// Where an email on the phone is, for [`MailStore::conversation`] and [`MailStore::open_message`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundPlace {
    pub thread: u64,
    pub message: u64,
}

/// One search, from when it is typed until another takes its place. It is stopped then, as asking a server
/// can take minutes.
#[derive(uniffi::Object)]
pub struct MailSearch {
    mail: Arc<MailStore>,
    text: String,
    query: Query,
    folder: Option<MailboxId>,
    any_word: bool,
    entries: Mutex<Vec<Entry>>,
    servers: Vec<Server>,
    stopped: watch::Sender<bool>,
}

#[derive(Clone, PartialEq)]
enum Entry {
    Stored(MessageId),
    OnServer(Box<ServerHit>),
}

struct Server {
    account: AccountId,
    /// Held for as long as the server is asked.
    search: Mutex<ServerSearch>,
    done: AtomicBool,
}

#[uniffi::export]
impl MailStore {
    /// Searches the mail on the phone for `text`, with the desktop's operators, in `folder` or else in every
    /// folder. `None` when nothing typed yet can be searched for.
    pub fn search(
        self: Arc<Self>,
        text: &str,
        folder: Option<u64>,
    ) -> Result<Option<Arc<MailSearch>>, MailError> {
        let query = Query::parse(text);
        if query.is_empty() {
            return Ok(None);
        }
        let folder = folder.map(MailboxId);
        let store = self.lock();
        let searches = match folder {
            Some(folder) => {
                let (account, mailbox) = place_of(&store, folder)?.ok_or(MailError::Gone)?;
                vec![(account, ServerSearch::of_mailbox(account, &query, &mailbox))]
            }
            None => every_folder(&store, &query)?,
        };
        let (found, any_word) = store.search_ids(&query, Order::Relevance, folder)?;
        drop(store);
        Ok(Some(Arc::new(MailSearch {
            mail: self,
            text: text.to_owned(),
            query,
            folder,
            any_word,
            entries: Mutex::new(found.into_iter().map(Entry::Stored).collect()),
            servers: searches
                .into_iter()
                .map(|(account, search)| Server {
                    account,
                    done: AtomicBool::new(search.is_done()),
                    search: Mutex::new(search),
                })
                .collect(),
            stopped: watch::Sender::new(false),
        })))
    }

    /// The last five searches kept with [`MailSearch::remember`], the latest first.
    pub fn recent_searches(&self) -> Result<Vec<String>, MailError> {
        Ok(self.lock().recent_searches()?)
    }

    pub fn forget_search(&self, text: &str) -> Result<(), MailError> {
        Ok(self.lock().forget_search(text)?)
    }

    pub fn forget_searches(&self) -> Result<(), MailError> {
        Ok(self.lock().forget_searches()?)
    }
}

#[uniffi::export]
impl MailSearch {
    pub fn results(&self) -> SearchResults {
        SearchResults {
            ids: (0..count(self.entries().len())).collect(),
            any_word: self.any_word,
            unfinished: self
                .servers
                .iter()
                .filter(|server| !server.done.load(Ordering::Acquire))
                .map(|server| server.account.0)
                .collect(),
        }
    }

    /// The rows of `ids`, in the order given and at most 200 of them. An email deleted or moved out of the
    /// folder searched since is left out.
    pub fn rows(&self, ids: Vec<u64>) -> Result<Vec<FoundEmail>, MailError> {
        let page = usize::try_from(LARGEST_PAGE).unwrap_or(usize::MAX);
        let asked: Vec<(u64, Entry)> = {
            let entries = self.entries();
            let entry = |id| Some((id, entries.get(usize::try_from(id).ok()?)?.clone()));
            ids.into_iter().take(page).filter_map(entry).collect()
        };
        let store = self.mail.lock();
        let mut rows = Vec::new();
        for (id, entry) in asked {
            rows.extend(self.row(&store, id, entry)?);
        }
        Ok(rows)
    }

    /// Asks the server of `account`, one of [`SearchResults::unfinished`], for more. Ends once it added
    /// something, has nothing more, or the search was stopped. What was found stays when it fails, and
    /// the server can be asked again. `password` is what the app has kept, if it still does.
    pub fn ask_server(&self, account: u64, password: Option<String>) -> Result<SearchResults, MailError> {
        let mut servers = self.servers.iter();
        let server = servers
            .find(|server| server.account.0 == account)
            .ok_or(MailError::Gone)?;
        let (account, login) = self.mail.login(server.account, password)?;
        self.ask(server, &account, login.connect())
    }

    /// Ends a call to [`MailSearch::ask_server`] under way, and any after it. What was found stays.
    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    /// Puts what was typed first among the recent searches. For when it was meant, as when Search is pressed
    /// or a result opened, rather than at every letter.
    pub fn remember(&self) -> Result<(), MailError> {
        Ok(self.mail.lock().remember_search(&self.text)?)
    }
}

impl MailSearch {
    fn entries(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`MailSearch::ask_server`] on the session `connecting` ends in.
    fn ask<S: ImapSession>(
        &self,
        server: &Server,
        account: &Account,
        connecting: impl Future<Output = engine::Result<S>>,
    ) -> Result<SearchResults, MailError> {
        let mut search = server.search.lock().unwrap_or_else(PoisonError::into_inner);
        let failed = |error| explain(&error, &account.host, account.port);
        let asking = async {
            if search.is_done() {
                return Ok(());
            }
            let mut imap = connecting.await.map_err(failed)?;
            // Many of its answers can be on the phone already, and a page that adds none is no answer.
            while !search.is_done() {
                let hits = next_page_on(&mut search, &mut imap).await.map_err(failed)?;
                if self.add(hits)? {
                    break;
                }
            }
            Ok(())
        };
        let mut stopped = self.stopped.subscribe();
        let runtime = runtime();
        let asked = runtime.block_on(async {
            tokio::select! {
                biased;
                _ = stopped.wait_for(|stopped| *stopped) => Ok(()),
                asked = asking => asked,
            }
        });
        // A name being looked up isn't waited for.
        runtime.shutdown_background();
        server.done.store(search.is_done(), Ordering::Release);
        asked.map(|()| self.results())
    }

    /// Adds those of `hits` that weren't found yet at the end; whether there were any.
    fn add(&self, hits: Vec<ServerHit>) -> Result<bool, MailError> {
        let mut added = Found::default();
        self.mail.lock().widen(&self.query, &mut added, hits)?;
        let stored = added
            .messages
            .into_iter()
            .map(|message| Entry::Stored(message.id));
        let on_server = added.server.into_iter().map(|hit| Entry::OnServer(Box::new(hit)));
        let mut entries = self.entries();
        let before = entries.len();
        for entry in stored.chain(on_server) {
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
        Ok(entries.len() > before)
    }

    fn row(&self, store: &Store, id: u64, entry: Entry) -> Result<Option<FoundEmail>, MailError> {
        let stored = match &entry {
            Entry::Stored(message) => store.message(*message)?,
            Entry::OnServer(hit) => store.stored_hit(hit)?,
        };
        if let Some(message) = stored {
            let message = match self.folder {
                Some(folder) => shown_as(copies_of(
                    message.id,
                    &store.thread_messages(folder, message.thread)?,
                )),
                None => Some(message),
            };
            return Ok(message.map(|message| found_here(id, message)));
        }
        let Entry::OnServer(hit) = entry else {
            return Ok(None);
        };
        let MessageSummary { envelope, flags, .. } = hit.summary;
        let mut mailboxes = store.mailboxes(hit.account)?.into_iter();
        let folder = mailboxes.find(|(_, mailbox)| mailbox.name == hit.mailbox);
        Ok(folder.map(|(folder, _)| found(id, folder, envelope, &flags)))
    }
}

/// The search of each account's server.
fn every_folder(store: &Store, query: &Query) -> Result<Vec<(AccountId, ServerSearch)>, MailError> {
    let accounts = store.accounts()?.into_iter();
    accounts
        .map(|account| {
            let mailboxes = store.mailboxes(account.id)?.into_iter();
            let mailboxes: Vec<Mailbox> = mailboxes.map(|(_, mailbox)| mailbox).collect();
            Ok((account.id, ServerSearch::new(account.id, query, &mailboxes)))
        })
        .collect()
}

fn found_here(id: u64, message: StoredMessage) -> FoundEmail {
    FoundEmail {
        opens: Some(FoundPlace {
            thread: message.thread.0,
            message: message.id.0,
        }),
        snippet: preview(message.snippet, message.envelope.marks.encrypted),
        ..found(id, message.mailbox, message.envelope, &message.flags)
    }
}

fn found(id: u64, folder: MailboxId, envelope: Envelope, flags: &Flags) -> FoundEmail {
    FoundEmail {
        id,
        folder: folder.0,
        opens: None,
        sender: Person::of(envelope.from.first()),
        subject: envelope.subject,
        date: envelope.date,
        snippet: String::new(),
        encrypted: envelope.marks.encrypted,
        unread: !flags.seen,
        starred: flags.flagged,
    }
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};
    use std::time::Duration;

    use engine::testing::{FakeServer, FakeSession};
    use engine::{Error, MailboxRole, Uid};
    use tempfile::TempDir;

    use super::*;

    /// A phone with `count` sample conversations and an empty server, which numbers its mail from 1 as the
    /// sample's folders do.
    fn phone(count: u32) -> (TempDir, Arc<MailStore>, FakeServer) {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("mail.db");
        let mail = MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap();
        mail.add_sample_mail(count).unwrap();
        let server = FakeServer::new("bea", "secret");
        for (name, role) in [
            ("Drafts", MailboxRole::Drafts),
            ("Sent", MailboxRole::Sent),
            ("Archive", MailboxRole::Archive),
            ("Junk", MailboxRole::Junk),
            ("Trash", MailboxRole::Trash),
        ] {
            server.add_mailbox(name, Some(role));
        }
        (directory, Arc::new(mail), server)
    }

    fn deliver(server: &FakeServer, folder: &str, uid: u32, subject: &str, text: &str) {
        server.skip_to_uid(folder, Uid::new(uid).unwrap()).unwrap();
        let raw = format!(
            "From: Ada <ada@example.org>\r\nSubject: {subject}\r\nMessage-ID: <{folder}{uid}@s.example>\r\n\r\n{text}\r\n"
        );
        server.deliver(folder, raw.as_bytes()).unwrap();
    }

    async fn signed_in(server: &FakeServer) -> engine::Result<FakeSession> {
        let mut session = server.session();
        session.login("bea", "secret").await?;
        Ok(session)
    }

    /// Asks the first account's `connecting` server, whose name needs no lookup.
    fn ask_on(
        search: &MailSearch,
        connecting: impl Future<Output = engine::Result<FakeSession>>,
    ) -> Result<SearchResults, MailError> {
        let mut account = search.mail.account(search.servers[0].account)?;
        account.host = "127.0.0.1".to_owned();
        search.ask(&search.servers[0], &account, connecting)
    }

    fn ask(search: &MailSearch, server: &FakeServer) -> Result<SearchResults, MailError> {
        ask_on(search, signed_in(server))
    }

    fn search(mail: &Arc<MailStore>, text: &str) -> Arc<MailSearch> {
        mail.clone().search(text, None).unwrap().unwrap()
    }

    fn subjects(search: &MailSearch) -> Vec<String> {
        let rows = search.rows(search.results().ids).unwrap();
        rows.into_iter().filter_map(|row| row.subject).collect()
    }

    fn folder(mail: &MailStore, name: &str) -> u64 {
        let folders = mail.folders().unwrap().into_iter();
        folders.into_iter().find(|folder| folder.name == name).unwrap().id
    }

    #[test]
    fn the_servers_results_come_below_the_phones_which_stay_where_they_are() {
        let (_directory, mail, server) = phone(100);
        deliver(
            &server,
            "INBOX",
            5,
            "Only its header is here",
            "The invoice for the ferry.",
        );
        // The phone has 91 older emails and 12 letters in its Inbox: its own invoice is the eleventh.
        deliver(&server, "INBOX", 102, "Invoice 218", "Attached.");
        deliver(&server, "INBOX", 200, "Invoice 219", "Just in.");
        let search = search(&mail, "invoice");
        let before = search.results();
        let rows = search.rows(before.ids.clone()).unwrap();
        assert_eq!(subjects(&search), ["Invoice 218"]);
        assert_eq!(before.unfinished.len(), 1);

        let after = ask(&search, &server).unwrap();
        assert!(after.unfinished.is_empty());
        assert_eq!(after.ids[..before.ids.len()], before.ids);
        let now = search.rows(after.ids.clone()).unwrap();
        assert_eq!(now[..rows.len()], rows);
        assert_eq!(now.len(), 3);
        // The one whose text only the server could look through opens; the newest isn't here at all.
        let added: Vec<(bool, Option<&str>)> = now[1..]
            .iter()
            .map(|row| (row.opens.is_some(), row.subject.as_deref()))
            .collect();
        assert!(added[0].0 && added[0].1.unwrap().ends_with("(5)"), "{added:?}");
        assert_eq!(added[1], (false, Some("Invoice 219")));
        assert_eq!(ask(&search, &server).unwrap(), after);

        let opened = now[1].opens.clone().unwrap();
        let conversation = mail.conversation(now[1].folder, opened.thread).unwrap();
        assert!(conversation.messages.iter().any(|m| m.id == opened.message));

        let inbox = MailboxId(folder(&mail, "INBOX"));
        let Entry::OnServer(hit) = search.entries()[2].clone() else {
            panic!("it is only on the server");
        };
        let synced: Vec<MessageSummary> = vec![hit.summary];
        mail.lock().add_messages(inbox, &synced).unwrap();
        assert!(search.rows(vec![2]).unwrap()[0].opens.is_some());
    }

    #[test]
    fn pages_of_mail_the_phone_has_are_passed_over_until_one_adds_something() {
        let (_directory, mail, server) = phone(209);
        let known = mail
            .clone()
            .search("train", Some(folder(&mail, "INBOX")))
            .unwrap();
        let known = known.unwrap().results().ids.len();
        assert!(known > 25);
        for uid in (1..=200).filter(|uid| uid % 6 == 1) {
            deliver(&server, "INBOX", uid, "The train is at 9:40, not 9:14", "");
        }
        deliver(&server, "Archive", 1, "Train tickets", "");
        let search = search(&mail, "train");
        let before = search.results().ids.len();
        assert_eq!(ask(&search, &server).unwrap().ids.len(), before + 1);
        assert_eq!(subjects(&search)[before], "Train tickets");
    }

    #[test]
    fn nothing_found_is_told_only_once_the_server_was_asked() {
        let (_directory, mail, server) = phone(9);
        deliver(&server, "Trash", 7, "Zeppelin", "");
        let search = search(&mail, "zeppelin");
        let waiting = search.results();
        assert!(waiting.ids.is_empty() && waiting.unfinished.len() == 1);
        let ended = ask(&search, &server).unwrap();
        assert!(ended.ids.is_empty() && ended.unfinished.is_empty());
    }

    #[test]
    fn one_folder_is_searched_alone_on_the_phone_and_the_server() {
        let (_directory, mail, server) = phone(9);
        for folder in ["INBOX", "Archive", "Junk"] {
            deliver(&server, folder, 50, &format!("Parcel in {folder}"), "");
        }
        let in_folder = |name: &str| {
            let search = mail.clone().search("parcel", Some(folder(&mail, name)));
            let search = search.unwrap().unwrap();
            ask(&search, &server).unwrap();
            subjects(&search)
        };
        assert_eq!(in_folder("INBOX"), ["Parcel in INBOX"]);
        assert_eq!(
            in_folder("Junk"),
            ["Your parcel is waiting for a fee", "Parcel in Junk"]
        );
        let everywhere = search(&mail, "parcel");
        ask(&everywhere, &server).unwrap();
        assert_eq!(
            subjects(&everywhere),
            [
                "Your parcel is waiting for a fee",
                "Parcel in INBOX",
                "Parcel in Archive"
            ]
        );
    }

    #[test]
    fn a_server_that_fails_says_why_leaves_what_was_found_and_can_be_asked_again() {
        let (_directory, mail, server) = phone(9);
        deliver(&server, "INBOX", 200, "Invoice 219", "");
        let search = search(&mail, "invoice");
        let before = search.results();
        let away = ask_on(&search, ready(Err(Error::Network("no route".into()))));
        assert!(
            matches!(&away, Err(MailError::Unreachable { host, .. }) if host == "127.0.0.1"),
            "{away:?}"
        );
        server.fail_next("search", Error::Rejected("not now".into()));
        let refused = ask(&search, &server);
        assert!(
            matches!(&refused, Err(MailError::Server { reason, .. }) if reason.contains("not now")),
            "{refused:?}"
        );
        assert_eq!(search.results(), before);
        assert_eq!(subjects(&search), ["Invoice 218"]);
        assert_eq!(ask(&search, &server).unwrap().ids.len(), 2);
    }

    #[test]
    fn a_stopped_search_lets_go_of_a_server_that_does_not_answer_and_asks_no_more() {
        let (_directory, mail, server) = phone(9);
        deliver(&server, "INBOX", 200, "Invoice 219", "");
        let search = search(&mail, "invoice");
        let before = search.results();
        let (sender, ended) = std::sync::mpsc::channel();
        let asking = search.clone();
        let (asked, connecting) = std::sync::mpsc::channel();
        let asker = std::thread::spawn(move || {
            let silent = async {
                asked.send(()).unwrap();
                pending().await
            };
            sender.send(ask_on(&asking, silent)).unwrap();
        });
        connecting.recv().unwrap();
        // What the phone has can be read meanwhile.
        assert_eq!(search.rows(search.results().ids).unwrap().len(), 1);
        search.stop();
        let stopped = ended.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(stopped.unwrap(), before);
        // It holds the store, which must not close while the process ends.
        asker.join().unwrap();
        assert_eq!(ask(&search, &server).unwrap(), before);
    }

    #[test]
    fn the_recent_searches_leave_with_the_last_account() {
        let (_directory, phone, _server) = phone(3);
        let first = {
            let mut store = phone.lock();
            store.remember_search("saturday").unwrap();
            let mut other = store.accounts().unwrap().remove(0);
            let first = other.id.0;
            other.username = "ada".into();
            store.add_account(&other).unwrap();
            first
        };
        phone.remove_account(first).unwrap();
        assert_eq!(phone.recent_searches().unwrap(), ["saturday"]);
        let last = phone.accounts().unwrap().remove(0);
        phone.remove_account(last.id).unwrap();
        assert!(phone.recent_searches().unwrap().is_empty());
    }
}
