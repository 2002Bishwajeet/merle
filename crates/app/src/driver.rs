//! Scripted, headless runs of the real `Inbox` that end in screenshots (#11, #13).
//!
//! GPUI Kit's own driver (`gpui-kit/driver`) is not in the published 0.13.0, so this is the
//! subset the UI checks need, with the same command names. It renders offscreen through
//! GPUI's WGPU headless renderer (Mesa lavapipe works without a GPU). Commands come one per
//! line on stdin, each gets a one-line JSON reply, and the exit code is 1 if any failed:
//!
//! ```text
//! open gallery        open the component gallery (or `open inbox`) and drive that window
//! resize 900x700      reopen the inbox in a window of that size
//! seed 10000          add a demo account: that many generated messages and five newsletters
//! deliver photos      put a message with photos and other files attached atop the last demo Inbox
//! deliver invitation    put an invitation to a meeting atop the last demo Inbox, as Google sends it
//! deliver invitation-update  put the same meeting at another time atop it
//! deliver invitation-cancel  put that it is cancelled atop it
//! deliver undownloaded  put a message whose body isn't downloaded atop the last demo Inbox
//! deliver missing-key  have the last account come from Homebase, and mail to a key only Homebase has atop its Inbox
//! deliver encrypted    put a message encrypted with the key `own-key` gave atop the last demo Inbox
//! deliver people      put mail from people with photos atop the last demo Inbox: Inès's is in her key, Nora's from gravatar.com, and Hugo and Paola have none
//! categorise          put a promotion and a social network's mail in the last demo Inbox, and file all mail under categories
//! tab Choir           add a tab of the user's own with that name
//! agent-send          have an agent ask to send a message from the first account, as over MCP
//! update-ready 0.4.0  show that version as downloaded and ready to install on restart
//! update-checked      show a check for updates that just found none (or that `failed`)
//! progress INBOX 3120 5040  report the newest account's sync that far through that mailbox
//! synced              report the newest account's sync done
//! key j 10            press a key, optionally repeated before the next frame
//! type from:ada       type text into whatever has focus
//! click add-account   click the element with that id, or a sidebar row as `alice@x.org/Archive`
//! drag row:2 alice@x.org/Archive  drag the third row of the list (or `message:<stored id>`) onto an element
//! hold row:2 more-tabs  press on the third row and carry it over that element, the button still down
//! hover archive       move the pointer over the element with that id
//! expect undo         fail unless the element with that id shows
//! expect-absent undo  fail while the element with that id shows (or `expect-gone undo`)
//! expect-label row:0 Lunch on Friday  fail unless that element's label has that text
//! expect-translated   fail while an element has, or selectable text is, one of our texts in English
//! expect-text trust-line Encrypted  fail unless a text component or `.test_text` paints that text in that element
//! send-now            end the undo-send window of the mail waiting it out, and send it
//! scroll all/Inbox 400  scroll what is under that element down 400 px (up when negative)
//! drop compose a.png  drop that file, relative to the working directory, on the element with that id
//! wait 500            advance the clock 500 ms, so animations and timers run
//! wait-idle 60000     wait, in real time, until sync, downloads and rendering are done
//! appearance dark     switch the theme to light, dark or dusk
//! text-size largest   set the text size (smaller, default, larger, large or largest)
//! language en-XA      show the app in that language (en-XA is the made-up one that finds untranslated texts)
//! own-key expired     give the last account a key (not-backed-up, backed-up, expires, expired, cant-encrypt or other-address), or a certificate
//! other-keys 210      keep keys and certificates for that many people who wrote to the last demo account, one of whom sent a new key
//! status offline      show the last account offline (or syncing, in-use, refused, no-password, stopped)
//! failing-for 4320    move the start of the last account's trouble that many minutes back
//! photo etching       drop a picture (or `text`, which is none) on the circle of the photo dialog
//! import thunderbird  drop a folder with the made-up mail of another app on the window
//! import contacts     put made-up contacts in the address book, as from a file
//! google etching      have the last account signed in with Google, with that picture as its photo (or `none`)
//! gravatar etching    have gravatar.com answer for the last account with that picture (or with `none`)
//! body failed         show the open message's body failed to download (or fetching), if it isn't here
//! screenshot out.png  save the window as a PNG
//! notification-click 1  open UID 1 of the first account's Inbox, as a click on its notification does
//! close               close the window
//! ```
//!
//! With [`MODE_VARIABLE`] set to `window` the app runs as it does for a user, and takes the commands
//! `key`, `type`, `click`, `expect` and `close` for its window ([`listen`]).
//!
//! `GPUI_KIT_DRIVER_SIZE=1280x800` sets the window size (the default) at scale factor 1. The
//! profile is `$RUST_MAIL_HOME`, or a temporary directory, with passwords kept in memory, the
//! local mail fixture's (`scripts/fixture/`) already among them, TLS that trusts the fixture, and
//! the fixture's accounts submitting mail to its SMTP server.
#![allow(clippy::print_stdout)] // guard: the driver answers each command on stdout

use std::io::BufRead as _;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use engine::autoconfig::{self, Net, Unanswered};
use engine::oauth::Client;
use engine::{
    Acceptance, AccountId, Address, Appearance, Envelope, Flags, Identity, JunkStore as _, LocalDraft,
    MailKey, MailboxRole, MessageSummary, SenderPhotos, Settings, SyncEvent, TextSize, Uid,
};
use gpui_kit::MouseButton;
use gpui_kit::base::Root;
use gpui_kit::base::test_support::{snapshots, texts};
use gpui_kit::component::Theme;
use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Entity, ExternalPaths, FileDropEvent, HeadlessAppContext,
    InputEvent as _, KeyUpEvent, Keystroke, Pixels, Point, ScrollDelta, SharedString, Size, Window, point,
    px, size,
};
use mail_mime::Draft;
use mail_pgp::testing::{Subkey, TestKey, day};
use mail_service::smime;
use mail_smime::testing::Ca;
use mail_store::Store;
use tempfile::TempDir;

use crate::assets::Print;
use crate::fake_homebase::{FakeHomebase, REPLACED};
use crate::gallery::Gallery;
use crate::mail::{AccountState, Status};
use crate::openpgp::{Keys, outgoing};
use crate::photo::sender_png;
use crate::profile::{HOME_VARIABLE, Profile};
use crate::texts::{LANGUAGES, english_among};
use crate::{Body, Inbox, Mail, demo, theme};

/// Set to `stdin` to run the driver instead of the app, or to [`WINDOW_MODE`].
const MODE_VARIABLE: &str = "GPUI_KIT_DRIVER";
const WINDOW_MODE: &str = "window";
const SIZE_VARIABLE: &str = "GPUI_KIT_DRIVER_SIZE";
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_POLL: Duration = Duration::from_millis(50);

/// The element `spec` names: `message:<id>` for a message row, an element's id, without its number
/// when it ends in one (`message-body`), or a sidebar row as `account/Mailbox`.
pub(crate) fn element(window: &Window, spec: &str) -> Option<ElementId> {
    if let Some(id) = spec
        .strip_prefix("message:")
        .and_then(|id| id.parse::<u64>().ok())
    {
        return Some(("message", id).into());
    }
    let id = ElementId::from(SharedString::from(spec.to_owned()));
    if !window.find_all(id.clone()).is_empty() {
        return Some(id);
    }
    let row = window.find_all("sidebar-item").into_iter().find_map(|item| {
        let row = item
            .path()
            .iter()
            .find(|part| matches!(part, ElementId::NamedChild(named, _) if **named == id))?;
        Some(row.clone())
    });
    row.or_else(|| {
        snapshots(window).iter().find_map(|numbered| {
            let last = numbered.path().last()?;
            matches!(last, ElementId::NamedInteger(name, _) if **name == *spec).then(|| last.clone())
        })
    })
}

/// Drops `file`, dragged in from another app, on the element with the id `target`.
fn drop_file(window: &mut Window, target: &str, file: PathBuf, cx: &mut gpui_kit::App) -> Result<(), String> {
    let position = window
        .try_find(SharedString::from(target.to_owned()))
        .ok_or_else(|| format!("drop: no element {target:?}"))?
        .bounds()
        .center();
    drop_file_at(window, position, file, cx);
    Ok(())
}

/// Drops `file`, dragged in from another app, at `position` in the window.
fn drop_file_at(window: &mut Window, position: Point<Pixels>, file: PathBuf, cx: &mut gpui_kit::App) {
    let paths = ExternalPaths(vec![file].into());
    window.dispatch_event(FileDropEvent::Entered { position, paths }.to_platform_input(), cx);
    window.render_frame(cx);
    window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
}

fn visible(window: &Window, spec: &str) -> Vec<ElementSnapshot> {
    element(window, spec)
        .map_or_default(|id| window.find_all(id))
        .into_iter()
        .filter(ElementSnapshot::visible)
        .collect()
}

