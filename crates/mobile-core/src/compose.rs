//! Writing: a message being written, kept in the store as it changes, and handed over to be sent.

use std::fs::File;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{
    AccountId, Address, Answer, Identities, LARGE_ATTACHMENTS, LocalDraft, MailboxId, MailboxRole, MessageId,
    SavedDraft, ThreadId, is_valid_email,
};
use mail_mime::ParsedMessage;
use mail_service::account::NotKept;
use mail_service::compose::{self, Check};
use mail_service::openpgp::{self, KeyStatus, Readable};
use mail_service::{draft_save, runtime, stream_part};
use mail_store::Store;

use crate::identities::{self, SendingIdentity};
use crate::keys::client;
use crate::protection::sender_key;
use crate::sending::to_come;
use crate::sync::{WHOLE_MESSAGE_MAX, account_in, explain};
use crate::{MailError, MailStore, Person, RichText, SenderKey, ThreadSummary, count, place_of};

/// How many people are suggested for what was typed.
const SUGGESTED: usize = 5;
/// How many bytes of files a message may carry: it is built in memory, and hardly any server takes one this large.
const FILES_MAX: u64 = 100_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AnswerKind {
    Reply,
    ReplyAll,
    Forward,
}

/// What a person changes of a message they write.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DraftFields {
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub bcc: Vec<Person>,
    pub subject: String,
    pub body: RichText,
}

/// A message being written, as it opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Draft {
    /// What [`MailStore::open_draft`] opens it by again, once a change was made to it.
    pub id: u64,
    pub from: Person,
    pub fields: DraftFields,
    /// Goes out as plain text only, so there is no formatting to offer.
    pub plain: bool,
    /// What goes under the text when it is sent; empty for none.
    pub signature: String,
    pub answers: Option<Answered>,
}

/// The email a message being written answers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Answered {
    pub kind: AnswerKind,
    pub sender: Person,
    pub date: Option<SystemTime>,
    /// Its text as it is quoted below the answer.
    pub quoted: String,
}

/// A file that goes with a message being written.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DraftFile {
    pub id: u64,
    pub name: String,
    pub size: u64,
}

/// What the message as it stands may do, for the lines and buttons around it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DraftState {
    pub encrypted: bool,
    pub can_encrypt: bool,
    /// Why it is encrypted or isn't, for the sheet that says so.
    pub encryption: String,
    pub notes: Vec<DraftNote>,
    /// Why it can't be sent as it stands: to show once Send is tapped.
    pub problem: Option<String>,
    pub files: Vec<DraftFile>,
    /// Nothing the user wrote or attached is in it, so it can be thrown away unasked.
    pub blank: bool,
    /// When its latest change was kept on this phone.
    pub saved: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DraftNote {
    pub words: String,
    /// It can't be sent until this is put right.
    pub stops: bool,
}

/// The people in an address field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypedPeople {
    pub people: Vec<Person>,
    /// The end of what was typed, still being typed.
    pub rest: String,
    /// `rest` is an address already, so it stands even where a suggestion goes on from it.
    pub whole: bool,
}

/// Someone to write to, from the mail on this phone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Suggestion {
    pub person: Person,
    /// There is a key to encrypt to them with.
    pub has_key: bool,
}

/// Adds who was `typed` to the `people` in an address field, each address once. Commas end an address: what is after
/// the last one is still being typed, unless `finished` says that the field was left.
#[uniffi::export]
pub fn typed_people(people: Vec<Person>, typed: &str, finished: bool) -> TypedPeople {
    let (added, rest) = match finished {
        true => (engine::parse_addresses(typed), String::new()),
        false => engine::split_typed(typed),
    };
    let mut people = people;
    for person in added.iter().map(|address| Person::of(Some(address))) {
        if !people
            .iter()
            .any(|there| there.email.eq_ignore_ascii_case(&person.email))
        {
            people.push(person);
        }
    }
    let ending = engine::parse_addresses(&rest);
    TypedPeople {
        people,
        whole: ending
            .last()
            .is_some_and(|address| is_valid_email(&address.email)),
        rest: rest.trim().to_owned(),
    }
}

/// The row of `draft`, last written at `date`.
pub(crate) fn summary(draft: LocalDraft, date: Option<SystemTime>) -> ThreadSummary {
    let nobody = Address {
        name: Some("(no recipients)".to_owned()),
        email: String::new(),
    };
    ThreadSummary {
        id: draft.id,
        person: Person::of(Some(draft.to.first().unwrap_or(&nobody))),
        subject: (!draft.subject.is_empty()).then_some(draft.subject),
        date,
        snippet: draft
            .text
            .as_str()
            .split_whitespace()
            .take(40)
            .collect::<Vec<_>>()
            .join(" "),
        encrypted: draft.encrypt,
        messages: 1,
        unread: false,
        starred: false,
    }
}

