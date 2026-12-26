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
//! deliver undownloaded  put a message whose body isn't downloaded atop the last demo Inbox
//! categorise          put a promotion and a social network's mail in the last demo Inbox, and file all mail under categories
//! agent-send          have an agent ask to send a message from the first account, as over MCP
//! update-ready 0.4.0  show that version as downloaded and ready to install on restart
//! update-checked      show a check for updates that just found none (or that `failed`)
//! progress INBOX 3120 5040  report the newest account's sync that far through that mailbox
//! synced              report the newest account's sync done
//! key j 10            press a key, optionally repeated before the next frame
//! type from:ada       type text into whatever has focus
//! click add-account   click the element with that id, or a sidebar row as `alice@x.org/Archive`
//! drag row:2 alice@x.org/Archive  drag the third row of the list (or `message:<stored id>`) onto an element
//! hover archive       move the pointer over the element with that id
//! expect undo         fail unless the element with that id shows
//! expect-gone undo    fail while the element with that id shows
//! expect-label row:0 Lunch on Friday  fail unless that element's label has that text
//! send-now            end the undo-send window of the mail waiting it out, and send it
//! scroll all/Inbox 400  scroll what is under that element down 400 px (up when negative)
//! drop compose a.png  drop that file, relative to the working directory, on the element with that id
//! wait 500            advance the clock 500 ms, so animations and timers run
//! wait-idle 60000     wait, in real time, until sync, downloads and rendering are done
//! appearance dark     switch the theme to light, dark or dusk
//! own-key expired     give the last account a key (not-backed-up, backed-up, expires, expired, cant-encrypt or other-address), or a certificate
//! status offline      show the last account offline (or syncing, in-use, refused, no-password, stopped)
//! failing-for 4320    move the start of the last account's trouble that many minutes back
//! photo etching       drop a picture (or `text`, which is none) on the circle of the photo dialog
//! google etching      have the last account signed in with Google, with that picture as its photo (or `none`)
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
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use engine::autoconfig::{self, Net};
use engine::oauth::Client;
use engine::{Appearance, MailKey, MailboxRole, Settings, SyncEvent, Uid};
use gpui_kit::base::Root;
use gpui_kit::base::test_support::snapshots;
use gpui_kit::component::Theme;
use gpui_kit::test::{ElementSnapshot, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Entity, ExternalPaths, FileDropEvent, HeadlessAppContext,
    InputEvent as _, KeyUpEvent, Keystroke, Pixels, ScrollDelta, SharedString, Size, Window, point, px, size,
};
use mail_pgp::testing::{Subkey, TestKey, day};
use mail_smime::testing::Ca;
use mail_store::Store;
use tempfile::TempDir;

use crate::assets::Print;
use crate::gallery::Gallery;
use crate::mail::{AccountState, Status};
use crate::openpgp::Keys;
use crate::profile::{HOME_VARIABLE, Profile};
use crate::{Body, Inbox, Mail, demo, theme};

/// Set to `stdin` to run the driver instead of the app, or to [`WINDOW_MODE`].
const MODE_VARIABLE: &str = "GPUI_KIT_DRIVER";
const WINDOW_MODE: &str = "window";
const SIZE_VARIABLE: &str = "GPUI_KIT_DRIVER_SIZE";
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_POLL: Duration = Duration::from_millis(50);