/// The element `command` puts the pointer on, whose centre must take it: an error when it is
/// hidden, disabled or under a menu, a dialog or a toast. A dialog fading out still counts, since
/// nothing fades until the script waits.
fn target(window: &Window, command: &str, spec: &str) -> Result<ElementId, String> {
    let id = element(window, spec).ok_or_else(|| format!("{command}: no element {spec:?}"))?;
    let found = match &window.find_all(id.clone())[..] {
        [] => return Err(format!("{command}: no element {spec:?}")),
        [found] => found.clone(),
        many => return Err(format!("{command}: {} elements are {spec:?}", many.len())),
    };
    if !found.visible() {
        return Err(format!("{command}: {spec:?} is out of view"));
    }
    let at = found.bounds().center();
    let here: Vec<_> = snapshots(window)
        .into_iter()
        .filter(|element| element.visible() && element.bounds().contains(&at))
        .collect();
    if here
        .iter()
        .any(|element| element.disabled() == Some(true) && element.path().starts_with(found.path()))
    {
        return Err(format!("{command}: {spec:?} is disabled"));
    }
    let cover = here
        .iter()
        .filter(|element| element.path().last().is_some_and(floats))
        .max_by_key(|element| layer(element.path()))
        .filter(|cover| layer(cover.path()) > layer(found.path()));
    match cover {
        Some(cover) => Err(format!(
            "{command}: {spec:?} is covered by {}",
            called(window, cover)
        )),
        None => Ok(id),
    }
}

/// Whether the element `id` paints over the page it is opened from.
fn floats(id: &ElementId) -> bool {
    matches!(id, ElementId::Name(name) if matches!(&**name, "dialog" | "notification")) || is_menu(id)
}

fn is_menu(id: &ElementId) -> bool {
    matches!(id, ElementId::Name(name)
        if matches!(&**name, "popup-menu" | "submenu") || name.ends_with("-suggestions"))
}

/// How high the element at `path` paints: toasts over dialogs, a later dialog over an earlier one,
/// and a menu over what opened it.
fn layer(path: &[ElementId]) -> (bool, Option<u64>, usize) {
    let toast = path
        .iter()
        .any(|id| matches!(id, ElementId::Name(name) if &**name == "notification"));
    let dialog = path.iter().find_map(|id| match id {
        ElementId::NamedInteger(name, number) if &**name == "dialog-instance" => Some(*number),
        _ => None,
    });
    (toast, dialog, path.iter().filter(|id| is_menu(id)).count())
}

fn called(window: &Window, element: &ElementSnapshot) -> String {
    let id = element.path().last().map_or_default(ToString::to_string);
    match label(window, element) {
        label if label.is_empty() => format!("the {id}"),
        label => format!("the {id} {label:?}"),
    }
}

/// The accessibility label of `element`, or of the outermost thing in it that has one.
fn label(window: &Window, element: &ElementSnapshot) -> String {
    if let Some(label) = element.label() {
        return label.to_owned();
    }
    snapshots(window)
        .into_iter()
        .filter(|inner| inner.label().is_some() && inner.path().starts_with(element.path()))
        .min_by_key(|inner| {
            (
                inner.path().len(),
                inner.bounds().origin.y,
                inner.bounds().origin.x,
            )
        })
        .and_then(|inner| inner.label().map(ToOwned::to_owned))
        .unwrap_or_default()
}

/// Our own texts that show in English: what an element is called or asks for, and selectable text,
/// the only drawn text GPUI Kit records.
/// What a message says, which may be any of them, is left out.
fn english_shown(window: &Window) -> Vec<String> {
    let in_mail = |path: &[ElementId]| {
        path.iter()
            .any(|part| matches!(part, ElementId::NamedInteger(name, _) if **name == *"message-body"))
    };
    let said = snapshots(window)
        .into_iter()
        .filter(|element| element.visible() && !in_mail(element.path()))
        .flat_map(|element| {
            [element.label(), element.description(), element.placeholder()]
                .map(|said| said.map(str::to_owned))
        })
        .flatten();
    let painted = texts(window)
        .into_iter()
        .filter(|text| text.visible() && !in_mail(text.path()))
        .map(|text| text.text().to_owned());
    english_among(said.chain(painted))
}

/// The texts painted in `element`, but for those scrolled out of view.
fn painted(window: &Window, element: &ElementSnapshot) -> Vec<String> {
    texts(window)
        .iter()
        .filter(|text| text.visible() && text.path().starts_with(element.path()))
        .map(|text| text.text().to_owned())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Inbox,
    Gallery,
}

/// A body still to come that `body` shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Waiting {
    Fetching,
    Failed,
}