/// Someone a message goes to, and whether it can be encrypted to them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Recipient {
    pub person: Person,
    /// The first of their names, or the address of someone without one.
    pub given: String,
    pub key: RecipientKey,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RecipientKey {
    Ready,
    /// A key found for them isn't used until [`MailStore::decide_key`] says so.
    NotInUse {
        key: SenderKey,
    },
    /// `why` goes on from "The key": "has expired".
    Unusable {
        why: String,
    },
    /// None is known. Looking for one asks `domain` first.
    Missing {
        domain: String,
    },
}

/// A message being written. Each change is kept on the phone at once, so nothing is lost when the app ends.
#[derive(uniffi::Object)]
pub struct Writing {
    mail: Arc<MailStore>,
    written: Mutex<Written>,
}

struct Written {
    draft: LocalDraft,
    identities: Identities,
    keys: KeyStatus,
    /// The user turned Encrypt on or off, so recipients no longer decide.
    chosen: bool,
    /// It is in the store.
    kept: bool,
    /// A change to it couldn't be kept there, so the next one is, even when it changes nothing more.
    behind: bool,
    saved: Option<SystemTime>,
    /// It waited to be sent until it was opened.
    taken_back: bool,
    /// It was sent, closed or discarded: a change that comes after is late.
    over: bool,
}

#[uniffi::export]
impl MailStore {
    /// A new message from `account`.
    pub fn write(self: Arc<Self>, account: u64) -> Result<Arc<Writing>, MailError> {
        let account = self.account(AccountId(account))?;
        let draft = {
            let mut store = self.lock();
            let draft = mail_mime::Draft {
                rich: !store.settings()?.compose_plain,
                ..mail_mime::Draft::new(&account.identities.default_identity())
            };
            compose::local_draft(store.next_draft_id(), account.id, None, draft)
        };
        self.writing(draft, false)
    }

    /// The answer to email `message`: the one being written, or a new one. A forward takes the email's attachments
    /// along, and `password` is for getting those that are still on the server.
    pub fn answer(
        self: Arc<Self>,
        message: u64,
        kind: AnswerKind,
        password: Option<String>,
    ) -> Result<Arc<Writing>, MailError> {
        let message = MessageId(message);
        let answer = Answer::from(kind);
        let mailbox = self.lock().message(message)?.ok_or(MailError::Gone)?.mailbox;
        let (account, _) = place_of(&self.lock(), mailbox)?.ok_or(MailError::Gone)?;
        let being_written = self.lock().draft_for(account, Some((message, answer)))?;
        if let Some(draft) = being_written {
            return self.open_draft(draft.id);
        }
        let identities = self.account(account)?.identities;
        let (original, mut draft) = {
            let mut store = self.lock();
            let original = readable(&mut store, message)?;
            let rich = !store.settings()?.compose_plain;
            let id = store.next_draft_id();
            let draft = compose::answer(id, account, (message, answer), &original, &identities, rich);
            (original, draft)
        };
        if answer == Answer::Forward {
            draft.attachments = self.forwarded(account, message, &original, &draft, password)?;
        }
        self.writing(draft, false)
    }

    /// Goes on with the message being written that has this `id`. One that waits to be sent is taken back first.
    pub fn open_draft(self: Arc<Self>, id: u64) -> Result<Arc<Writing>, MailError> {
        let mut draft = self.lock().draft(id)?.ok_or(MailError::Gone)?;
        let sending = std::mem::take(&mut draft.sending);
        let writing = self.clone().writing(draft, true)?;
        // Last, so that it still goes out if it can't be shown.
        if sending && !self.lock().unsend(id)? {
            return Err(MailError::BeingSent);
        }
        writing.lock().taken_back = sending;
        Ok(writing)
    }

    /// Goes on with `message` of conversation `thread` in `folder`, a Drafts folder, or with the newest there:
    /// also one that was begun in another mail app, as long as it is plain text.
    pub fn edit_draft(
        self: Arc<Self>,
        folder: u64,
        thread: u64,
        message: Option<u64>,
    ) -> Result<Arc<Writing>, MailError> {
        let draft = {
            let mut store = self.lock();
            let folder = MailboxId(folder);
            let (account, mailbox) = place_of(&store, folder)?.ok_or(MailError::Gone)?;
            let mut drafts = store.thread_messages(folder, ThreadId(thread))?.into_iter();
            let saved = match message {
                Some(id) => drafts.find(|draft| draft.id.0 == id),
                None => drafts.next_back(),
            };
            let (Some(saved), Some(sync), Some(MailboxRole::Drafts)) =
                (saved, &mailbox.sync, mailbox.purpose())
            else {
                return Err(MailError::Gone);
            };
            let copy = SavedDraft {
                uid_validity: sync.uid_validity,
                uid: saved.uid.ok_or(MailError::Gone)?,
            };
            match store.draft_saved_as(account, copy.uid_validity, copy.uid)? {
                Some(kept) => kept.id,
                None => {
                    let mut accounts = store.accounts()?.into_iter();
                    let of = accounts.find(|of| of.id == account).ok_or(MailError::Gone)?;
                    let draft = compose::editable(&readable(&mut store, saved.id)?, &of.identities)
                        .map_err(|why| MailError::CannotEdit { why: why.to_string() })?;
                    let draft = compose::local_draft(store.next_draft_id(), account, None, draft);
                    store.adopt_draft(&draft, copy)?;
                    draft.id
                }
            }
        };
        self.open_draft(draft)
    }