/// The element `spec` names: `message:<id>` for a message row, an element's id, without its number
/// when it ends in one (`message-body`), or a sidebar row as `account/Mailbox`.
fn element(window: &Window, spec: &str) -> Option<ElementId> {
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
    let paths = ExternalPaths(vec![file].into());
    window.dispatch_event(FileDropEvent::Entered { position, paths }.to_platform_input(), cx);
    window.render_frame(cx);
    window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    Ok(())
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
    Hover(String),
    Expect(String),
    ExpectGone(String),
    ExpectLabel {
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
    OwnKey(OwnKey),
    Status(Status),
    FailingFor(Duration),
    Photo(&'static [u8]),
    Google(Option<&'static [u8]>),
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
        OwnKey::CannotEncrypt => key.bind(Subkey::Encryption, 1, Some(10)),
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
            "undownloaded" => Command::Announce(demo::UNDOWNLOADED),
            _ => {
                return Err(format!(
                    "deliver: expected photos or undownloaded, got {argument:?}"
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
        "hover" if !argument.is_empty() => Command::Hover(argument.into()),
        "hover" => return Err("hover: missing element id".into()),
        "expect" if !argument.is_empty() => Command::Expect(argument.into()),
        "expect" => return Err("expect: missing element id".into()),
        "expect-gone" if !argument.is_empty() => Command::ExpectGone(argument.into()),
        "expect-gone" => return Err("expect-gone: missing element id".into()),
        "expect-label" => match argument.split_once(' ') {
            Some((target, text)) if !text.trim().is_empty() => Command::ExpectLabel {
                target: target.into(),
                text: text.trim().into(),
            },
            _ => return Err("expect-label: expected an element id and text".into()),
        },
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
        "status" => Command::Status(match argument {
            "syncing" => Status::Syncing,
            "offline" => Status::Offline,
            "in-use" => Status::InUse,
            "refused" => Status::LoginRefused,
            "untrusted" => Status::Untrusted,
            "no-password" => Status::NoPassword,
            "stopped" => Status::Stopped("the database is full".into()),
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
        "google" => Command::Google(match argument {
            "etching" => Some(Print::PontAuChange.jpeg(false)),
            "none" => None,
            _ => return Err(format!("google: expected etching or none, got {argument:?}")),
        }),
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

const DEMO_CONFIG: &str = r#"<clientConfig version="1.1"><emailProvider id="example.com">
<displayName>Example Mail</displayName>
<incomingServer type="imap"><hostname>imap.example.com</hostname><port>993</port>
<socketType>SSL</socketType><username>%EMAILADDRESS%</username></incomingServer>
</emailProvider></clientConfig>"#;

impl Net for DemoNet {
    fn get(&self, url: &str) -> Option<String> {
        match url.strip_prefix(autoconfig::ISPDB)? {
            "example.com" => Some(DEMO_CONFIG.to_owned()),
            "gmail.com" => Some(DEMO_CONFIG.replace("example.com", "gmail.com")),
            "outlook.com" => Some(DEMO_CONFIG.replace("imap.example.com", "outlook.office365.com")),
            _ => None,
        }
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
                (self.window, self.inbox) = open(&mut self.cx, &self.mail, View::Inbox, size)?;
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
            Command::Body(waiting) => {
                let inbox = self.inbox.clone().ok_or("body: the window shows no Inbox")?;
                let body = match waiting {
                    Waiting::Fetching => Body::Fetching,
                    Waiting::Failed => Body::Failed("network error: connection reset".into()),
                };
                self.cx.update(|cx| {
                    let reader = inbox.read(cx).reader().clone();
                    reader.update(cx, |reader, cx| {
                        let (key, message) = reader.shown().ok_or("body: no message is open")?;
                        if !reader.waits_for_body() {
                            return Err("body: the open message's body is here; open one not downloaded");
                        }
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
            Command::ExpectGone(id) => {
                let Ok(element) = self.row("expect-gone", id.clone()) else {
                    return Ok(format!(",\"gone\":{id:?}"));
                };
                self.on_window(|window, _| match visible(window, &element)[..] {
                    [] => Ok(format!(",\"gone\":{id:?}")),
                    _ => Err(format!("expect-gone: {id:?} is still shown")),
                })
            }
            Command::ExpectLabel { target, text } => {
                let element = self.row("expect-label", target.clone())?;
                self.on_window(|window, _| {
                    let labels: Vec<_> = visible(window, &element)
                        .iter()
                        .map(|element| label(window, element))
                        .collect();
                    if labels.is_empty() {
                        return Err(format!("expect-label: {target:?} isn't shown"));
                    }
                    if !labels.iter().any(|label| label.contains(&text)) {
                        return Err(format!(
                            "expect-label: {target:?} is labelled {labels:?}, without {text:?}"
                        ));
                    }
                    Ok(format!(",\"label\":{text:?}"))
                })
            }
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
    fn failing_for_takes_minutes_and_photo_a_built_in_file() {
        assert_eq!(
            parse("failing-for 90"),
            Ok(Some(Command::FailingFor(Duration::from_secs(90 * 60))))
        );
        assert_eq!(
            parse("photo etching"),
            Ok(Some(Command::Photo(Print::PontAuChange.jpeg(false))))
        );
        for refused in ["failing-for yesterday", "photo", "photo /home/ada.png"] {
            assert!(parse(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn google_takes_a_built_in_picture_or_none() {
        assert_eq!(
            parse("google etching"),
            Ok(Some(Command::Google(Some(Print::PontAuChange.jpeg(false)))))
        );
        assert_eq!(parse("google none"), Ok(Some(Command::Google(None))));
        for refused in ["google", "google ada@gmail.com"] {
            assert!(parse(refused).is_err(), "{refused}");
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

    #[test]
    fn blank_lines_and_comments_are_skipped() {
        assert_eq!(parse("  # scroll down"), Ok(None));
        assert_eq!(parse(""), Ok(None));
    }

    #[test]
    fn drop_takes_an_element_and_a_file() {
        assert_eq!(
            parse("drop compose notes from Tuesday.txt"),
            Ok(Some(Command::Drop {
                target: "compose".into(),
                path: "notes from Tuesday.txt".into()
            }))
        );
        assert!(parse("drop compose").is_err());
    }

    /// A driver over a demo account, without a renderer, so it takes no screenshots.
    fn demo_driver() -> (Driver, Option<TempDir>) {
        let cx = HeadlessAppContext::with_asset_source(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(crate::AppAssets),
        );
        let (mut driver, scratch) = start(cx, crate::theme::window_size()).unwrap();
        play(&mut driver, "seed 30\nwait-idle");
        (driver, scratch)
    }

    fn play(driver: &mut Driver, script: &str) {
        for line in script.lines() {
            driver
                .play(line)
                .unwrap_or_else(|error| panic!("{line:?}: {error}"));
        }
    }

    fn refusals<const N: usize>(driver: &mut Driver, lines: [&str; N]) -> [String; N] {
        lines.map(|line| driver.play(line).expect_err(line))
    }

    #[test]
    fn the_pointer_refuses_a_disabled_element_until_it_is_enabled() {
        let (mut driver, _scratch) = demo_driver();
        play(&mut driver, "agent-send\nwait-idle");
        assert_eq!(
            refusals(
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
            "scroll message-body 10000\nwait-idle\nclick approve-agent-send\nwait 500\nexpect-gone agent-send\nexpect undo",
        );
    }

    #[test]
    fn the_pointer_reaches_past_the_account_page_but_not_past_a_dialog() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "click open-settings\nclick settings/Accounts\nclick settings-add-account\nwait 500\n\
             expect setup-email\nclick settings/Appearance\nexpect-gone setup-email\n\
             click settings/Accounts\nclick account-menu-1\nclick remove-account-1\nwait 500",
        );
        let cover = "is covered by the dialog \"Remove \u{201c}demo1@example.org\u{201d}?\"";
        assert_eq!(
            refusals(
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
            "click cancel\nwait 500\nclick settings/Appearance\nexpect-gone account-menu-1",
        );
    }

    #[test]
    fn expect_fails_unless_the_element_shows_with_that_label() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "expect-gone undo\nkey e\nwait 500\nexpect undo\nexpect-gone row:99\n\
             expect-label undo Undo\nexpect-label demo1@example.org/Inbox Inbox",
        );
        let [missing, shown, gone, label] = refusals(
            &mut driver,
            [
                "expect compose-subject",
                "expect-gone undo",
                "expect-label compose-subject Lunch",
                "expect-label undo Redo",
            ],
        );
        assert_eq!(
            [missing, shown, gone],
            [
                "expect: \"compose-subject\" isn't shown",
                "expect-gone: \"undo\" is still shown",
                "expect-label: \"compose-subject\" isn't shown"
            ]
        );
        assert!(label.contains("Undo") && label.contains("\"Redo\""), "{label}");
    }

    #[test]
    fn send_now_ends_the_undo_window_and_fails_when_nothing_waits() {
        let (mut driver, _scratch) = demo_driver();
        play(
            &mut driver,
            "agent-send\nwait-idle\nscroll message-body 10000\nwait-idle\nclick approve-agent-send\nsend-now",
        );
        let [again] = refusals(&mut driver, ["send-now"]);
        assert_eq!(again, "send-now: no message is waiting to be sent");
    }

    #[test]
    fn a_screenshot_named_after_the_other_appearance_is_refused() {
        let (mut driver, _scratch) = demo_driver();
        play(&mut driver, "appearance dark");
        assert_eq!(
            refusals(&mut driver, ["screenshot settings-09-found-light.png"]),
            ["screenshot: \"settings-09-found-light\" would show the other appearance"]
        );
    }

    #[test]
    fn the_expect_commands_take_an_element_and_text() {
        assert_eq!(parse("expect undo"), Ok(Some(Command::Expect("undo".into()))));
        assert_eq!(
            parse("expect-gone undo"),
            Ok(Some(Command::ExpectGone("undo".into())))
        );
        assert_eq!(
            parse("expect-label row:0 Lunch on Friday"),
            Ok(Some(Command::ExpectLabel {
                target: "row:0".into(),
                text: "Lunch on Friday".into()
            }))
        );
        assert!(parse("expect").is_err());
        assert!(parse("expect-gone").is_err());
        assert!(parse("expect-label undo").is_err());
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

    #[test]
    fn deliver_names_a_built_in_message() {
        assert_eq!(parse("deliver photos"), Ok(Some(Command::Deliver(demo::PHOTOS))));
        assert_eq!(
            parse("deliver undownloaded"),
            Ok(Some(Command::Announce(demo::UNDOWNLOADED)))
        );
        assert!(parse("deliver").is_err());
        assert!(parse("deliver mail.eml").is_err());
    }

    #[test]
    fn resize_takes_a_width_and_a_height() {
        assert_eq!(
            [parse("resize 900x700"), parse("resize 900")],
            [
                Ok(Some(Command::Resize(size(
                    Pixels::from(900.),
                    Pixels::from(700.)
                )))),
                Err("resize: expected WIDTHxHEIGHT, got \"900\"".into()),
            ]
        );
    }

    #[test]
    fn key_defaults_to_one_press() {
        assert_eq!(
            parse("key j"),
            Ok(Some(Command::Key {
                key: "j".into(),
                count: 1
            }))
        );
    }

    #[test]
    fn key_takes_a_repeat_count() {
        assert_eq!(
            parse("key down 4999"),
            Ok(Some(Command::Key {
                key: "down".into(),
                count: 4999
            }))
        );
    }

    #[test]
    fn type_keeps_the_text_after_the_command() {
        assert_eq!(
            parse("type from:ada  invoice"),
            Ok(Some(Command::Type("from:ada  invoice".into())))
        );
        assert!(parse("type").is_err());
    }

    #[test]
    fn hover_names_an_element() {
        assert_eq!(parse("hover archive"), Ok(Some(Command::Hover("archive".into()))));
        assert!(parse("hover").is_err());
    }

    #[test]
    fn click_names_an_element() {
        assert_eq!(
            parse("click alice@rust-mail.test/Archive"),
            Ok(Some(Command::Click("alice@rust-mail.test/Archive".into())))
        );
        assert!(parse("click").is_err());
    }

    #[test]
    fn drag_names_the_element_dragged_and_the_one_dropped_on() {
        assert_eq!(
            parse("drag row:3 alice@x.org/Archive"),
            Ok(Some(Command::Drag {
                from: "row:3".into(),
                to: "alice@x.org/Archive".into()
            }))
        );
        assert!(parse("drag row:3").is_err());
    }

    #[test]
    fn scroll_names_an_element_and_pixels() {
        assert_eq!(
            parse("scroll all/Inbox -400"),
            Ok(Some(Command::Scroll {
                target: "all/Inbox".into(),
                pixels: -400.
            }))
        );
        assert!(parse("scroll all/Inbox").is_err());
        assert!(parse("scroll all/Inbox far").is_err());
    }

    #[test]
    fn progress_takes_a_mailbox_and_counts() {
        assert_eq!(
            parse("progress INBOX 3120 5040"),
            Ok(Some(Command::Progress {
                mailbox: "INBOX".into(),
                done: 3120,
                total: 5040
            }))
        );
        assert!(parse("progress INBOX 3120").is_err());
        assert!(parse("progress INBOX many 5040").is_err());
        assert_eq!(parse("synced"), Ok(Some(Command::Synced)));
    }

    #[test]
    fn seed_takes_a_message_count() {
        assert_eq!(parse("seed 10000"), Ok(Some(Command::Seed(10_000))));
        assert!(parse("seed lots").is_err());
    }

    #[test]
    fn appearance_accepts_light_dark_and_dusk_only() {
        assert_eq!(
            parse("appearance dusk"),
            Ok(Some(Command::Appearance(Appearance::Dusk)))
        );
        assert!(parse("appearance sepia").is_err());
    }

    #[test]
    fn screenshot_needs_a_path() {
        assert_eq!(
            parse("screenshot evidence/11/a.png"),
            Ok(Some(Command::Screenshot("evidence/11/a.png".into())))
        );
        assert!(parse("screenshot").is_err());
    }

    #[test]
    fn open_names_a_window() {
        assert_eq!(parse("open gallery"), Ok(Some(Command::Open(View::Gallery))));
        assert!(parse("open settings").is_err());
    }

    #[test]
    fn wait_takes_milliseconds() {
        assert_eq!(
            parse("wait 500"),
            Ok(Some(Command::Wait(Duration::from_millis(500))))
        );
        assert!(parse("wait soon").is_err());
    }

    #[test]
    fn wait_idle_has_a_default_limit() {
        assert_eq!(parse("wait-idle"), Ok(Some(Command::WaitIdle(IDLE_TIMEOUT))));
        assert_eq!(
            parse("wait-idle 5000"),
            Ok(Some(Command::WaitIdle(Duration::from_secs(5))))
        );
    }

    #[test]
    fn notification_click_takes_a_uid() {
        assert_eq!(
            parse("notification-click 7"),
            Ok(Some(Command::NotificationClick(7)))
        );
        assert!(parse("notification-click latest").is_err());
    }

    #[test]
    fn status_and_body_name_the_state_to_show() {
        assert_eq!(
            parse("status refused"),
            Ok(Some(Command::Status(Status::LoginRefused)))
        );
        assert_eq!(parse("body failed"), Ok(Some(Command::Body(Waiting::Failed))));
        assert!(parse("status lost").is_err());
        assert!(parse("body missing").is_err());
    }

    #[test]
    fn unknown_commands_are_errors() {
        assert!(parse("drag label:Save").is_err());
    }

    #[test]
    fn size_parses_width_by_height() {
        assert_eq!(parse_size("900x700"), Some((900., 700.)));
        assert_eq!(parse_size("900"), None);
    }
}