#[derive(Debug, PartialEq)]
enum Command {
    Open(View),
    Resize(Size<Pixels>),
    Seed(usize),
    Deliver(&'static [u8]),
    Announce(&'static [u8]),
    Categorise,
    Tab(String),
    AgentSend,
    UpdateReady(String),
    UpdateChecked {
        failed: bool,
    },
    Progress {
        mailbox: String,
        done: usize,
        total: usize,
    },
    Synced,
    Key {
        key: String,
        count: usize,
    },
    Type(String),
    Click(String),
    Drag {
        from: String,
        to: String,
    },
    /// A `Drag` that isn't let go.
    Hold {
        from: String,
        to: String,
    },
    Hover(String),
    Expect(String),
    ExpectAbsent(String),
    ExpectLabel {
        target: String,
        text: String,
    },
    ExpectTranslated,
    ExpectText {
        target: String,
        text: String,
    },
    SendNow,
    Scroll {
        target: String,
        pixels: f32,
    },
    Drop {
        target: String,
        path: PathBuf,
    },
    Wait(Duration),
    WaitIdle(Duration),
    Appearance(Appearance),
    TextSize(TextSize),
    Language(&'static str),
    OwnKey(OwnKey),
    OtherKeys(u32),
    DeliverEncrypted,
    DeliverPeople,
    DeliverMissingKey,
    Status(Status),
    FailingFor(Duration),
    Photo(&'static [u8]),
    ImportThunderbird,
    ImportContacts,
    Google(Option<&'static [u8]>),
    Gravatar(Option<&'static [u8]>),
    Body(Waiting),
    Screenshot(PathBuf),
    NotificationClick(u32),
    Close,
}

/// What the `own-key` command gives an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnKey {
    NotBackedUp,
    BackedUp,
    Expires,
    Expired,
    CannotEncrypt,
    OtherAddress,
    Certificate,
}

/// Keeps what `own` says for `email` in `store`, with the dates it takes for that to be so today.
fn keep_own_key(own: OwnKey, email: &str, store: &mut Store) -> Result<(), String> {
    let today = SystemTime::now()
        .duration_since(day(0))
        .ok()
        .and_then(|since| u32::try_from(since.as_secs() / (24 * 60 * 60)).ok())
        .ok_or("own-key: today is out of range")?;
    let key = TestKey::new(&[email]);
    let key = match own {
        OwnKey::NotBackedUp | OwnKey::BackedUp => key,
        OwnKey::Expires => key.certify(1, Some(today + 20)),
        OwnKey::Expired => key.certify(1, Some(today - 25)),
        OwnKey::CannotEncrypt => key.revoke_subkey(Subkey::Encryption, 1),
        OwnKey::OtherAddress => TestKey::new(&["ada@example.net"]),
        OwnKey::Certificate => {
            let identity = Ca::new("Example CA").issue(email);
            let chain = identity.chain_der().map_err(|error| error.to_string())?;
            return store
                .save_smime_identity(&identity.certificate().fingerprint(), identity.key_der(), &chain)
                .map_err(|error| error.to_string());
        }
    };
    let key = key.save(&mut Keys(store));
    if own == OwnKey::BackedUp {
        let held = key.to_bytes().map_err(|error| error.to_string())?;
        store
            .record_key_backup(&key.fingerprint().0, &held)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Puts mail from the people of [`demo::FACES`] and one more atop the last Inbox of `store`, newest last:
/// Inès's photo is in her key, Nora's is what gravatar.com had, and Hugo and Paola have none.
fn deliver_people(store: &mut Store) -> Result<(), Box<dyn std::error::Error>> {
    const TRIP: &str = "Lisbon in March";
    const MAIL: [(&str, &str, &str, &str); 5] = [
        (
            "Hugo Brandt",
            "hugo@example.org",
            "A date for the roof repair",
            "They need the ladder from your side.",
        ),
        (
            "Nora Lindqvist",
            "nora@example.org",
            TRIP,
            "Is anyone still up for Lisbon? I have the second week of March.",
        ),
        (
            "Paola Conti",
            "paola@example.org",
            TRIP,
            "Three real beds! Book it. I'll pay you back on Friday.",
        ),
        (
            "Nora Lindqvist",
            "nora@example.org",
            TRIP,
            "Booked, from the 9th to the 14th. The night train is back, so we could skip the flight.",
        ),
        (
            "Inès Laurent",
            "ines@example.org",
            "Keys to the flat on rue Lepic",
            "The spare keys are with Madame Roy, on the ground floor.",
        ),
    ];
    let account = store.accounts()?.pop().ok_or("seed a demo account first")?.id;
    let mut from_nora = None;
    for (at, (name, email, subject, text)) in MAIL.into_iter().enumerate() {
        let answers = match subject {
            TRIP => "References: <lisbon@example.org>\r\n",
            _ => "",
        };
        let raw = format!(
            "From: {name} <{email}>\r\nTo: demo1@example.org\r\nSubject: {subject}\r\n\
             Message-ID: <people{at}@example.org>\r\n{answers}\
             Content-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
        );
        let id = demo::deliver(store, raw.as_bytes())?;
        from_nora = id.filter(|_| name.starts_with("Nora")).or(from_nora);
    }
    store.junk_wanted(account)?;
    let [(ines, in_key), (nora, on_gravatar), _] = demo::FACES;
    let key = TestKey::new(&[ines]).with_photo(in_key).public_key();
    store.import_public_key(ines, &key.to_bytes()?)?;
    let address = Address {
        name: None,
        email: nora.into(),
    };
    let now = SystemTime::now();
    store.record_sent("people@example.org", &[address], now)?;
    if store.claim_sender_photo(from_nora.ok_or("nothing came from Nora")?, nora, now)? {
        store.keep_sender_photo(nora, sender_png(on_gravatar).as_deref(), now)?;
    }
    Ok(())
}

/// Keeps keys and certificates of `people` in `store`, who wrote to its last account: the first sent a new
/// key since the user accepted theirs, the second's is checked, the third has only a certificate and the
/// fourth both.
fn keep_other_keys(people: u32, store: &mut Store) -> Result<(), Box<dyn std::error::Error>> {
    const NAMED: [(&str, &str); 4] = [
        ("Hugo Brandt", "hugo@example.org"),
        ("Inès Laurent", "ines@example.org"),
        ("Marek Novák", "marek@example.org"),
        ("Théo Marchand", "theo@example.org"),
    ];
    let account = store.accounts()?.pop().ok_or("seed a demo account first")?.id;
    let inbox = store
        .mailboxes(account)?
        .into_iter()
        .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
        .ok_or("the account has no Inbox")?
        .0;
    let offer = |store: &mut Store, email: &str, sent| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let key = TestKey::new(&[email]).public_key().to_bytes()?;
        store.collect_autocrypt_key(email, &key, sent)?;
        Ok(key)
    };
    let ca = Ca::new("Example CA");
    for (at, before) in (0..people).zip((0..people).rev()) {
        let (name, email) = usize::try_from(at).ok().and_then(|at| NAMED.get(at)).map_or_else(
            || {
                (
                    format!("Person {}", at + 1),
                    format!("person{}@example.org", at + 1),
                )
            },
            |&(name, email)| (name.to_owned(), email.to_owned()),
        );
        let sent = day(2_000) + Duration::from_secs(60 * 60) * before;
        let message = MessageSummary {
            uid: Uid::new(1_000_000 + at).ok_or("no such UID")?,
            flags: Flags::default(),
            envelope: Envelope {
                from: vec![Address {
                    name: Some(name),
                    email: email.clone(),
                }],
                date: Some(sent),
                subject: Some("My key".into()),
                ..Envelope::default()
            },
            modseq: None,
        };
        store.add_messages(inbox, &[message])?;
        match at {
            0 => {
                let accepted = offer(store, &email, sent)?;
                store.set_acceptance(&email, &accepted, Acceptance::Accepted)?;
                offer(store, &email, sent + Duration::from_secs(60))?;
            }
            1 => {
                let checked = offer(store, &email, sent)?;
                store.set_acceptance(&email, &checked, Acceptance::Verified)?;
            }
            2 => smime::keep(store, &email, ca.issue(&email).certificate())?,
            3 => {
                offer(store, &email, sent)?;
                smime::keep(store, &email, ca.issue(&email).certificate())?;
            }
            _ => {
                offer(store, &email, sent)?;
            }
        }
    }
    Ok(())
}

/// A message `email` writes to itself, encrypted with its own key in `store`.
fn encrypted(email: &str, store: &mut Store) -> Result<Vec<u8>, String> {
    let ada = Identity {
        name: Some("Ada Lovelace".into()),
        email: email.into(),
        reply_to: None,
        signature: String::new(),
    };
    let from = Address {
        name: ada.name.clone(),
        email: ada.email.clone(),
    };
    let draft = Draft {
        to: vec![from.clone()],
        subject: "The spare key".into(),
        text: "It is under the third flowerpot from the left.".into(),
        ..Draft::new(&ada)
    };
    let local = LocalDraft {
        to: draft.to.clone(),
        encrypt: true,
        sign: true,
        ..LocalDraft::new(1, AccountId(1), from)
    };
    outgoing(store, &draft, &local).map_err(|error| format!("deliver: {error}"))
}

/// `None` for blank lines and `#` comments.
fn parse(line: &str) -> Result<Option<Command>, String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let (name, argument) = line.split_once(' ').unwrap_or((line, ""));
    let argument = argument.trim();
    let milliseconds = |name: &str| {
        argument
            .parse()
            .map(Duration::from_millis)
            .map_err(|_| format!("{name}: expected milliseconds, got {argument:?}"))
    };
    let command = match name {
        "key" => {
            let (key, count) = argument.split_once(' ').unwrap_or((argument, "1"));
            let count = count
                .trim()
                .parse()
                .map_err(|_| format!("key: bad count {count:?}"))?;
            if key.is_empty() {
                return Err("key: missing key".into());
            }
            Command::Key {
                key: key.into(),
                count,
            }
        }
        "seed" => Command::Seed(
            argument
                .parse()
                .map_err(|_| format!("seed: expected a message count, got {argument:?}"))?,
        ),
        "categorise" => Command::Categorise,
        "tab" if !argument.is_empty() => Command::Tab(argument.into()),
        "tab" => return Err("tab: missing name".into()),
        "agent-send" => Command::AgentSend,
        "update-ready" if !argument.is_empty() => Command::UpdateReady(argument.into()),
        "update-ready" => return Err("update-ready: missing version".into()),
        "update-checked" => Command::UpdateChecked {
            failed: match argument {
                "" => false,
                "failed" => true,
                other => return Err(format!("update-checked: unknown end {other:?}")),
            },
        },
        "progress" => match argument.split_whitespace().collect::<Vec<_>>()[..] {
            [mailbox, done, total] => match (done.parse(), total.parse()) {
                (Ok(done), Ok(total)) => Command::Progress {
                    mailbox: mailbox.into(),
                    done,
                    total,
                },
                _ => return Err(format!("progress: bad counts in {argument:?}")),
            },
            _ => return Err("progress: expected a mailbox, the messages stored and their total".into()),
        },
        "synced" => Command::Synced,
        "deliver" => match argument {
            "photos" => Command::Deliver(demo::PHOTOS),
            "invitation" => Command::Deliver(demo::INVITATION),
            "invitation-update" => Command::Deliver(demo::INVITATION_UPDATE),
            "invitation-cancel" => Command::Deliver(demo::INVITATION_CANCELLED),
            "undownloaded" => Command::Announce(demo::UNDOWNLOADED),
            "encrypted" => Command::DeliverEncrypted,
            "people" => Command::DeliverPeople,
            "missing-key" => Command::DeliverMissingKey,
            _ => {
                return Err(format!(
                    "deliver: expected photos, invitation, invitation-update, invitation-cancel, undownloaded, missing-key, encrypted or people, got {argument:?}"
                ));
            }
        },
        "type" if !argument.is_empty() => Command::Type(argument.into()),
        "type" => return Err("type: missing text".into()),
        "click" if !argument.is_empty() => Command::Click(argument.into()),
        "click" => return Err("click: missing element id".into()),
        "drag" => match argument.split_once(' ') {
            Some((from, to)) if !to.trim().is_empty() => Command::Drag {
                from: from.into(),
                to: to.trim().into(),
            },
            _ => return Err("drag: expected the element to drag and the one to drop it on".into()),
        },
        "hold" => match argument.split_once(' ') {
            Some((from, to)) if !to.trim().is_empty() => Command::Hold {
                from: from.into(),
                to: to.trim().into(),
            },
            _ => return Err("hold: expected the element to drag and the one to carry it over".into()),
        },
        "hover" if !argument.is_empty() => Command::Hover(argument.into()),
        "hover" => return Err("hover: missing element id".into()),
        "expect" if !argument.is_empty() => Command::Expect(argument.into()),
        "expect" => return Err("expect: missing element id".into()),
        "expect-absent" | "expect-gone" if !argument.is_empty() => Command::ExpectAbsent(argument.into()),
        "expect-absent" | "expect-gone" => return Err(format!("{name}: missing element id")),
        "expect-label" | "expect-text" => {
            let (target, text) = argument
                .split_once(' ')
                .map(|(target, text)| (target.to_owned(), text.trim().to_owned()))
                .ok_or_else(|| format!("{name}: expected an element id and text"))?;
            match name {
                "expect-label" => Command::ExpectLabel { target, text },
                _ => Command::ExpectText { target, text },
            }
        }
        "expect-translated" => Command::ExpectTranslated,
        "send-now" => Command::SendNow,
        "scroll" => match argument
            .split_once(' ')
            .map(|(target, pixels)| (target, pixels.trim().parse()))
        {
            Some((target, Ok(pixels))) => Command::Scroll {
                target: target.into(),
                pixels,
            },
            _ => return Err("scroll: expected an element id and pixels".into()),
        },
        "drop" => match argument.split_once(' ') {
            Some((target, path)) if !path.trim().is_empty() => Command::Drop {
                target: target.into(),
                path: path.trim().into(),
            },
            _ => return Err("drop: expected an element id and a file".into()),
        },
        "open" => match argument {
            "inbox" => Command::Open(View::Inbox),
            "gallery" => Command::Open(View::Gallery),
            _ => return Err(format!("open: expected inbox or gallery, got {argument:?}")),
        },
        "resize" => match parse_size(argument) {
            Some((width, height)) => Command::Resize(size(px(width), px(height))),
            None => return Err(format!("resize: expected WIDTHxHEIGHT, got {argument:?}")),
        },
        "wait" => Command::Wait(milliseconds("wait")?),
        "wait-idle" if argument.is_empty() => Command::WaitIdle(IDLE_TIMEOUT),
        "wait-idle" => Command::WaitIdle(milliseconds("wait-idle")?),
        "appearance" => match argument {
            "light" => Command::Appearance(Appearance::Light),
            "dark" => Command::Appearance(Appearance::Dark),
            "dusk" => Command::Appearance(Appearance::Dusk),
            _ => {
                return Err(format!(
                    "appearance: expected light, dark or dusk, got {argument:?}"
                ));
            }
        },
        "text-size" => Command::TextSize(
            TextSize::from_key(argument)
                .ok_or_else(|| format!("text-size: expected a size's key, got {argument:?}"))?,
        ),
        "language" => match LANGUAGES.iter().find(|language| language.tag == argument) {
            Some(language) => Command::Language(language.tag),
            None => return Err(format!("language: Merle has no texts in {argument:?}")),
        },
        "status" => Command::Status(match argument {
            "syncing" => Status::Syncing,
            "offline" => Status::Offline,
            "in-use" => Status::InUse,
            "refused" => Status::LoginRefused,
            "untrusted" => Status::Untrusted,
            "no-password" => Status::NoPassword,
            "stopped" => Status::Stopped(engine::Error::Store("the database is full".into()).into()),
            _ => {
                return Err(format!(
                    "status: expected syncing, offline, in-use, refused, untrusted, no-password or stopped, got {argument:?}"
                ));
            }
        }),
        "failing-for" => match argument.parse::<u32>() {
            Ok(minutes) => Command::FailingFor(Duration::from_secs(60) * minutes),
            Err(_) => return Err(format!("failing-for: expected minutes, got {argument:?}")),
        },
        "photo" => Command::Photo(match argument {
            "etching" => Print::PontAuChange.jpeg(false),
            "text" => b"Not a picture.",
            _ => return Err(format!("photo: expected etching or text, got {argument:?}")),
        }),
        "import" if argument == "thunderbird" => Command::ImportThunderbird,
        "import" if argument == "contacts" => Command::ImportContacts,
        "import" => {
            return Err(format!(
                "import: expected thunderbird or contacts, got {argument:?}"
            ));
        }
        "google" => Command::Google(etching_or_none(name, argument)?),
        "gravatar" => Command::Gravatar(etching_or_none(name, argument)?),
        "own-key" => Command::OwnKey(match argument {
            "not-backed-up" => OwnKey::NotBackedUp,
            "backed-up" => OwnKey::BackedUp,
            "expires" => OwnKey::Expires,
            "expired" => OwnKey::Expired,
            "cant-encrypt" => OwnKey::CannotEncrypt,
            "other-address" => OwnKey::OtherAddress,
            "certificate" => OwnKey::Certificate,
            _ => return Err(format!("own-key: no such state {argument:?}")),
        }),
        "other-keys" => Command::OtherKeys(
            argument
                .parse()
                .map_err(|_| format!("other-keys: expected how many, got {argument:?}"))?,
        ),
        "body" => Command::Body(match argument {
            "fetching" => Waiting::Fetching,
            "failed" => Waiting::Failed,
            _ => return Err(format!("body: expected fetching or failed, got {argument:?}")),
        }),
        "screenshot" if !argument.is_empty() => Command::Screenshot(argument.into()),
        "screenshot" => return Err("screenshot: missing path".into()),
        "close" => Command::Close,
        "notification-click" => Command::NotificationClick(
            argument
                .parse()
                .map_err(|_| format!("notification-click: expected a UID, got {argument:?}"))?,
        ),
        _ => return Err(format!("unknown command {name:?}")),
    };
    Ok(Some(command))
}

/// The picture the `command` named stands for, or `None` for `none`.
fn etching_or_none(command: &str, argument: &str) -> Result<Option<&'static [u8]>, String> {
    match argument {
        "etching" => Ok(Some(Print::PontAuChange.jpeg(false))),
        "none" => Ok(None),
        _ => Err(format!("{command}: expected etching or none, got {argument:?}")),
    }
}

fn parse_size(value: &str) -> Option<(f32, f32)> {
    let (width, height) = value.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// The profile scripted runs and driver builds use: `$RUST_MAIL_HOME`, or a temporary directory
/// that lasts as long as the returned guard; passwords in memory, starting with the local
/// fixture's, so a later run on the same directory syncs the fixture accounts an earlier one
/// added; TLS that accepts the fixture's self-signed certificate.
pub fn profile() -> Result<(Profile, Option<TempDir>), String> {
    let (directory, scratch) = match std::env::var_os(HOME_VARIABLE) {
        Some(home) => (PathBuf::from(home), None),
        None => {
            let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
            (scratch.path().to_owned(), Some(scratch))
        }
    };
    std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    let mut profile = Profile::scratch(&directory);
    profile.tls = fixture::tls_config();
    profile.smtp = |server, password| {
        let mut server = server.clone();
        if server.host == fixture::HOST {
            server.port = fixture::SMTPS_PORT;
        }
        mail_smtp::Smtp::accepting_any_certificate(&server, password)
    };
    profile.autoconfig = Arc::new(DemoNet);
    profile.keys = Arc::new(DemoKeys);
    profile.homebase = demo_homebase();
    profile.oauth = Arc::new(|_| Some(demo_client()));
    for account in [fixture::ALICE, fixture::BOB] {
        profile
            .passwords
            .set(fixture::HOST, account.email, account.password)
            .map_err(|error| error.to_string())?;
    }
    Ok((profile, scratch))
}

/// An OAuth client for scripted runs, so the screens that sign in with a provider show; its pages
/// don't exist.
fn demo_client() -> Client {
    Client {
        authorize_url: "https://oauth.invalid/authorize".into(),
        token_url: "https://oauth.invalid/token".into(),
        device_url: None,
        client_id: "demo".into(),
        client_secret: None,
        scope: String::new(),
        profile_scope: None,
        extra: Vec::new(),
        redirect_host: "127.0.0.1".into(),
    }
}

/// Autoconfig for scripted runs, which must not reach the network: Thunderbird's provider
/// database knows example.com, gmail.com and outlook.com, and example.net's mail goes to example.com's server.
struct DemoNet;

/// The address of the scripted identities' mailbox, whose servers are the local mail fixture's.
const HOMEBASE_ADDRESS: &str = "frodo@shire.example";

/// The identities of scripted runs, with the same keys throughout one.
fn demo_homebase() -> Arc<FakeHomebase> {
    static HOMEBASE: LazyLock<Arc<FakeHomebase>> =
        LazyLock::new(|| Arc::new(FakeHomebase::new(HOMEBASE_ADDRESS, fixture::ALICE.password)));
    HOMEBASE.clone()
}

/// Settings that sign in as the fixture's alice, whatever the address.
fn fixture_config() -> String {
    let server = |kind: &str, port: u16| {
        format!(
            "<{kind}Server type=\"{}\"><hostname>{}</hostname><port>{port}</port><socketType>SSL</socketType>\
             <username>{}</username></{kind}Server>",
            if kind == "incoming" { "imap" } else { "smtp" },
            fixture::HOST,
            fixture::ALICE.email
        )
    };
    format!(
        "<clientConfig version=\"1.1\"><emailProvider id=\"shire.example\">{}{}</emailProvider></clientConfig>",
        server("incoming", fixture::IMAPS_PORT),
        server("outgoing", fixture::SMTPS_PORT)
    )
}

const DEMO_CONFIG: &str = r#"<clientConfig version="1.1"><emailProvider id="example.com">
<displayName>Example Mail</displayName>
<incomingServer type="imap"><hostname>imap.example.com</hostname><port>993</port>
<socketType>SSL</socketType><username>%EMAILADDRESS%</username></incomingServer>
</emailProvider></clientConfig>"#;

impl Net for DemoNet {
    fn get(&self, url: &str) -> Result<Option<String>, Unanswered> {
        Ok(match url.strip_prefix(autoconfig::ISPDB) {
            Some("example.com") => Some(DEMO_CONFIG.to_owned()),
            Some("shire.example") => Some(fixture_config()),
            Some("gmail.com") => Some(DEMO_CONFIG.replace("example.com", "gmail.com")),
            Some("outlook.com") => Some(DEMO_CONFIG.replace("imap.example.com", "outlook.office365.com")),
            _ => None,
        })
    }

    fn mx(&self, domain: &str) -> Option<String> {
        (domain == "example.net").then(|| "mx.example.com".to_owned())
    }
}

/// Key lookups for scripted runs, which must not reach the network: keys.openpgp.org knows
/// alice@example.org.
struct DemoKeys;

const DEMO_KEY: &str = include_str!("../../pgp/tests/fixtures/alice.pub.asc");

impl mail_pgp::KeyClient for DemoKeys {
    fn get(&self, url: &str) -> mail_pgp::Result<Option<Vec<u8>>> {
        Ok(url
            .ends_with("/by-email/alice%40example.org")
            .then(|| DEMO_KEY.as_bytes().to_vec()))
    }
}

/// Carries out a command that needs nothing but `window`; returns the rest of its reply.
fn act(window: &mut Window, command: &Command, cx: &mut gpui_kit::App) -> Result<String, String> {
    match command {
        Command::Key { key, count } => {
            let keystroke =
                Keystroke::parse_with_os(key, cx.platform_info().os).map_err(|error| error.to_string())?;
            for _ in 0..*count {
                window.dispatch_keystroke(keystroke.clone(), cx);
                window.dispatch_event(
                    KeyUpEvent {
                        keystroke: keystroke.clone(),
                    }
                    .to_platform_input(),
                    cx,
                );
            }
            Ok(format!(",\"key\":{key:?},\"count\":{count}"))
        }
        Command::Type(text) => {
            for character in text.chars() {
                if character == ' ' {
                    let mut space = Keystroke::parse("space").map_err(|error| error.to_string())?;
                    space.key_char = Some(" ".into());
                    window.dispatch_keystroke(space, cx);
                    window.render_frame(cx);
                } else {
                    window.input(&character.to_string(), cx);
                }
            }
            Ok(format!(",\"typed\":{text:?}"))
        }
        Command::Click(id) => {
            let element = target(window, "click", id)?;
            window.click(element, cx);
            Ok(format!(",\"click\":{id:?}"))
        }
        Command::Expect(id) => match visible(window, id)[..] {
            [] => Err(format!("expect: {id:?} isn't shown")),
            _ => Ok(format!(",\"expect\":{id:?}")),
        },
        Command::Close => {
            window.remove_window();
            Ok(String::new())
        }
        _ => Err("the app's own window takes key, type, click, expect and close".into()),
    }
}

/// Whether to run the driver instead of the app.
pub fn is_headless() -> bool {
    std::env::var_os(MODE_VARIABLE).is_some_and(|mode| mode != WINDOW_MODE)
}

/// Carries out the commands on stdin in the app's window, when [`MODE_VARIABLE`] asks for it.
pub fn listen(cx: &mut gpui_kit::App) {
    if std::env::var_os(MODE_VARIABLE).is_none() {
        return;
    }
    let (sender, lines) = async_channel::unbounded();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send_blocking(line).is_err() {
                return;
            }
        }
    });
    cx.spawn(async move |cx| {
        while let Ok(line) = lines.recv().await {
            let reply = parse(&line).and_then(|command| {
                command
                    .map(|command| {
                        cx.update(|cx| {
                            let window = cx.windows().first().copied().ok_or("no window is open")?;
                            window
                                .update(cx, |_, window, cx| {
                                    window.render_frame(cx);
                                    act(window, &command, cx)
                                })
                                .map_err(|error| error.to_string())?
                        })
                    })
                    .transpose()
            });
            answer(&reply);
        }
    })
    .detach();
}

/// Prints the reply to a command, but for a blank line or a comment.
fn answer(reply: &Result<Option<String>, String>) {
    match reply {
        Ok(None) => {}
        Ok(Some(reply)) => println!("{{\"ok\":true{reply}}}"),
        Err(error) => println!("{{\"ok\":false,\"error\":{error:?}}}"),
    }
}

struct Driver {
    cx: HeadlessAppContext,
    mail: Entity<Mail>,
    window: AnyWindowHandle,
    inbox: Option<Entity<Inbox>>,
    size: Size<Pixels>,
    /// The mail `import` dropped, read again once the import starts.
    other_app: Option<tempfile::TempDir>,
}

/// Runs the commands on stdin against a headless `Inbox` window; returns the exit code.
pub fn run() -> i32 {
    let window_size = std::env::var(SIZE_VARIABLE)
        .ok()
        .and_then(|value| parse_size(&value))
        .map_or_else(crate::theme::window_size, |(width, height)| {
            size(px(width), px(height))
        });
    let cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::AppAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    match start(cx, window_size) {
        Ok((mut driver, _scratch)) => driver.run(),
        Err(error) => {
            println!("{{\"ok\":false,\"error\":{error:?}}}");
            1
        }
    }
}

fn start(mut cx: HeadlessAppContext, window_size: Size<Pixels>) -> Result<(Driver, Option<TempDir>), String> {
    cx.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::init(cx);
        crate::desktop::start_detached(cx);
    });
    let (profile, scratch) = profile()?;
    let mail = cx.update(|cx| Mail::open(profile, cx))?;
    let (window, inbox) = open(&mut cx, &mail, View::Inbox, window_size)?;
    let driver = Driver {
        cx,
        mail,
        window,
        inbox,
        size: window_size,
        other_app: None,
    };
    Ok((driver, scratch))
}