    /// The messages being written in `account` that its server has no copy of, newest first: those to be
    /// encrypted, which never go there, and those it wasn't reached for yet. Each `id` is the draft's, for
    /// [`MailStore::open_draft`].
    pub fn drafts_here(&self, account: u64) -> Result<Vec<ThreadSummary>, MailError> {
        let drafts = self.lock().drafts_kept_here(AccountId(account))?;
        let summary = |(draft, saved)| summary(draft, Some(saved));
        Ok(drafts.into_iter().map(summary).collect())
    }
}

impl MailStore {
    fn writing(self: Arc<Self>, draft: LocalDraft, kept: bool) -> Result<Arc<Writing>, MailError> {
        let identities = self.account(draft.account)?.identities;
        let mut written = Written {
            // One kept before, or that starts encrypted, stays as it is.
            chosen: kept || draft.encrypt,
            draft,
            identities,
            keys: KeyStatus::default(),
            kept,
            behind: false,
            saved: None,
            taken_back: false,
            over: false,
        };
        written.check_keys(&mut self.lock())?;
        Ok(Arc::new(Writing {
            mail: self,
            written: Mutex::new(written),
        }))
    }

    /// The attachments of `original`, email `message`, kept for the forward `draft` to carry, but for the images its
    /// quote shows.
    fn forwarded(
        &self,
        account: AccountId,
        message: MessageId,
        original: &Readable,
        draft: &LocalDraft,
        password: Option<String>,
    ) -> Result<Vec<engine::AttachedFile>, MailError> {
        let shown = |id: &Option<String>| {
            draft
                .inline
                .iter()
                .any(|image| Some(&image.content_id) == id.as_ref())
        };
        let files: Vec<_> = original
            .message
            .attachments
            .iter()
            .filter(|file| !shown(&file.content_id))
            .collect();
        // A connection of its own, so the lists can go on reading.
        let mut store = Store::open(&self.place.0, &self.place.1)?;
        let mut contents = match files.iter().any(|file| !file.stored) {
            true => self.on_server(account, message, &original.message, &mut store, password)?,
            false => Vec::new(),
        }
        .into_iter();
        let mut kept = Vec::new();
        for file in files {
            let content = match file.stored {
                true => mail_mime::part_content(&original.raw, &file.part),
                false => contents.next(),
            }
            .ok_or(MailError::Gone)?;
            kept.push(engine::AttachedFile {
                path: String::new(),
                name: file.name.clone().unwrap_or_else(|| "Unnamed file".to_owned()),
                size: count(content.len()),
                kept: Some(store.keep_file(&file.content_type, content.as_slice())?),
            });
        }
        Ok(kept)
    }

    /// The attachments of email `message` that only its server has, in order.
    fn on_server(
        &self,
        account: AccountId,
        message: MessageId,
        original: &ParsedMessage,
        store: &mut Store,
        password: Option<String>,
    ) -> Result<Vec<Vec<u8>>, MailError> {
        let missing = original.attachments.iter().filter(|file| !file.stored);
        let (account, login) = self.login(account, password)?;
        let most = usize::try_from(WHOLE_MESSAGE_MAX).unwrap_or(usize::MAX);
        let fetching = async {
            let mut imap = login.connect().await?;
            let mut contents = Vec::new();
            let mut total = 0;
            for file in missing {
                let mut content = Vec::new();
                let part = (file.part.as_slice(), file.encoding);
                stream_part(&mut imap, store, message, part, |chunk| {
                    total += chunk.len();
                    if total > most {
                        return Err(engine::Error::TooLarge);
                    }
                    content.extend_from_slice(chunk);
                    Ok(())
                })
                .await?;
                contents.push(content);
            }
            Ok(contents)
        };
        runtime()
            .block_on(fetching)
            .map_err(|error| explain(&error, &account.host, account.port))
    }
}

#[uniffi::export]
impl Writing {
    /// The message as it stands, for a screen that opens on it.
    pub fn draft(&self) -> Result<Draft, MailError> {
        let written = self.lock();
        let draft = &written.draft;
        let answered = match draft.answers {
            Some((message, answer)) => {
                let original = self.mail.lock().message(message)?;
                original.map(|original| Answered {
                    kind: answer.into(),
                    sender: Person::of(original.envelope.from.first()),
                    date: original.envelope.date,
                    quoted: draft.quoted.trim().to_owned(),
                })
            }
            None => None,
        };
        let identity = written.identities.sending_from(&draft.from.email);
        let people = |addresses: &[Address]| {
            let people = addresses.iter().map(|address| Person::of(Some(address)));
            people.collect()
        };
        Ok(Draft {
            id: draft.id,
            from: Person::of(Some(&draft.from)),
            fields: DraftFields {
                to: people(&draft.to),
                cc: people(&draft.cc),
                bcc: people(&draft.bcc),
                subject: draft.subject.clone(),
                body: RichText::read(draft.text.as_str().to_owned(), &draft.written_html),
            },
            plain: draft.plain,
            signature: mail_mime::signature(draft.text.as_str(), &identity).to_owned(),
            answers: answered,
        })
    }