fn open(
    cx: &mut HeadlessAppContext,
    mail: &Entity<Mail>,
    view: View,
    window_size: Size<Pixels>,
) -> Result<(AnyWindowHandle, Option<Entity<Inbox>>), String> {
    let mut inbox = None;
    let window = match view {
        View::Inbox => cx
            .open_window(window_size, |window, cx| {
                let view = cx.new(|cx| Inbox::new(mail.clone(), window, cx));
                inbox = Some(view.clone());
                cx.new(|cx| Root::new(view, window, cx))
            })
            .map(AnyWindowHandle::from),
        View::Gallery => cx
            .open_window(window_size, |window, cx| {
                let gallery = cx.new(|cx| Gallery::new(window, cx));
                cx.new(|cx| Root::new(gallery, window, cx))
            })
            .map(AnyWindowHandle::from),
    }
    .map_err(|error| format!("cannot open window: {error:#}"))?;
    cx.simulate_window_scale_factor_change(window, 1.);
    cx.update_window(window, |_, window, _| window.activate_window())
        .map_err(|error| error.to_string())?;
    cx.run_until_parked();
    Ok((window, inbox))
}

impl Driver {
    fn run(&mut self) -> i32 {
        let mut failed = false;
        for line in std::io::stdin().lock().lines() {
            let result = line
                .map_err(|error| error.to_string())
                .and_then(|line| self.play(&line));
            failed |= result.is_err();
            answer(&result);
        }
        i32::from(failed)
    }