    pub fn state(&self) -> DraftState {
        self.lock().state()
    }

    /// Takes in what was changed and keeps it on the phone. Nothing changes once it was sent, closed or discarded.
    pub fn change(&self, fields: DraftFields) -> Result<DraftState, MailError> {
        let mut written = self.lock();
        if written.over {
            return Ok(written.state());
        }
        let before = written.draft.clone();
        let draft = &mut written.draft;
        draft.to = addresses(fields.to);
        draft.cc = addresses(fields.cc);
        draft.bcc = addresses(fields.bcc);
        draft.subject = fields.subject;
        draft.written_html = match draft.plain {
            true => String::new(),
            false => fields.body.html(),
        };
        draft.text = fields.body.text.into();
        written.behind |= written.draft != before;
        let mut store = self.mail.lock();
        if written.draft.recipients() != before.recipients() || written.draft.bcc != before.bcc {
            written.check_keys(&mut store)?;
        }
        if written.behind {
            written.keep(&mut store)?;
        }
        Ok(written.state())
    }

    /// The addresses it can be sent from.
    pub fn identities(&self) -> Vec<SendingIdentity> {
        identities::listed(&self.lock().identities)
    }

    /// Has it go out from the address `email` of the account, under that one's name and signature.
    pub fn send_from(&self, email: &str) -> Result<Draft, MailError> {
        {
            let mut written = self.lock();
            let mut store = self.mail.lock();
            let identities = account_in(&store, written.draft.account)?.identities;
            let identity = identities.with_email(email);
            let from = identity.map(engine::Identity::address);
            let from = from.ok_or_else(|| NotKept::NoLongerSends(email.to_owned()))?;
            if !written.over && written.draft.from != from {
                written.identities = identities;
                written.draft.from = from;
                written.check_keys(&mut store)?;
                written.keep(&mut store)?;
            }
        }
        self.draft()
    }

    /// Turns encryption, and signing with it, on or off: from now on the recipients' keys no longer decide it.
    pub fn set_encrypted(&self, on: bool) -> Result<DraftState, MailError> {
        let mut written = self.lock();
        let allowed = !on || compose::encrypt_offered(&written.keys);
        if !written.over && allowed {
            written.chosen = true;
            written.draft.encrypt = on;
            written.draft.sign = on && written.keys.own;
            written.keep(&mut self.mail.lock())?;
        }
        Ok(written.state())
    }

    /// Attaches a copy of the file at `path` as `name`. The app can delete its own afterwards.
    pub fn attach(&self, name: &str, path: &str) -> Result<DraftState, MailError> {
        let unreadable = |_| MailError::FileUnreadable {
            name: name.to_owned(),
        };
        let content = File::open(path).map_err(unreadable)?;
        let size = content.metadata().map_err(unreadable)?.len();
        if self.lock().draft.attachments_size().saturating_add(size) > FILES_MAX {
            return Err(MailError::FilesTooLarge {
                megabytes: FILES_MAX / 1_000_000,
            });
        }
        // A connection of its own, so that typing goes on being kept meanwhile.
        let mut store = Store::open(&self.mail.place.0, &self.mail.place.1)?;
        let id = store.keep_file(mail_mime::content_type(name), content)?;
        let mut written = self.lock();
        if written.over {
            return Err(MailError::Gone);
        }
        written.draft.attachments.push(engine::AttachedFile {
            path: String::new(),
            name: name.to_owned(),
            size,
            kept: Some(id),
        });
        written.keep(&mut store)?;
        Ok(written.state())
    }

    pub fn detach(&self, file: u64) -> Result<DraftState, MailError> {
        let mut written = self.lock();
        if !written.over {
            written.draft.attachments.retain(|of| of.kept != Some(file));
            written.keep(&mut self.mail.lock())?;
        }
        Ok(written.state())
    }

    /// Who `typed` may be the start of, without those the message goes to already.
    pub fn suggest(&self, typed: &str) -> Result<Vec<Suggestion>, MailError> {
        let written = self.lock();
        let mut store = self.mail.lock();
        let there = written.draft.recipients();
        let mut found = store.suggest(typed, SUGGESTED + there.len())?;
        found.retain(|address| {
            !there
                .iter()
                .any(|to| to.email.eq_ignore_ascii_case(&address.email))
        });
        found.truncate(SUGGESTED);
        let keys = openpgp::key_status(&mut store, &written.draft.from.email, &found);
        let suggestion = |address: Address| Suggestion {
            has_key: !keys.missing.contains(&address.email),
            person: Person::of(Some(&address)),
        };
        Ok(found.into_iter().map(suggestion).collect())
    }