    fn play(&mut self, line: &str) -> Result<Option<String>, String> {
        parse(line)?.map(|command| self.execute(command)).transpose()
    }

    fn on_window<R>(
        &mut self,
        f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> Result<R, String>,
    ) -> Result<R, String> {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .map_err(|error| error.to_string())?;
        self.cx.run_until_parked();
        result
    }

    fn execute(&mut self, command: Command) -> Result<String, String> {
        match command {
            Command::Open(view) => {
                (self.window, self.inbox) = open(&mut self.cx, &self.mail, view, self.size)?;
                Ok(format!(",\"view\":\"{view:?}\""))
            }
            Command::Resize(size) => {
                self.size = size;
                let before = self.window;
                (self.window, self.inbox) = open(&mut self.cx, &self.mail, View::Inbox, size)?;
                // Left open, it would go on answering what the mail reports, and ask what is asked once.
                self.cx
                    .update_window(before, |_, window, _| window.remove_window())
                    .map_err(|error| error.to_string())?;
                Ok(format!(
                    ",\"size\":\"{}x{}\"",
                    f32::from(size.width),
                    f32::from(size.height)
                ))
            }
            Command::Seed(count) => {
                let started = Instant::now();
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let account =
                            demo::seed(mail.store_mut(), count).map_err(|error| error.to_string())?;
                        mail.reload(cx);
                        mail.set_status(account, Status::UpToDate);
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(
                    ",\"seeded\":{count},\"ms\":{}",
                    started.elapsed().as_millis()
                ))
            }
            Command::Deliver(raw) | Command::Announce(raw) => {
                let put = match command {
                    Command::Announce(_) => demo::announce,
                    _ => demo::deliver,
                };
                let mail = self.mail.clone();
                let delivered = self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let delivered = put(mail.store_mut(), raw).map_err(|error| error.to_string())?;
                        mail.reload(cx);
                        Ok::<_, String>(delivered)
                    })
                })?;
                self.cx.run_until_parked();
                let id = delivered.ok_or("deliver: seed a demo account first")?;
                Ok(format!(",\"message\":{}", id.0))
            }
            Command::Categorise => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        demo::categorise(mail.store_mut()).map_err(|error| error.to_string())?;
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Tab(name) => {
                let mail = self.mail.clone();
                self.cx
                    .update(|cx| {
                        mail.update(cx, |mail, cx| {
                            mail.store_mut().add_tab(&name)?;
                            mail.change_settings(|_| {}, cx)
                        })
                    })
                    .map_err(|error| error.to_string())?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::AgentSend => {
                let mail = self.mail.clone();
                let send = self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let send = crate::agents::ask_for_demo_send(mail.store_mut())?;
                        mail.check_agents(cx);
                        Ok::<_, String>(send)
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"send\":{send}"))
            }
            Command::Status(status) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let account = mail.accounts().last().map(|state| state.account.id);
                        mail.set_status(
                            account.ok_or("status: seed a demo account first")?,
                            status.clone(),
                        );
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"status\":\"{status:?}\""))
            }
            Command::FailingFor(time) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let account = mail.accounts().last().map(|state| state.account.id);
                        let account = account.ok_or("failing-for: seed a demo account first")?;
                        mail.set_failing_since(account, Some(SystemTime::now() - time));
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"minutes\":{}", time.as_secs() / 60))
            }
            Command::Photo(bytes) => {
                let file = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
                std::fs::write(file.path(), bytes).map_err(|error| error.to_string())?;
                self.on_window(|window, cx| drop_file(window, "photo-circle", file.path().to_owned(), cx))?;
                Ok(String::new())
            }
            Command::ImportThunderbird => {
                let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
                demo::write_thunderbird(directory.path()).map_err(|error| error.to_string())?;
                let path = directory.path().to_owned();
                self.other_app = Some(directory);
                self.on_window(|window, cx| {
                    let size = window.viewport_size();
                    drop_file_at(window, point(size.width / 2., size.height / 2.), path, cx);
                    Ok(())
                })?;
                Ok(String::new())
            }
            Command::ImportContacts => {
                let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
                let path = directory.path().join("contacts.vcf");
                std::fs::write(&path, demo::CONTACTS).map_err(|error| error.to_string())?;
                self.other_app = Some(directory);
                let mail = self.mail.clone();
                let importing = self
                    .cx
                    .update(|cx| mail.update(cx, |mail, cx| mail.import_contacts(vec![path], cx)));
                self.cx.foreground_executor().spawn(importing).detach();
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Google(picture) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let account = mail.accounts().last().map(|state| state.account.id);
                        let account = account.ok_or("google: seed a demo account first")?;
                        mail.show_google_account(account, picture, cx)
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Gravatar(picture) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let account = mail.accounts().last().map(|state| state.account.id);
                        let account = account.ok_or("gravatar: seed a demo account first")?;
                        mail.show_gravatar_answer(account, picture, cx)
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Body(waiting) => {
                let inbox = self.inbox.clone().ok_or("body: the window shows no Inbox")?;
                self.cx.update(|cx| {
                    let reader = inbox.read(cx).reader().clone();
                    reader.update(cx, |reader, cx| {
                        let (key, message) = reader.shown().ok_or("body: no message is open")?;
                        if !reader.waits_for_body() {
                            return Err("body: the open message's body is here; open one not downloaded");
                        }
                        let body = match waiting {
                            Waiting::Fetching => Body::Fetching,
                            Waiting::Failed => {
                                let error = "network error: connection reset".to_owned();
                                Body::Failed(inbox.read(cx).failure(error, key.account, cx).into())
                            }
                        };
                        reader.set_body(key, message, body.into(), cx);
                        Ok(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"body\":\"{waiting:?}\""))
            }
            Command::UpdateChecked { failed } => {
                self.cx.update(|cx| crate::update::pretend_checked(failed, cx));
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::UpdateReady(version) => {
                self.cx
                    .update(|cx| crate::update::pretend_ready(&version, cx))
                    .map_err(|error| error.to_string())?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Progress { mailbox, done, total } => {
                self.leave_history(Some(&mailbox), u32::try_from(total).ok().filter(|_| done < total))?;
                self.report_sync(SyncEvent::Progress { mailbox, done, total })?;
                Ok(format!(",\"done\":{done},\"total\":{total}"))
            }
            Command::Synced => {
                self.leave_history(None, None)?;
                self.report_sync(SyncEvent::Watching)?;
                Ok(String::new())
            }
            Command::Key { .. } | Command::Type(_) | Command::Click(_) | Command::Close => {
                self.on_window(|window, cx| act(window, &command, cx))
            }
            Command::Drag { from, to } => {
                let from = self.row("drag", from)?;
                self.on_window(|window, cx| {
                    let source = target(window, "drag", &from)?;
                    let to = target(window, "drag", &to)?;
                    window.drag_to(source, to, cx);
                    Ok(())
                })?;
                Ok(format!(",\"drag\":{from:?}"))
            }
            Command::Hold { from, to } => {
                let from = self.row("hold", from)?;
                self.on_window(|window, cx| {
                    let source = target(window, "hold", &from)?;
                    let to = target(window, "hold", &to)?;
                    window.render_frame(cx);
                    let start = window.find(source).bounds().center();
                    let end = window.find(to).bounds().center();
                    window.pointer_down(start, MouseButton::Left, cx);
                    // The first move starts the drag, the next is one of it.
                    window.pointer_move(end, Some(MouseButton::Left), cx);
                    window.pointer_move(end, Some(MouseButton::Left), cx);
                    Ok(())
                })?;
                Ok(format!(",\"hold\":{from:?}"))
            }
            Command::Scroll { target, pixels } => {
                self.on_window(|window, cx| {
                    let element =
                        element(window, &target).ok_or_else(|| format!("scroll: no element {target:?}"))?;
                    window.scroll(
                        element,
                        ScrollDelta::Pixels(point(Pixels::ZERO, Pixels::from(-pixels))),
                        cx,
                    );
                    Ok(())
                })?;
                Ok(format!(",\"scroll\":{target:?}"))
            }
            Command::Hover(id) => {
                let id = self.row("hover", id)?;
                self.on_window(|window, cx| {
                    let element = target(window, "hover", &id)?;
                    window.hover(element, cx);
                    Ok(())
                })?;
                Ok(format!(",\"hover\":{id:?}"))
            }
            Command::Expect(id) => {
                let element = self.row("expect", id)?;
                self.on_window(|window, cx| act(window, &Command::Expect(element), cx))
            }
            Command::ExpectAbsent(id) => {
                let Ok(element) = self.row("expect-absent", id.clone()) else {
                    return Ok(format!(",\"absent\":{id:?}"));
                };
                self.on_window(|window, _| match visible(window, &element)[..] {
                    [] => Ok(format!(",\"absent\":{id:?}")),
                    _ => Err(format!("expect-absent: {id:?} is still shown")),
                })
            }
            Command::ExpectTranslated => self.on_window(|window, _| match &english_shown(window)[..] {
                [] => Ok(String::new()),
                english => Err(format!("expect-translated: in English: {english:?}")),
            }),
            Command::ExpectLabel { target, text } => {
                self.expect_said("expect-label", &target, &text, |window, element| {
                    vec![label(window, element)]
                })
            }
            Command::ExpectText { target, text } => self.expect_said("expect-text", &target, &text, painted),
            Command::SendNow => {
                let mail = self.mail.clone();
                let window = self.cx.update(|cx| {
                    let mail = mail.read(cx);
                    let held = mail
                        .accounts()
                        .iter()
                        .any(|state| matches!(mail.store().next_send_at(state.account.id), Ok(Some(_))));
                    if !held {
                        return Err("send-now: no message is waiting to be sent".to_owned());
                    }
                    mail.store()
                        .undo_send_seconds()
                        .map_err(|error| error.to_string())
                })?;
                self.cx.advance_clock(Duration::from_secs(window.into()));
                self.cx.run_until_parked();
                self.cx
                    .update(|cx| mail.update(cx, |mail, _| drop(mail.send_held_now())));
                Ok(String::new())
            }
            Command::Drop { target, path } => {
                let file = std::fs::canonicalize(&path)
                    .map_err(|error| format!("drop: {}: {error}", path.display()))?;
                self.on_window(|window, cx| drop_file(window, &target, file, cx))?;
                Ok(format!(",\"drop\":{:?}", path.display().to_string()))
            }
            Command::Wait(duration) => {
                self.cx.advance_clock(duration);
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::WaitIdle(timeout) => {
                let started = Instant::now();
                loop {
                    self.on_window(|_, _| Ok(()))?;
                    let inbox = self.inbox.clone();
                    if self
                        .cx
                        .update(|cx| inbox.is_none_or(|inbox| inbox.read(cx).settled(cx)))
                    {
                        return Ok(format!(",\"ms\":{}", started.elapsed().as_millis()));
                    }
                    if started.elapsed() > timeout {
                        return Err(format!("wait-idle: still busy after {timeout:?}"));
                    }
                    std::thread::sleep(IDLE_POLL);
                    self.cx.advance_clock(IDLE_POLL);
                }
            }
            Command::NotificationClick(uid) => {
                let key = self.first_inbox_key(uid)?;
                let inbox = self
                    .inbox
                    .clone()
                    .ok_or("notification-click: the window shows no Inbox")?;
                self.on_window(|window, cx| {
                    inbox.update(cx, |inbox, cx| inbox.open_message(key, window, cx));
                    Ok(())
                })?;
                Ok(format!(",\"uid\":{uid}"))
            }
            Command::Appearance(appearance) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    let settings = Settings {
                        appearance,
                        ..mail.read(cx).settings().clone()
                    };
                    theme::apply(&settings, cx);
                });
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::DeliverEncrypted => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let email = mail.accounts().last().map(AccountState::email);
                        let email = email.ok_or("deliver: seed a demo account first")?;
                        let raw = encrypted(&email, mail.store_mut())?;
                        demo::deliver(mail.store_mut(), &raw).map_err(|error| error.to_string())?;
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::DeliverMissingKey => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let raw = demo_homebase().mail_to(2)?;
                        mail.came_from_homebase(demo_homebase(), REPLACED)?;
                        demo::deliver(mail.store_mut(), &raw).map_err(|error| error.to_string())?;
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::TextSize(size) => self.change_settings(|settings| settings.text_size = size),
            Command::Language(tag) => {
                self.change_settings(|settings| settings.language = Some(tag.to_owned()))
            }
            Command::OwnKey(own) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let email = mail.accounts().last().map(AccountState::email);
                        let email = email.ok_or("own-key: seed a demo account first")?;
                        keep_own_key(own, &email, mail.store_mut())?;
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::OtherKeys(people) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        keep_other_keys(people, mail.store_mut())
                            .map_err(|error| format!("other-keys: {error}"))?;
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::DeliverPeople => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        mail.change_settings(|settings| settings.sender_photos = SenderPhotos::WrittenTo, cx)
                            .map_err(|error| error.to_string())?;
                        deliver_people(mail.store_mut())
                            .map_err(|error| format!("deliver people: {error}"))?;
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Screenshot(path) => {
                self.on_window(|_, cx| {
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                    let dark = Theme::global(cx).mode.is_dark();
                    match stem.ends_with(if dark { "-light" } else { "-dark" }) {
                        true => Err(format!("screenshot: {stem:?} would show the other appearance")),
                        false => Ok(()),
                    }
                })?;
                let image = self
                    .cx
                    .capture_screenshot(self.window)
                    .map_err(|error| format!("screenshot failed: {error:#}"))?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| format!("{}: {error}", parent.display()))?;
                }
                image
                    .save(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                Ok(format!(
                    ",\"path\":{:?},\"width\":{},\"height\":{}",
                    path.display().to_string(),
                    image.width(),
                    image.height()
                ))
            }
        }
    }

    fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) -> Result<String, String> {
        let mail = self.mail.clone();
        self.cx
            .update(|cx| mail.update(cx, |mail, cx| mail.change_settings(change, cx)))
            .map_err(|error| error.to_string())?;
        self.cx.run_until_parked();
        Ok(String::new())
    }

    /// Fails unless `target` shows and something `read` takes from it has `text`.
    fn expect_said(
        &mut self,
        command: &str,
        target: &str,
        text: &str,
        read: impl Fn(&Window, &ElementSnapshot) -> Vec<String>,
    ) -> Result<String, String> {
        let element = self.row(command, target.to_owned())?;
        self.on_window(|window, _| {
            let shown = visible(window, &element);
            if shown.is_empty() {
                return Err(format!("{command}: {target:?} isn't shown"));
            }
            let said: Vec<_> = shown.iter().flat_map(|element| read(window, element)).collect();
            if !said.iter().any(|said| said.contains(text)) {
                return Err(format!("{command}: {target:?} says {said:?}, without {text:?}"));
            }
            Ok(format!(",\"says\":{text:?}"))
        })
    }

    /// `spec`, with `row:N` as the message in that row of the list.
    fn row(&mut self, command: &str, spec: String) -> Result<String, String> {
        let Some(row) = spec
            .strip_prefix("row:")
            .and_then(|row| row.parse::<usize>().ok())
        else {
            return Ok(spec);
        };
        let inbox = self
            .inbox
            .clone()
            .ok_or_else(|| format!("{command}: the window shows no Inbox"))?;
        self.cx
            .update(|cx| inbox.update(cx, |inbox, cx| inbox.message_at_row(row, cx)))
            .map(|message| format!("message:{}", message.0))
            .ok_or_else(|| format!("{command}: the list has no row {row}"))
    }

    /// Has the server hold `total` messages of the newest account's `mailbox`, or of any without
    /// one, the older ones still to fetch. Without a total none are left.
    fn leave_history(&mut self, mailbox: Option<&str>, total: Option<u32>) -> Result<(), String> {
        let mail = self.mail.clone();
        self.cx.update(|cx| {
            mail.update(cx, |mail, cx| {
                let account = mail.accounts().last().map(|state| state.account.id);
                let account = account.ok_or("there is no account")?;
                let store = mail.store_mut();
                let below = Uid::new(1).filter(|_| total.is_some());
                for (id, mut stored) in store.mailboxes(account).map_err(|error| error.to_string())? {
                    if mailbox.is_some_and(|mailbox| stored.name != mailbox) {
                        continue;
                    }
                    if let (Some(sync), Some(total)) = (&mut stored.sync, total) {
                        sync.message_count = total;
                        store
                            .save_mailbox(account, &stored)
                            .map_err(|error| error.to_string())?;
                    }
                    engine::LocalStore::set_history_below(store, id, below)
                        .map_err(|error| error.to_string())?;
                }
                mail.reload(cx);
                Ok(())
            })
        })
    }

    /// Reports `event` for the newest account, as its sync does, and lets the list take it in.
    fn report_sync(&mut self, event: SyncEvent) -> Result<(), String> {
        let mail = self.mail.clone();
        self.cx.update(|cx| {
            mail.update(cx, |mail, cx| {
                let account = mail
                    .accounts()
                    .last()
                    .map(|state| state.account.id)
                    .ok_or("there is no account")?;
                mail.report_sync(account, event, cx);
                Ok::<_, String>(())
            })
        })?;
        self.cx.advance_clock(crate::mail::REPORTS_APART);
        self.cx.run_until_parked();
        Ok(())
    }

    fn first_inbox_key(&mut self, uid: u32) -> Result<MailKey, String> {
        let mail = self.mail.clone();
        let account = self
            .cx
            .update(|cx| mail.read(cx).accounts().first().map(|state| state.account.id))
            .ok_or("notification-click: there is no account")?;
        let mailboxes = self.cx.update(|cx| mail.read(cx).store().mailboxes(account));
        let (mailbox, _) = mailboxes
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .ok_or("notification-click: the account has no Inbox")?;
        let uid = Uid::new(uid).ok_or("notification-click: UIDs start at 1")?;
        Ok(MailKey {
            account,
            mailbox,
            uid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_keep_their_spaces_and_defaults() {
        let key = |key: &str, count| Command::Key {
            key: key.into(),
            count,
        };
        for (line, command) in [
            ("", None),
            ("  # scroll down", None),
            ("key j", Some(key("j", 1))),
            ("key down 4999", Some(key("down", 4999))),
            ("wait-idle", Some(Command::WaitIdle(IDLE_TIMEOUT))),
            ("wait-idle 5000", Some(Command::WaitIdle(Duration::from_secs(5)))),
            (
                "failing-for 90",
                Some(Command::FailingFor(Duration::from_secs(90 * 60))),
            ),
            (
                "type from:ada  invoice",
                Some(Command::Type("from:ada  invoice".into())),
            ),
            (
                "expect-label row:0 Lunch on Friday",
                Some(Command::ExpectLabel {
                    target: "row:0".into(),
                    text: "Lunch on Friday".into(),
                }),
            ),
            (
                "drop compose notes from Tuesday.txt",
                Some(Command::Drop {
                    target: "compose".into(),
                    path: "notes from Tuesday.txt".into(),
                }),
            ),
            (
                "resize 900x700",
                Some(Command::Resize(size(Pixels::from(900.), Pixels::from(700.)))),
            ),
        ] {
            assert_eq!(parse(line), Ok(command), "{line:?}");
        }
    }

    #[test]
    fn each_check_parses_with_its_arguments_and_not_without() {
        let (target, text) = ("trust-line".to_owned(), "Encrypted \u{b7} Signed by".to_owned());
        for (check, argument, command) in [
            ("expect", "undo", Command::Expect("undo".into())),
            ("expect-absent", "undo", Command::ExpectAbsent("undo".into())),
            ("expect-gone", "undo", Command::ExpectAbsent("undo".into())),
            (
                "expect-text",
                "trust-line  Encrypted \u{b7} Signed by",
                Command::ExpectText { target, text },
            ),
        ] {
            assert_eq!(parse(&format!("{check} {argument}")), Ok(Some(command)));
            assert!(parse(check).is_err_and(|error| error.starts_with(&format!("{check}: "))));
        }
        assert!(parse("expect-text trust-line").is_err());
    }

    #[test]
    fn a_line_with_a_wrong_argument_or_name_is_refused() {
        for line in [
            "appearance sepia",
            "language tlh",
            "body missing",
            "click",
            "deliver mail.eml",
            "drag row:3",
            "drop compose",
            "expect",
            "expect-gone",
            "expect-label undo",
            "failing-for yesterday",
            "google ada@gmail.com",
            "gravatar ada@gmail.com",
            "hover",
            "import outlook",
            "label:Save",
            "notification-click latest",
            "open settings",
            "other-keys many",
            "photo /home/ada.png",
            "progress INBOX 3120",
            "progress INBOX many 5040",
            "resize 900",
            "screenshot",
            "scroll all/Inbox far",
            "seed lots",
            "status lost",
            "type",
            "wait soon",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn the_apps_own_window_closes_on_command_and_refuses_what_needs_the_driver() {
        let (mut driver, _scratch) = demo_driver();
        let refused = driver.on_window(|window, cx| act(window, &Command::SendNow, cx));
        assert!(refused.is_err_and(|error| error.contains("key, type, click, expect and close")));
        play(&mut driver, "expect open-settings\nclose");
        assert!(driver.cx.update(|cx| cx.windows().is_empty()));
    }

    /// A driver without an account or a renderer, so it takes no screenshots.
    fn new_driver() -> (Driver, Option<TempDir>) {
        let cx = HeadlessAppContext::with_asset_source(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(crate::AppAssets),
        );
        start(cx, crate::theme::window_size()).unwrap()
    }

    /// [`new_driver`] over a demo account.
    fn demo_driver() -> (Driver, Option<TempDir>) {
        let (mut driver, scratch) = new_driver();
        play(&mut driver, "seed 30\nwait-idle");
        (driver, scratch)
    }

    /// Plays `flow` but for its screenshots and its demo account.
    fn play_flow(driver: &mut Driver, flow: &str) {
        let steps = flow
            .lines()
            .filter(|line| !line.starts_with("screenshot") && !line.starts_with("seed"));
        for line in steps {
            play(driver, line);
        }
    }

    fn play(driver: &mut Driver, script: &str) {
        for line in script.lines() {
            driver
                .play(line)
                .unwrap_or_else(|error| panic!("{line:?}: {error}"));
        }
    }

    fn play_refused<const N: usize>(driver: &mut Driver, lines: [&str; N]) -> [String; N] {
        lines.map(|line| driver.play(line).expect_err(line))
    }

    #[test]
    fn the_test_language_can_be_switched_on() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "expect-label open-settings Settings\nlanguage en-XA\nwait 500\n\
             expect-label open-settings [Šééţţîîñĝš]\nclick open-settings\n\
             click settings/Appearance\nwait 500\nexpect-label settings-title [Åppééååŕååñçéé]\n\
             language en\nwait 500\nexpect-label settings-title Appearance",
        );
    }

    #[test]
    fn no_screen_shows_english_in_the_test_language() {
        let (mut driver, _scratch) = demo_driver();
        let [english] = play_refused(&mut driver, ["expect-translated"]);
        assert!(english.contains("\"Settings\""), "{english}");
        play_flow(
            &mut driver,
            include_str!("../../../scripts/ui/language-narrow.txt"),
        );
    }

    #[test]
    fn the_first_launch_shows_no_english_in_the_test_language() {
        let (mut driver, _scratch) = new_driver();
        play_flow(
            &mut driver,
            include_str!("../../../scripts/ui/language-onboarding.txt"),
        );
    }

    /// Whether the reader's toolbar shows labels, and all of it is in the window but for the edge of `⋯`.
    fn toolbar_labels(driver: &mut Driver) -> (bool, bool) {
        let read = driver.on_window(|window, _| {
            let options = window.find("message-options").bounds();
            Ok((
                window.find("read").bounds().size.width
                    > theme::control_height().to_pixels(window.rem_size()),
                options.center().x + options.size.width / 4. <= window.viewport_size().width,
            ))
        });
        read.unwrap()
    }

    #[test]
    fn the_toolbars_labels_show_wherever_their_words_fit() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "seed 1\nresize 1280x800\nkey b\nwait 300\ntype tomorrow\nkey enter\nwait 500\nkey #\nwait 500\n\
             click local/Snoozed\nwait-idle\nkey enter\nwait-idle\nwait 3000\nexpect-label read Mark unread",
        );
        assert_eq!(toolbar_labels(&mut driver), (true, true), "Snoozed");
        play(
            &mut driver,
            "click demo1@example.org/Trash\nwait-idle\nkey enter\nwait-idle\nexpect-label delete Delete forever",
        );
        assert!(toolbar_labels(&mut driver).0, "Trash");
        play(&mut driver, "language en-XA\nwait-idle");
        assert_eq!(toolbar_labels(&mut driver), (false, true), "a longer language");
        for (width, labelled) in [(1600, true), (900, false)] {
            play(
                &mut driver,
                &format!("resize {width}x800\nclick all/Inbox\nwait-idle\nkey enter\nwait-idle"),
            );
            assert_eq!(toolbar_labels(&mut driver), (labelled, true), "{width}");
        }
        play(&mut driver, "language en\nresize 808x800\nwait-idle");
        for place in ["all/Inbox", "local/Snoozed"] {
            play(
                &mut driver,
                &format!(
                    "click {place}\nwait-idle\nkey enter\nwait-idle\nwait 3000\nexpect-label read Mark unread"
                ),
            );
            assert_eq!(toolbar_labels(&mut driver), (true, true), "{place}");
            play(&mut driver, "click back\nwait-idle");
        }
    }

    #[test]
    fn the_pointer_refuses_a_disabled_element_until_it_is_enabled() {
        let (mut driver, _scratch) = demo_driver();
        play(&mut driver, "agent-send\nwait-idle");
        assert_eq!(
            play_refused(
                &mut driver,
                [
                    "click approve-agent-send",
                    "hover approve-agent-send",
                    "drag row:0 approve-agent-send"
                ]
            ),
            [
                "click: \"approve-agent-send\" is disabled",
                "hover: \"approve-agent-send\" is disabled",
                "drag: \"approve-agent-send\" is disabled"
            ]
        );
        play(
            &mut driver,
            "scroll message-body 10000\nwait-idle\nclick approve-agent-send\nwait 500\nexpect-gone agent-send\n\
             expect undo\nsend-now",
        );
        assert_eq!(
            play_refused(&mut driver, ["send-now"]),
            ["send-now: no message is waiting to be sent"]
        );
    }

    #[test]
    fn the_pointer_reaches_past_the_account_page_but_not_past_a_dialog() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "click open-settings\nclick settings/Accounts\nclick settings-add-account\nwait 500\n\
             expect setup-email\nclick settings/Appearance\nexpect-gone setup-email\n\
             click settings/Accounts\nclick account-1\nclick remove-account-1\nwait 500",
        );
        let cover = "is covered by the dialog \"Remove \u{201c}demo1@example.org\u{201d}?\"";
        assert_eq!(
            play_refused(
                &mut driver,
                [
                    "click settings/Appearance",
                    "hover settings/Appearance",
                    "drag cancel settings/Appearance"
                ]
            ),
            [
                format!("click: \"settings/Appearance\" {cover}"),
                format!("hover: \"settings/Appearance\" {cover}"),
                format!("drag: \"settings/Appearance\" {cover}")
            ]
        );
        play(
            &mut driver,
            "click cancel\nwait 500\nclick settings/Appearance\nexpect-gone remove-account-1",
        );
    }

    #[test]
    fn expect_fails_unless_the_element_shows_with_that_label() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "expect-absent undo\nkey e\nwait 500\nexpect undo\nexpect-absent row:99\n\
             expect-label undo Undo\nexpect-label demo1@example.org/Inbox Inbox",
        );
        let [missing, shown, unlabelled, label] = play_refused(
            &mut driver,
            [
                "expect compose-subject",
                "expect-absent undo",
                "expect-label compose-subject Lunch",
                "expect-label undo Redo",
            ],
        );
        assert_eq!(
            [missing, shown, unlabelled],
            [
                "expect: \"compose-subject\" isn't shown",
                "expect-absent: \"undo\" is still shown",
                "expect-label: \"compose-subject\" isn't shown"
            ]
        );
        assert!(label.contains("Undo") && label.contains("\"Redo\""), "{label}");

        play(&mut driver, "appearance dark");
        assert_eq!(
            play_refused(&mut driver, ["screenshot settings-09-found-light.png"]),
            ["screenshot: \"settings-09-found-light\" would show the other appearance"]
        );
    }

    #[test]
    fn expect_text_fails_unless_the_element_paints_that_text() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "own-key backed-up\ndeliver encrypted\nkey k\nwait-idle\n\
             expect-text trust-line Encrypted \u{b7} Signed by",
        );
        let [missing, other, elsewhere] = play_refused(
            &mut driver,
            [
                "expect-text undo Undo",
                "expect-text trust-line Not signed",
                "expect-text open-settings Encrypted",
            ],
        );
        assert_eq!(missing, "expect-text: \"undo\" isn't shown");
        assert!(
            other.contains("Encrypted") && other.contains("without \"Not signed\""),
            "{other}"
        );
        assert!(elsewhere.contains("without \"Encrypted\""), "{elsewhere}");
    }

    #[test]
    fn every_flow_parses() {
        let scripts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ui");
        for folder in ["", "fixture", "fixture/first-launch"] {
            for flow in std::fs::read_dir(scripts.join(folder)).unwrap() {
                let flow = flow.unwrap().path();
                if flow.extension().is_none_or(|extension| extension != "txt") {
                    continue;
                }
                for line in std::fs::read_to_string(&flow).unwrap().lines() {
                    assert!(parse(line).is_ok(), "{}: {line}", flow.display());
                }
            }
        }
    }
}