    /// Who the message goes to, each with their key.
    pub fn recipients(&self) -> Vec<Recipient> {
        let written = self.lock();
        let store = self.mail.lock();
        let keys = &written.keys;
        let key = |address: &Address| {
            let email = &address.email;
            if !keys.missing.contains(email) {
                return RecipientKey::Ready;
            }
            if let Some((_, why)) = keys.unusable.iter().find(|(of, _)| of == email) {
                return RecipientKey::Unusable { why: why.to_string() };
            }
            match keys
                .unaccepted
                .contains(email)
                .then(|| sender_key(address, &store))
            {
                Some(Some(key)) => RecipientKey::NotInUse { key },
                _ => RecipientKey::Missing {
                    domain: email.rsplit('@').next().unwrap_or_default().to_owned(),
                },
            }
        };
        let recipient = |address: &Address| Recipient {
            person: Person::of(Some(address)),
            given: given(address).to_owned(),
            key: key(address),
        };
        written.going_to().iter().map(recipient).collect()
    }

    /// Whether the message waited to be sent until it was opened here: it isn't sent any more until it is handed
    /// over again. The user has to be told, unless they tapped Undo.
    pub fn taken_back(&self) -> bool {
        self.lock().taken_back
    }

    /// Looks at the recipients' keys again, after one was decided on.
    pub fn check_keys(&self) -> Result<DraftState, MailError> {
        let mut written = self.lock();
        if !written.over {
            let mut store = self.mail.lock();
            written.check_keys(&mut store)?;
            if written.kept {
                written.keep(&mut store)?;
            }
        }
        Ok(written.state())
    }

    /// Looks online for the keys of recipients Merle knows none for, when [`MailStore::set_find_keys`] allows it and
    /// each at most once a day. The app calls it once an address is typed to its end. Blocks on the network.
    pub fn look_for_keys(&self) -> Result<DraftState, MailError> {
        let unknown = self.lock().keys.unknown.clone();
        // On a connection of its own, as the network can take a while.
        let mut store = Store::open(&self.mail.place.0, &self.mail.place.1)?;
        if store.settings()?.find_keys {
            let due = openpgp::claim_lookups(&mut store, unknown, SystemTime::now());
            openpgp::find_claimed(&mut store, &client(), &due);
        }
        self.check_keys()
    }

    /// What to ask before the message is sent, on a screen that says whether it goes `encrypted`: a recipient taken
    /// in since may have turned that off. That is asked also once the user said to send it `as_it_is`.
    pub fn question(&self, encrypted: bool, as_it_is: bool) -> Option<String> {
        self.lock().question(encrypted, as_it_is)
    }

    /// Hands the message over to be sent, by the running sync once it is woken: `at` a time, or without one when
    /// [`MailStore::undo_seconds`] are over. Refused with [`MailError::CannotSend`] as long as something stops it,
    /// and when `at` has passed. Gives when it goes.
    #[uniffi::method(default(at = None))]
    pub fn send(&self, at: Option<SystemTime>) -> Result<SystemTime, MailError> {
        let mut written = self.lock();
        if written.over {
            return Err(MailError::Gone);
        }
        let mut store = self.mail.lock();
        // A key may have come or gone since the recipients were typed.
        written.look_up_keys(&mut store);
        if let Some(why) = written.stopped_by() {
            return Err(MailError::CannotSend { why });
        }
        written.keep(&mut store)?;
        let id = written.draft.id;
        let leaves = match at {
            Some(at) => {
                let at = to_come(at)?;
                store.schedule(id, at)?;
                at
            }
            None => {
                let undo = Duration::from_secs(store.undo_send_seconds()?.into());
                let leaves = whole_seconds(SystemTime::now() + undo);
                store.hand_over(id, Some(leaves))?;
                leaves
            }
        };
        self.mail.queued().remove(&id);
        written.over = true;
        Ok(leaves)
    }

    /// Ends the writing and leaves the message in Drafts, there and on the server; one with nothing in it is
    /// discarded. The running sync is woken to save it. True when it is in Drafts.
    pub fn put_away(&self) -> Result<bool, MailError> {
        let mut written = self.lock();
        if written.over || !(written.kept || written.behind) {
            written.over = true;
            return Ok(false);
        }
        let mut store = self.mail.lock();
        if written.behind {
            written.keep(&mut store)?;
        }
        let empty = written.is_empty();
        if empty {
            discard(&mut store, &written.draft)?;
        } else {
            save_to_server(&mut store, &written.identities, &written.draft)?;
        }
        written.over = true;
        Ok(!empty)
    }

    /// Deletes the message, here and on the server.
    pub fn discard(&self) -> Result<(), MailError> {
        let mut written = self.lock();
        if !written.over && written.kept {
            discard(&mut self.mail.lock(), &written.draft)?;
        }
        written.over = true;
        Ok(())
    }
}

impl Writing {
    fn lock(&self) -> MutexGuard<'_, Written> {
        self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Written {
    /// Looks up the recipients' keys and, unless the user chose, encrypts when they allow it.
    fn check_keys(&mut self, store: &mut Store) -> Result<(), MailError> {
        self.look_up_keys(store);
        if !self.chosen {
            let auto = store.settings()?.auto_encrypt;
            let protect = compose::protected_by_default(&self.keys, &self.typed_out(), auto);
            self.draft.encrypt = protect;
            self.draft.sign = protect && self.keys.own;
        }
        Ok(())
    }

    fn look_up_keys(&mut self, store: &mut Store) {
        let recipients = self.typed_out().recipients();
        self.keys = openpgp::key_status(store, &self.draft.from.email, &recipients);
    }

    /// The draft's headers without the addresses still being typed, which no key can be missing for.
    fn typed_out(&self) -> LocalDraft {
        let whole = |addresses: &[Address]| {
            let whole = addresses.iter().filter(|address| is_valid_email(&address.email));
            whole.cloned().collect()
        };
        LocalDraft {
            to: whole(&self.draft.to),
            cc: whole(&self.draft.cc),
            bcc: whole(&self.draft.bcc),
            encrypt: self.draft.encrypt,
            sign: self.draft.sign,
            ..LocalDraft::new(self.draft.id, self.draft.account, self.draft.from.clone())
        }
    }

    /// Everyone it goes to, each once.
    fn going_to(&self) -> Vec<Address> {
        let mut going_to: Vec<Address> = Vec::new();
        for address in self.typed_out().recipients() {
            if !going_to
                .iter()
                .any(|to| to.email.eq_ignore_ascii_case(&address.email))
            {
                going_to.push(address);
            }
        }
        going_to
    }

    /// Why it is encrypted or isn't.
    fn encryption(&self, notes: &[DraftNote]) -> String {
        let keys = &self.keys;
        let kind = if keys.smime { "certificate" } else { "key" };
        let going_to = self.going_to();
        if keys.missing.is_empty() && !going_to.is_empty() {
            return match (self.draft.encrypt, compose::encrypt_offered(keys)) {
                (true, _) => match notes.iter().find(|note| note.stops) {
                    Some(note) => note.words.clone(),
                    None => "Only the people it goes to can read it.".to_owned(),
                },
                (false, true) => format!("Everyone has a {kind}, so Merle can encrypt it."),
                (false, false) if keys.lapsed => {
                    "Your own key has expired or was revoked, so Merle can't encrypt.".to_owned()
                }
                (false, false) => "You need a key of your own before Merle can encrypt.".to_owned(),
            };
        }
        let rule = format!("Everyone needs a {kind} before Merle can encrypt.");
        let known = |email: &String| {
            keys.unaccepted.contains(email) || keys.unusable.iter().any(|(unusable, _)| unusable == email)
        };
        let without: Vec<&str> = going_to
            .iter()
            .filter(|to| keys.missing.contains(&to.email) && !known(&to.email))
            .map(given)
            .collect();
        match without.split_last() {
            None => rule,
            Some((one, [])) => format!("{rule} {one} has none that Merle knows."),
            Some((last, others)) => format!(
                "{rule} {} and {last} have none that Merle knows.",
                others.join(", ")
            ),
        }
    }

    fn keep(&mut self, store: &mut Store) -> Result<(), MailError> {
        self.behind = true;
        store.put_draft(&self.draft)?;
        self.behind = false;
        self.kept = true;
        self.saved = Some(SystemTime::now());
        Ok(())
    }

    /// Nothing the user wrote or attached is in it.
    fn is_empty(&self) -> bool {
        let draft = &self.draft;
        let addressed =
            draft.answers.is_none() && !(draft.recipients().is_empty() && draft.subject.trim().is_empty());
        draft.text.as_str().trim().is_empty() && draft.attachments.is_empty() && !addressed
    }

    fn stopped_by(&self) -> Option<String> {
        let notes = compose::key_notes(&self.typed_out(), &self.keys).lines;
        let stops = |(note, stops): (compose::Note, bool)| stops.then(|| note.to_string());
        compose::before_sending(&self.draft)
            .err()
            .map(|why| why.to_string())
            .or_else(|| notes.into_iter().find_map(stops))
    }

    fn question(&self, encrypted: bool, as_it_is: bool) -> Option<String> {
        let exposed = encrypted && !self.draft.encrypt && !self.chosen;
        if as_it_is && !exposed {
            return None;
        }
        let exposed = exposed.then(|| {
            let why = match self.keys.missing.is_empty() && !self.draft.bcc.is_empty() {
                true => "Bcc recipients can't read encrypted mail.".to_owned(),
                false => self.encryption(&[]),
            };
            format!("It won't be encrypted. {why}")
        });
        let question = |check| match check {
            Check::NoSubject => "It has no subject.",
            Check::ForgottenAttachment => "It mentions an attachment, and no file is attached.",
        };
        let checks = compose::before_sending(&self.draft).unwrap_or_default();
        let checks = checks.into_iter().map(|check| question(check).to_owned());
        let questions: Vec<_> = exposed.into_iter().chain(checks).collect();
        (!questions.is_empty()).then(|| questions.join(" "))
    }

    fn state(&self) -> DraftState {
        let notes = compose::key_notes(&self.typed_out(), &self.keys).lines;
        let mut notes: Vec<DraftNote> = notes
            .into_iter()
            .map(|(note, stops)| DraftNote {
                words: note.to_string(),
                stops,
            })
            .collect();
        if self.draft.attachments_size() > LARGE_ATTACHMENTS {
            notes.push(DraftNote {
                words: format!(
                    "Many mail servers refuse messages over {} MB, and these files are larger.",
                    LARGE_ATTACHMENTS / 1_000_000
                ),
                stops: false,
            });
        }
        DraftState {
            encrypted: self.draft.encrypt,
            can_encrypt: compose::encrypt_offered(&self.keys),
            encryption: self.encryption(&notes),
            notes,
            problem: self.stopped_by(),
            files: self.draft.attachments.iter().filter_map(file).collect(),
            blank: self.is_empty(),
            saved: self.saved,
        }
    }
}

impl From<AnswerKind> for Answer {
    fn from(kind: AnswerKind) -> Self {
        match kind {
            AnswerKind::Reply => Self::Reply,
            AnswerKind::ReplyAll => Self::ReplyAll,
            AnswerKind::Forward => Self::Forward,
        }
    }
}

impl From<Answer> for AnswerKind {
    fn from(answer: Answer) -> Self {
        match answer {
            Answer::Reply => Self::Reply,
            Answer::ReplyAll => Self::ReplyAll,
            Answer::Forward => Self::Forward,
        }
    }
}

/// Queues saving `draft` to its account's Drafts folder. One to be encrypted stays on the phone, and what was saved
/// before it was is deleted there.
pub(crate) fn save_to_server(
    store: &mut Store,
    identities: &Identities,
    draft: &LocalDraft,
) -> Result<(), MailError> {
    if draft.encrypt {
        return Ok(store.delete_draft_saves(draft.account, draft.id)?);
    }
    let save = draft_save(identities, draft, Some(store)).map_err(|error| MailError::Store {
        reason: error.source.to_string(),
    })?;
    store.queue(draft.account, &save)?;
    Ok(store.draft_queued_for_server(draft)?)
}

pub(crate) fn discard(store: &mut Store, draft: &LocalDraft) -> Result<(), MailError> {
    store.remove_draft(draft.id)?;
    Ok(store.delete_draft_saves(draft.account, draft.id)?)
}

/// Email `message`, decrypted, with what it says of its protection.
pub(crate) fn readable(store: &mut Store, message: MessageId) -> Result<Readable, MailError> {
    let stored = store.message(message)?.ok_or(MailError::Gone)?;
    let raw = store.body(message)?.ok_or(MailError::NotHereYet)?;
    let from = stored.envelope.from.first();
    Ok(openpgp::read(raw, from, stored.envelope.date, store))
}

fn addresses(people: Vec<Person>) -> Vec<Address> {
    let address = |person: Person| Address {
        name: (person.name != person.email).then_some(person.name),
        email: person.email,
    };
    people.into_iter().map(address).collect()
}

/// The first of someone's names: "Paola" of "Paola Conti". The whole of one written "Conti, Paola", and the address
/// of someone without one.
fn given(address: &Address) -> &str {
    let name = address
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    match name {
        Some(name) if name.contains(',') => name,
        Some(name) => name.split_whitespace().next().unwrap_or(name),
        None => &address.email,
    }
}

/// `time` rounded up to a whole second, as the store keeps it.
fn whole_seconds(time: SystemTime) -> SystemTime {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    UNIX_EPOCH + Duration::from_secs(since.as_secs() + u64::from(since.subsec_nanos() > 0))
}

fn file(file: &engine::AttachedFile) -> Option<DraftFile> {
    Some(DraftFile {
        id: file.kept?,
        name: file.name.clone(),
        size: file.size,
    })
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use engine::{Action, KeyOrigin};
    use mail_pgp::PublicKey;
    use mail_pgp::testing::TestKey;
    use tempfile::TempDir;

    use super::*;
    use crate::{FolderRole, KeyDecision, Look, Mark};

    #[test]
    fn a_message_sent_again_can_wait_for_the_server_again() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("mail.db");
        let store = Arc::new(MailStore::open(path.to_str().unwrap(), vec![7; 32]).unwrap());
        store.add_sample_mail(1).unwrap();
        let writing = store.clone().write(store.accounts().unwrap()[0].id).unwrap();
        let mut fields = writing.draft().unwrap().fields;
        fields.to = vec![Person::of(Some(&Address {
            name: None,
            email: "nora@example.org".into(),
        }))];
        writing.change(fields).unwrap();
        let draft = writing.draft().unwrap().id;
        store.queued().insert(draft);
        writing.send(None).unwrap();
        assert!(!store.queued().contains(&draft));
        store.queued().insert(draft);
        store.send_at(draft, None).unwrap();
        assert!(!store.queued().contains(&draft));
    }

    #[test]
    fn a_reply_gone_on_with_or_saved_later_keeps_the_images_of_its_quote() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("mail.db");
        let mail = Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap());
        mail.add_sample_mail(1).unwrap();
        let account = mail.lock().accounts().unwrap().remove(0);
        let folders = mail.folders().unwrap();
        let inbox = folders
            .iter()
            .find(|folder| folder.role == FolderRole::Inbox)
            .unwrap()
            .id;
        let thread = mail.conversations(inbox, None).unwrap()[0].id;
        let message = mail.conversation(inbox, thread).unwrap().messages[0].id;
        let kept = {
            let mut store = mail.lock();
            let from = Address {
                name: None,
                email: account.username.clone(),
            };
            let reply = LocalDraft {
                answers: Some((MessageId(message), Answer::Reply)),
                quoted_html: "<img src=\"cid:logo@x\">".to_owned(),
                inline: vec![engine::InlineImage {
                    content_id: "logo@x".to_owned(),
                    name: "logo.png".to_owned(),
                    content_type: "image/png".to_owned(),
                    data: b"png".as_slice().into(),
                }],
                ..LocalDraft::new(store.next_draft_id(), account.id, from)
            };
            store.put_draft(&reply).unwrap();
            let owed = store.drafts_owed().unwrap();
            assert!(crate::session::save_owed(&mut store, &account, &owed));
            assert!(store.drafts_owed().unwrap().is_empty());
            let queued = store.next_action(account.id).unwrap().unwrap();
            let Action::AppendDraft { message, .. } = queued.action else {
                panic!("{queued:?}");
            };
            assert_eq!(mail_mime::parse(&message).attachments.len(), 1);
            reply
        };

        let again = mail.clone().answer(message, AnswerKind::Reply, None).unwrap();
        let mut fields = again.draft().unwrap().fields;
        fields.subject = "Proofs".to_owned();
        again.change(fields).unwrap();
        let changed = mail.lock().draft(kept.id).unwrap().unwrap();
        assert_eq!(
            (changed.subject.as_str(), changed.inline),
            ("Proofs", kept.inline)
        );
    }

    #[test]
    fn formatted_text_is_saved_as_html_with_plain_text_beside_it() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("mail.db");
        let mail = Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap());
        mail.add_sample_mail(1).unwrap();
        let account = mail.accounts().unwrap()[0].id;
        let writing = mail.clone().write(account).unwrap();
        let mut fields = writing.draft().unwrap().fields;
        fields.body = RichText {
            text: "2 * 3 * 4\n• the map".to_owned(),
            marks: vec![Mark {
                start: 16,
                end: 19,
                look: Look::Link {
                    address: "https://example.org/map".to_owned(),
                },
            }],
        };
        writing.change(fields).unwrap();
        writing.put_away().unwrap();
        let queued = mail.lock().next_action(AccountId(account)).unwrap().unwrap();
        let Action::AppendDraft { message, .. } = queued.action else {
            panic!("{queued:?}");
        };
        let sent = mail_mime::parse(&message);
        assert_eq!(
            sent.text.unwrap().trim_end().replace("\r\n", "\n"),
            "2 * 3 * 4\n• the map"
        );
        let html = sent.html.unwrap();
        for part in [
            "<div>2 * 3 * 4</div>",
            "<ul><li>the <a href=\"https://example.org/map\">map</a></li></ul>",
        ] {
            assert!(html.contains(part), "{html}");
        }
    }
    #[test]
    fn a_found_key_waits_for_a_yes_and_an_expired_one_says_so() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("mail.db");
        let mail = Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap());
        mail.add_sample_mail(1).unwrap();
        let found = |email: &str, key: PublicKey| {
            let key = key.to_bytes().unwrap();
            mail.lock().keep_found_key(email, &key, KeyOrigin::Wkd).unwrap();
        };
        found("ada@example.org", TestKey::new(&["ada@example.org"]).public_key());
        let expired = TestKey::new(&["tomas@example.net"]).certify(1, Some(1));
        found("tomas@example.net", expired.public_key());

        let account = mail.accounts().unwrap()[0].id;
        let writing = mail.clone().write(account).unwrap();
        let mut fields = writing.draft().unwrap().fields;
        fields.to = typed_people(Vec::new(), "ada@example.org, tomas@example.net", true).people;
        writing.change(fields).unwrap();
        let key = |of: usize| writing.recipients().remove(of).key;
        assert_eq!(
            key(1),
            RecipientKey::Unusable {
                why: "has expired".to_owned()
            }
        );
        let RecipientKey::NotInUse { key: hers } = key(0) else {
            panic!("{:?}", key(0));
        };
        mail.decide_key(&hers.email, hers.fingerprint, KeyDecision::Accepted)
            .unwrap();
        writing.check_keys().unwrap();
        assert_eq!(key(0), RecipientKey::Ready);
    }
}
