//! Desktop integration (#22, #270): a notification for new Inbox mail, the unread count on the tray
//! icon (the Dock icon on macOS), and the app kept running in the tray (the Dock on macOS) when its
//! window closes. The engine's [`Notifier`] decides what to show; this module shows it.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "macos")]
pub(crate) use macos::{panel_takes, show_about_panel};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use engine::{AccountId, Alert, AlertId, AlertKind, InboxChange, MailKey, MailboxId, Notifier};
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::{
    App, AppContext as _, Div, Global, InteractiveElement as _, MouseButton, MouseMoveEvent, Stateful, Window,
};

use crate::mail::AccountState;
use crate::{Mail, labels};

/// More notifications than this on screen close the oldest: on Linux each one holds a D-Bus
/// connection.
const MAX_SHOWN: usize = 5;
/// How many of a summary's messages, from the newest, are looked up for the senders it names.
const SENDERS_AMONG: usize = 50;
const STATE_FILE: &str = "rust-mail/notifications";
/// The line the state file carries when closing the window quits the app.
const QUIT_ON_CLOSE: &str = "keep-running 0";

/// What the tray and the notifications ask of the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Request {
    /// Bring up the Inbox, at this message when there is one.
    Open(Option<MailKey>),
    /// Bring up the Inbox with the newest of these messages, listed newest first, selected.
    OpenNewest(Vec<MailKey>),
    Quit,
    SetQuiet(bool),
    SetKeepRunning(bool),
    /// The notification server shows `AlertId` under this id; macOS shows every one under 0.
    Shown(AlertId, u32),
    Closed(AlertId),
}

/// A notification as the platform shows it.
struct Notice {
    id: AlertId,
    title: String,
    body: String,
    sound: bool,
    /// What a click on it asks.
    opens: Request,
}

/// Whether a change was kept, or why not.
type Kept = Result<(), String>;

struct Desktop {
    notifier: Notifier,
    keep_running: bool,
    viewing: Vec<MailboxId>,
    unread: usize,
    saves: Option<async_channel::Sender<String>>,
    /// Hears how the user's last change of a switch was written, until its write starts.
    changed: Option<async_channel::Sender<Kept>>,
    shown: BTreeMap<AlertId, u32>,
    requests: async_channel::Sender<Request>,
    #[cfg(target_os = "linux")]
    tray: Option<ksni::Handle<linux::Tray>>,
    #[cfg(windows)]
    tray: Option<windows::Tray>,
}

impl Global for Desktop {}

/// Has notifications without a tray or a state file, for the tests and the driver: do not disturb
/// can be turned on and off.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn start_detached(cx: &mut App) {
    cx.set_global(Desktop::detached());
}

/// Has notifications kept in the state file at `path`, without a tray.
#[cfg(test)]
pub(crate) fn start_on(path: PathBuf, cx: &mut App) {
    let (notifier, _, keep_running) = load(&std::fs::read_to_string(&path).unwrap_or_default());
    cx.set_global(Desktop {
        notifier,
        keep_running,
        saves: Some(spawn_writer(path, cx)),
        ..Desktop::detached()
    });
}

/// Another Merle already holds the instance lock.
#[derive(Debug)]
pub struct AlreadyRunning;

/// Takes the lock that lets one Merle at a time run the tray and the notifications. Keep the
/// returned file for the life of the process. Without a state directory there is nothing to
/// share, and with an unusable one nothing to lock, so it hands out no lock and lets the app start.
pub fn claim_instance() -> Result<Option<std::fs::File>, AlreadyRunning> {
    match state_file() {
        Some(path) => lock(&path.with_extension("lock")),
        None => Ok(None),
    }
}

fn lock(path: &Path) -> Result<Option<std::fs::File>, AlreadyRunning> {
    if let Some(dir) = path.parent()
        && std::fs::create_dir_all(dir).is_err()
    {
        return Ok(None);
    }
    let Ok(file) = std::fs::File::create(path) else {
        return Ok(None);
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(AlreadyRunning),
        Err(std::fs::TryLockError::Error(_)) => Ok(None),
    }
}

/// Asks the Merle that holds the instance lock to bring up its window; false when it can't be
/// asked, as on Linux and macOS.
pub fn wake_running() -> bool {
    #[cfg(windows)]
    {
        windows::wake_running()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Starts the notifications and the tray. Call once, from `main`, after [`crate::init`]; the
/// headless driver and the tests leave it out, so they touch neither D-Bus nor the state file.
pub fn start(cx: &mut App) {
    let state_file = state_file();
    let saved = state_file
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let (notifier, recovered, keep_running) = load(&saved);
    let (requests, received) = async_channel::unbounded();
    cx.set_global(Desktop {
        notifier,
        keep_running,
        viewing: Vec::new(),
        unread: 0,
        saves: state_file.map(|path| spawn_writer(path, cx)),
        changed: None,
        shown: BTreeMap::new(),
        requests: requests.clone(),
        #[cfg(any(target_os = "linux", windows))]
        tray: None,
    });
    cx.spawn(async move |cx| {
        // Naming their accounts and senders takes the mail, which the caller keeps open after this.
        cx.update(|cx| show(recovered, cx));
        while let Ok(request) = received.recv().await {
            cx.update(|cx| handle(&request, cx));
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        let desktop = cx.global_mut::<Desktop>();
        // Windows keeps a dropped process's tray icon until the pointer passes over it.
        #[cfg(windows)]
        desktop.tray.take();
        let ids = desktop.take_on_screen();
        // COM dispatches window messages while the UI thread waits on it, so no toast call runs there.
        #[cfg(windows)]
        let closing = cx.background_spawn(async move { windows::close(&ids) });
        async move {
            #[cfg(target_os = "linux")]
            if !ids.is_empty() {
                linux::close(ids).await;
            }
            #[cfg(windows)]
            closing.await;
            #[cfg(not(any(target_os = "linux", windows)))]
            let _ = ids;
        }
    })
    .detach();
    #[cfg(target_os = "linux")]
    linux::spawn_tray(requests, cx);
    #[cfg(windows)]
    windows::start(requests, cx);
}

/// Reports what sync changed in an Inbox, as [`engine::InboxChanges`] tells it: new mail
/// notifies, and mail read, moved or deleted anywhere withdraws its notification.
pub fn mail_changed(change: InboxChange, cx: &mut App) {
    let Some(desktop) = cx.try_global::<Desktop>() else {
        return;
    };
    let viewing = match cx.active_window() {
        Some(_) => desktop.viewing.clone(),
        None => Vec::new(),
    };
    match change {
        InboxChange::Arrived(mail) => {
            let alerts = cx.global_mut::<Desktop>().notifier.arrived(&mail, &viewing);
            save(cx);
            show(alerts, cx);
        }
        InboxChange::Gone(gone) => withdraw(&gone, cx),
    }
}

/// The user read, or marked read, `keys` in this app.
pub fn read(keys: &[MailKey], cx: &mut App) {
    withdraw(keys, cx);
}

/// The user removed `account`: its mail leaves the queue, the state file and the screen.
pub fn account_removed(account: AccountId, cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    let desktop = cx.global_mut::<Desktop>();
    let withdrawn = desktop.notifier.forget(account);
    let ids = desktop.take_shown(&withdrawn);
    save(cx);
    close(ids, cx);
}

/// The mailboxes whose list is on screen; their new mail doesn't notify while a window has focus.
pub fn set_viewing(mailboxes: Vec<MailboxId>, cx: &mut App) {
    if cx.has_global::<Desktop>() {
        cx.global_mut::<Desktop>().viewing = mailboxes;
    }
}

/// The unread count the tray, or the Dock icon on macOS, shows.
pub fn set_unread(count: usize, cx: &mut App) {
    if cx
        .try_global::<Desktop>()
        .is_some_and(|desktop| desktop.unread != count)
    {
        cx.global_mut::<Desktop>().unread = count;
        update_tray(cx);
    }
}

/// Whether new Inbox mail shows a notification, as the tray menu and Settings set it.
pub fn notifies(cx: &App) -> bool {
    cx.try_global::<Desktop>()
        .is_none_or(|desktop| !desktop.notifier.quiet())
}

pub fn set_notifies(notifies: bool, cx: &mut App) {
    if cx.has_global::<Desktop>() {
        handle(&Request::SetQuiet(!notifies), cx);
    }
}

/// Whether the user wants closing the last window to leave the app in the tray.
pub fn wants_to_keep_running(cx: &App) -> bool {
    cx.try_global::<Desktop>()
        .is_none_or(|desktop| desktop.keep_running)
}

pub fn set_keep_running(keep_running: bool, cx: &mut App) {
    if cx.has_global::<Desktop>() {
        handle(&Request::SetKeepRunning(keep_running), cx);
    }
}

/// Has `set` change a switch for the user, and says whether that was kept. A change that wasn't is
/// put back. The answer never comes for one the user changed again before it was written.
pub fn change(set: impl FnOnce(&mut App), cx: &mut App) -> async_channel::Receiver<Kept> {
    let (changed, kept) = async_channel::bounded(1);
    if cx
        .try_global::<Desktop>()
        .is_some_and(|desktop| desktop.saves.is_some())
    {
        cx.global_mut::<Desktop>().changed = Some(changed);
    } else {
        let _ = changed.try_send(Ok(()));
    }
    set(cx);
    kept
}

/// Answers the user's change with how it was `written`: the error, and what the state file still
/// says, when it wasn't.
fn answer(changed: &async_channel::Sender<Kept>, written: Result<(), (String, String)>, cx: &mut App) {
    if cx.global::<Desktop>().changed.is_some() {
        return;
    }
    let kept = written.map_err(|(error, still)| {
        let (notifier, _, keep_running) = load(&still);
        set_notifies(!notifier.quiet(), cx);
        set_keep_running(keep_running, cx);
        error
    });
    let _ = changed.try_send(kept);
}

/// Whether closing the last window leaves the app running in the tray.
pub fn keeps_running(cx: &App) -> bool {
    cx.try_global::<Desktop>()
        .is_some_and(|desktop| desktop.keep_running && desktop.has_tray())
}

/// The Dock icon's badge for `unread` messages.
#[cfg(any(target_os = "macos", test))]
fn dock_badge(unread: usize) -> Option<String> {
    (unread > 0).then(|| unread.to_string())
}

/// What the tray icon shows and its menu's switches.
#[cfg(any(target_os = "linux", windows))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TrayState {
    unread: usize,
    quiet: bool,
    keep_running: bool,
}

/// Makes `bar` move the window on macOS, where the title bar is transparent and the top bar
/// stands in for it ([`crate::window_options`]); a double click zooms or minimises as the user
/// set. As GPUI Kit's `TitleBar` does: a press a control took (it prevents the default) never
/// moves the window. Elsewhere the system title bar moves it, and `bar` is left as it is.
pub(crate) fn drag_area(bar: Stateful<Div>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    if !cfg!(target_os = "macos") {
        return bar;
    }
    let pressed = window.use_state(cx, |_, _| false);
    bar.on_double_click(|_, window, _| window.titlebar_double_click())
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(&pressed, |pressed, _, window, _| {
                *pressed = !window.default_prevented();
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            window.listener_for(&pressed, |pressed, _, _, _| *pressed = false),
        )
        .on_mouse_move(
            window.listener_for(&pressed, |pressed, event: &MouseMoveEvent, window, cx| {
                let moving = *pressed && event.pressed_button == Some(MouseButton::Left);
                *pressed = false;
                if moving {
                    cx.stop_active_drag(window);
                    window.start_window_move();
                }
            }),
        )
        .on_mouse_down_out(window.listener_for(&pressed, |pressed, _, _, _| *pressed = false))
}

impl Desktop {
    #[cfg(any(test, feature = "driver"))]
    fn detached() -> Desktop {
        Desktop {
            notifier: Notifier::default(),
            keep_running: true,
            viewing: Vec::new(),
            unread: 0,
            saves: None,
            changed: None,
            shown: BTreeMap::new(),
            requests: async_channel::unbounded().0,
            #[cfg(any(target_os = "linux", windows))]
            tray: None,
        }
    }

    #[cfg(any(target_os = "linux", windows))]
    fn has_tray(&self) -> bool {
        self.tray.is_some()
    }

    /// The Dock keeps a macOS app running with no window, as the tray does on Linux.
    #[cfg(target_os = "macos")]
    fn has_tray(&self) -> bool {
        true
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn has_tray(&self) -> bool {
        false
    }

    #[cfg(any(target_os = "linux", windows))]
    fn tray_state(&self) -> TrayState {
        TrayState {
            unread: self.unread,
            quiet: self.notifier.quiet(),
            keep_running: self.keep_running,
        }
    }

    /// Returns the ids to close: `id` when its mail is gone, else the oldest beyond [`MAX_SHOWN`].
    fn record_shown(&mut self, alert: AlertId, id: u32) -> Vec<u32> {
        if !self.notifier.shown(alert) {
            return vec![id];
        }
        self.shown.insert(alert, id);
        let excess = self.shown.len().saturating_sub(MAX_SHOWN);
        (0..excess)
            .filter_map(|_| self.shown.pop_first())
            .map(|(_, id)| id)
            .collect()
    }

    /// Forgets `gone` mail. Returns the ids of the notifications on screen it left with no
    /// mail, or `None` when it left none of them without mail.
    fn withdraw(&mut self, gone: &[MailKey]) -> Option<Vec<u32>> {
        let withdrawn = self.notifier.withdraw(gone);
        if withdrawn.is_empty() {
            return None;
        }
        Some(self.take_shown(&withdrawn))
    }

    fn take_shown(&mut self, alerts: &[AlertId]) -> Vec<u32> {
        alerts
            .iter()
            .filter_map(|alert| self.shown.remove(alert))
            .collect()
    }

    fn take_on_screen(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.shown).into_values().collect()
    }
}

fn handle(request: &Request, cx: &mut App) {
    match *request {
        Request::Open(key) => {
            #[cfg(target_os = "macos")]
            cx.activate(true);
            crate::open_inbox(key, cx);
        }
        Request::OpenNewest(ref mail) => {
            #[cfg(target_os = "macos")]
            cx.activate(true);
            crate::select_in_inbox(newest_unread(mail, cx), cx);
        }
        Request::Quit => cx.quit(),
        Request::SetQuiet(quiet) => {
            let held = cx.global_mut::<Desktop>().notifier.set_quiet(quiet);
            save(cx);
            update_tray(cx);
            cx.refresh_windows();
            show(held, cx);
        }
        Request::SetKeepRunning(keep_running) => {
            cx.global_mut::<Desktop>().keep_running = keep_running;
            save(cx);
            update_tray(cx);
            cx.refresh_windows();
        }
        Request::Shown(alert, id) => {
            let unwanted = cx.global_mut::<Desktop>().record_shown(alert, id);
            save(cx);
            close(unwanted, cx);
        }
        Request::Closed(alert) => {
            cx.global_mut::<Desktop>().shown.remove(&alert);
        }
    }
}

fn withdraw(gone: &[MailKey], cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    let Some(ids) = cx.global_mut::<Desktop>().withdraw(gone) else {
        return;
    };
    save(cx);
    close(ids, cx);
}

fn show(alerts: impl IntoIterator<Item = Alert>, cx: &mut App) {
    let notices: Vec<Notice> = alerts.into_iter().map(|alert| notice(alert, cx)).collect();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let requests = cx.global::<Desktop>().requests.clone();
        for notice in notices {
            platform::show(notice, requests.clone());
        }
    }
    #[cfg(windows)]
    if !notices.is_empty() {
        let requests = cx.global::<Desktop>().requests.clone();
        cx.background_spawn(async move {
            for notice in notices {
                windows::show(notice, &requests);
            }
        })
        .detach();
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = notices;
}

fn close(ids: Vec<u32>, cx: &mut App) {
    #[cfg(target_os = "linux")]
    if !ids.is_empty() {
        cx.background_spawn(linux::close(ids)).detach();
    }
    #[cfg(windows)]
    if !ids.is_empty() {
        cx.background_spawn(async move { windows::close(&ids) }).detach();
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = (ids, cx);
}

fn update_tray(cx: &mut App) {
    #[cfg(target_os = "macos")]
    macos::show_badge(dock_badge(cx.global::<Desktop>().unread).as_deref());
    #[cfg(target_os = "linux")]
    {
        let desktop = cx.global::<Desktop>();
        if let Some(tray) = desktop.tray.clone() {
            let state = desktop.tray_state();
            cx.background_spawn(async move { tray.update(|tray| tray.state = state).await })
                .detach();
        }
    }
    #[cfg(windows)]
    {
        let desktop = cx.global::<Desktop>();
        if let Some(tray) = &desktop.tray {
            tray.show(desktop.tray_state());
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = cx;
}

fn save(cx: &App) {
    let desktop = cx.global::<Desktop>();
    if let Some(saves) = &desktop.saves {
        let _ = saves.try_send(state(&desktop.notifier, desktop.keep_running));
    }
}

fn state(notifier: &Notifier, keep_running: bool) -> String {
    let mut text = notifier.save();
    if !keep_running {
        text += QUIT_ON_CLOSE;
        text.push('\n');
    }
    text
}

/// Reads what [`state`] wrote. The notifier skips the keep-running line as one it doesn't know.
fn load(text: &str) -> (Notifier, Vec<Alert>, bool) {
    let (notifier, recovered) = Notifier::load(text);
    let keep_running = !text.lines().any(|line| line == QUIT_ON_CLOSE);
    (notifier, recovered, keep_running)
}

/// Writes each state sent to it to `path`, off the UI thread and in order; a state that a newer
/// one overtook before its turn is skipped.
fn spawn_writer(path: PathBuf, cx: &App) -> async_channel::Sender<String> {
    let (saves, received) = async_channel::unbounded::<String>();
    cx.spawn(async move |cx| {
        while let Ok(mut text) = received.recv().await {
            while let Ok(newer) = received.try_recv() {
                text = newer;
            }
            let changed = cx.update(|cx| cx.global_mut::<Desktop>().changed.take());
            let path = path.clone();
            let writing = cx.background_spawn(async move {
                write_replacing(&path, &text).map_err(|error| {
                    log::warn!("can't save the notification queue to {}: {error}", path.display());
                    let still = std::fs::read_to_string(&path).unwrap_or_default();
                    (error.to_string(), still)
                })
            });
            let written = writing.await;
            if let Some(changed) = changed {
                cx.update(|cx| answer(&changed, written, cx));
            }
        }
    })
    .detach();
    saves
}

fn write_replacing(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let written = path.with_extension("new");
    std::fs::write(&written, text)?;
    std::fs::rename(written, path)
}

/// `$XDG_STATE_HOME/rust-mail/notifications`, by default under `~/.local/state`; under
/// `%LOCALAPPDATA%` on Windows.
fn state_file() -> Option<PathBuf> {
    if cfg!(windows) {
        return Some(dirs::data_local_dir()?.join(STATE_FILE));
    }
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/state")))?;
    Some(state_home.join(STATE_FILE))
}

fn notice(alert: Alert, cx: &App) -> Notice {
    let (title, body, opens) = match alert.kind {
        AlertKind::Message {
            key,
            from,
            subject,
            encrypted,
        } => {
            let body = if encrypted {
                "Encrypted message".into()
            } else {
                labels::subject(subject.as_deref())
            };
            (labels::sender(from.as_ref()), body, Request::Open(Some(key)))
        }
        AlertKind::Summary { mail } => {
            let (accounts, senders) = crate::kept_mail(cx).map_or_default(|kept| {
                let kept = kept.read(cx);
                (accounts_of(&mail, kept), senders_of(&mail, kept))
            });
            (
                summary_title(mail.len(), &accounts),
                summary_body(&senders),
                Request::OpenNewest(mail),
            )
        }
    };
    Notice {
        id: alert.id,
        title,
        body,
        sound: alert.sound,
        opens,
    }
}

fn accounts_of(mail: &[MailKey], kept: &Mail) -> Vec<String> {
    let accounts = kept.accounts().iter();
    accounts
        .filter(|state| mail.iter().any(|key| key.account == state.account.id))
        .map(AccountState::label)
        .collect()
}

/// Up to three senders of `mail`, each once: two to name, and whether there are others.
fn senders_of(mail: &[MailKey], kept: &Mail) -> Vec<String> {
    let mut senders = Vec::new();
    for key in mail.iter().take(SENDERS_AMONG) {
        let message = kept.store().message_at(key.mailbox, key.uid).ok().flatten();
        let Some(from) = message.and_then(|message| message.envelope.from.into_iter().next()) else {
            continue;
        };
        let sender = labels::sender(Some(&from));
        if !senders.contains(&sender) {
            senders.push(sender);
        }
        if senders.len() == 3 {
            break;
        }
    }
    senders
}

fn summary_title(count: usize, accounts: &[String]) -> String {
    let messages = match count {
        1 => "1 new message".to_owned(),
        count => format!("{count} new messages"),
    };
    match accounts {
        [] => messages,
        [account] => format!("{messages} in {account}"),
        accounts => format!("{messages} in {} accounts", accounts.len()),
    }
}

fn summary_body(senders: &[String]) -> String {
    match senders {
        [first, second, _, ..] => format!("{first}, {second} and others"),
        senders => senders.join(", "),
    }
}

/// The first of `mail` that is still there and unread, else its first.
fn newest_unread(mail: &[MailKey], cx: &App) -> Option<MailKey> {
    let unread = crate::kept_mail(cx).and_then(|kept| {
        let store = kept.read(cx).store();
        mail.iter().find(|key| {
            let message = store.message_at(key.mailbox, key.uid).ok().flatten();
            message.is_some_and(|message| !message.flags.seen)
        })
    });
    unread.or(mail.first()).copied()
}

/// The tray icon's tooltip line.
#[cfg(any(target_os = "linux", windows))]
fn unread_label(unread: usize) -> String {
    match unread {
        0 => "No unread mail".into(),
        1 => "1 unread message".into(),
        unread => format!("{unread} unread messages"),
    }
}

#[cfg(test)]
mod tests {
    use engine::{Address, MailboxRole, NewMail, Uid};

    use super::*;

    fn message(from: Option<Address>, subject: Option<&str>, encrypted: bool) -> Alert {
        Alert {
            id: AlertId(1),
            kind: AlertKind::Message {
                key: MailKey {
                    account: AccountId(1),
                    mailbox: MailboxId(1),
                    uid: Uid::new(1).unwrap(),
                },
                from,
                subject: subject.map(Into::into),
                encrypted,
            },
            sound: false,
        }
    }

    fn grace(name: Option<&str>) -> Address {
        Address {
            name: name.map(Into::into),
            email: "grace@example.org".into(),
        }
    }

    #[gpui_kit::test]
    fn a_click_on_a_message_opens_it(cx: &mut gpui_kit::TestAppContext) {
        let alert = message(Some(grace(None)), Some("Lunch?"), false);
        let AlertKind::Message { key, .. } = alert.kind else {
            unreachable!("message() makes a message alert");
        };
        let opens = cx.update(|cx| notice(alert, cx).opens);
        assert_eq!(opens, Request::Open(Some(key)));
    }

    #[gpui_kit::test]
    fn a_message_shows_its_sender_name_and_subject(cx: &mut gpui_kit::TestAppContext) {
        let alert = message(Some(grace(Some("Grace Hopper"))), Some("Lunch?"), false);
        let notice = cx.update(|cx| notice(alert, cx));
        assert_eq!((&*notice.title, &*notice.body), ("Grace Hopper", "Lunch?"));
    }

    #[gpui_kit::test]
    fn a_sender_without_a_name_shows_the_address(cx: &mut gpui_kit::TestAppContext) {
        let alert = message(Some(grace(None)), Some("Lunch?"), false);
        assert_eq!(cx.update(|cx| notice(alert, cx).title), "grace@example.org");
    }

    #[gpui_kit::test]
    fn an_encrypted_message_says_so_instead_of_a_subject(cx: &mut gpui_kit::TestAppContext) {
        let alert = message(Some(grace(None)), None, true);
        assert_eq!(cx.update(|cx| notice(alert, cx).body), "Encrypted message");
    }

    #[test]
    fn the_dock_badge_is_the_unread_count_and_nothing_at_zero() {
        assert_eq!(
            [0, 1, 1200].map(dock_badge),
            [None, Some("1".into()), Some("1200".into())]
        );
    }

    #[test]
    fn closing_the_window_quits_after_a_restart_once_keep_running_is_off() {
        let (_, _, keep_running) = load(&state(&Notifier::default(), false));
        assert!(!keep_running);
    }

    #[test]
    fn keep_running_is_on_by_default_and_survives_a_restart() {
        assert!(load("").2);
        assert!(load(&state(&Notifier::default(), true)).2);
    }

    #[test]
    fn the_keep_running_setting_leaves_the_queue_readable() {
        let mut notifier = Notifier::default();
        notifier.set_quiet(true);
        assert!(load(&state(&notifier, false)).0.quiet());
    }

    #[test]
    fn the_state_file_is_replaced_whole_in_a_new_directory() {
        let dir = std::env::temp_dir().join(format!("rust-mail-desktop-{}", std::process::id()));
        let path = dir.join("state/notifications");
        write_replacing(&path, "old").unwrap();
        write_replacing(&path, "new").unwrap();
        let entries = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!((text.as_str(), entries), ("new", 1));
    }

    #[test]
    fn a_second_instance_cannot_take_the_lock_while_the_first_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/notifications.lock");
        let first = lock(&path).unwrap();
        assert!(lock(&path).is_err());
        drop(first);
        assert!(lock(&path).is_ok());
    }

    #[test]
    fn an_unusable_state_directory_still_lets_the_app_start() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, "").unwrap();
        let held = lock(&blocker.join("state/notifications.lock"));
        assert!(matches!(held, Ok(None)));
    }

    fn new_mail(uid: u32) -> NewMail {
        NewMail {
            key: MailKey {
                account: AccountId(1),
                mailbox: MailboxId(1),
                uid: Uid::new(uid).unwrap(),
            },
            from: Some(grace(None)),
            subject: Some("Lunch?".into()),
            seen: false,
        }
    }

    #[test]
    fn quitting_closes_every_notification_the_server_shows() {
        let mut desktop = Desktop::detached();
        let alerts = desktop.notifier.arrived(&[new_mail(1), new_mail(2)], &[]);
        let unwanted: Vec<u32> = alerts
            .iter()
            .zip([7, 9])
            .flat_map(|(alert, id)| desktop.record_shown(alert.id, id))
            .collect();
        assert!(unwanted.is_empty());
        assert_eq!(desktop.take_on_screen(), [7, 9]);
        assert!(desktop.take_on_screen().is_empty());
    }

    #[test]
    fn a_notification_whose_mail_went_on_its_way_is_closed_at_once() {
        let mut desktop = Desktop::detached();
        let alerts = desktop.notifier.arrived(&[new_mail(1)], &[]);
        desktop.notifier.withdraw(&[new_mail(1).key]);
        assert_eq!(desktop.record_shown(alerts[0].id, 7), [7]);
        assert!(desktop.take_on_screen().is_empty());
    }

    #[test]
    fn mail_marked_read_here_closes_its_notifications() {
        let mut desktop = Desktop::detached();
        let alerts = desktop
            .notifier
            .arrived(&[new_mail(1), new_mail(2), new_mail(3)], &[]);
        for (alert, id) in alerts.iter().zip([7, 8, 9]) {
            desktop.record_shown(alert.id, id);
        }
        assert_eq!(
            desktop.withdraw(&[1, 2].map(|uid| new_mail(uid).key)),
            Some(vec![7, 8])
        );
        assert_eq!(desktop.take_on_screen(), [9]);
    }

    #[test]
    fn marking_part_of_a_summary_read_keeps_it_on_screen() {
        let mut desktop = Desktop::detached();
        let mail: Vec<NewMail> = (1..=5).map(new_mail).collect();
        let alerts = desktop.notifier.arrived(&mail, &[]);
        desktop.record_shown(alerts[0].id, 7);
        assert_eq!(
            (
                desktop.withdraw(&[1, 2].map(|uid| new_mail(uid).key)),
                desktop.withdraw(&[3, 4, 5].map(|uid| new_mail(uid).key))
            ),
            (None, Some(vec![7]))
        );
    }

    #[gpui_kit::test]
    async fn the_tray_count_follows_the_unread_inbox_mail_in_the_store(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mail = cx.update(|cx| {
            cx.set_global(Desktop::detached());
            let mail = crate::Mail::open(profile, cx).unwrap();
            crate::keep_mail(mail.clone(), cx);
            mail
        });
        let unread = |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| cx.global::<Desktop>().unread);
        let mut counts = vec![unread(cx)];
        for _ in 0..2 {
            mail.update(cx, |mail, cx| {
                crate::demo::seed(mail.store_mut(), 0).unwrap();
                mail.reload(cx);
            });
            counts.push(unread(cx));
        }
        let newsletters = crate::demo::NEWSLETTERS.len();
        assert_eq!(counts, [0, newsletters, 2 * newsletters]);
    }

    #[gpui_kit::test]
    async fn mail_read_elsewhere_withdraws_its_notification(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let (mail, alert) = cx.update(|cx| {
            cx.set_global(Desktop::detached());
            let mail = crate::Mail::open(profile, cx).unwrap();
            crate::keep_mail(mail.clone(), cx);
            let alerts = cx.global_mut::<Desktop>().notifier.arrived(&[new_mail(1)], &[]);
            (mail, alerts[0].id)
        });
        let gone = InboxChange::Gone(vec![new_mail(1).key]);
        mail.update(cx, |_, cx| cx.emit(crate::MailEvent::Inbox(gone)));
        let still_wanted = cx.update(|cx| cx.global_mut::<Desktop>().notifier.shown(alert));
        assert!(!still_wanted);
    }

    #[gpui_kit::test]
    async fn the_tray_and_a_second_launch_bring_up_the_one_window(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            cx.set_global(Desktop::detached());
            let mail = crate::Mail::open(profile, cx).unwrap();
            crate::keep_mail(mail, cx);
        });
        for _ in 0..2 {
            cx.update(|cx| handle(&Request::Open(None), cx));
            cx.run_until_parked();
        }
        let active = cx.update(|cx| cx.active_window());
        assert_eq!((cx.windows().len(), active), (1, Some(cx.windows()[0])));
    }

    #[test]
    fn a_summary_counts_one_or_several_messages() {
        let work = ["Work".to_owned()];
        assert_eq!(
            [1, 5].map(|count| summary_title(count, &work)),
            ["1 new message in Work", "5 new messages in Work"]
        );
    }

    /// Opens `profile` with a demo account and keeps it, as `main` does. Answers with the Inbox's
    /// messages from the newest UID.
    fn keep_demo_mail(
        profile: crate::Profile,
        count: usize,
        cx: &mut gpui_kit::TestAppContext,
    ) -> Vec<MailKey> {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            start_detached(cx);
            let mail = Mail::open(profile, cx).unwrap();
            crate::keep_mail(mail.clone(), cx);
            mail.update(cx, |mail, cx| {
                let account = crate::demo::seed(mail.store_mut(), count).unwrap();
                mail.reload(cx);
                let mailboxes = mail.store().mailboxes(account).unwrap();
                let inbox = mailboxes.iter().find(|(_, m)| m.role == Some(MailboxRole::Inbox));
                let mailbox = inbox.unwrap().0;
                let newest_first = mail.store().uids(mailbox).unwrap().into_iter().rev();
                newest_first
                    .map(|uid| MailKey {
                        account,
                        mailbox,
                        uid,
                    })
                    .collect()
            })
        })
    }

    #[gpui_kit::test]
    fn a_summary_names_its_account_and_its_first_senders(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let mail = keep_demo_mail(crate::Profile::scratch(directory.path()), 20, cx);
        let notices = [1, mail.len()].map(|count| {
            let alert = Alert {
                id: AlertId(1),
                kind: AlertKind::Summary {
                    mail: mail[..count].to_vec(),
                },
                sound: false,
            };
            let notice = cx.update(|cx| notice(alert, cx));
            (notice.title, notice.body)
        });
        let expected = [
            ("1 new message in demo1@example.org", "Example News"),
            (
                "25 new messages in demo1@example.org",
                "Example News, Slow Reading and others",
            ),
        ];
        assert_eq!(
            notices,
            expected.map(|(title, body)| (title.to_owned(), body.to_owned()))
        );
    }

    #[test]
    fn a_summary_of_several_accounts_says_how_many() {
        let accounts = ["Work", "Home"].map(str::to_owned);
        assert_eq!(summary_title(3, &accounts), "3 new messages in 2 accounts");
    }

    #[gpui_kit::test]
    async fn a_click_on_a_summary_selects_the_newest_message_still_new(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let mail = keep_demo_mail(crate::Profile::scratch(directory.path()), 3, cx);
        let deleted = MailKey {
            uid: Uid::new(9999).unwrap(),
            ..mail[0]
        };
        let new = vec![deleted, mail[1], mail[2]];
        cx.update(|cx| handle(&Request::OpenNewest(new), cx));
        cx.run_until_parked();
        let selected = cx.update(|cx| {
            let Some(crate::MainWindow::Open { inbox, .. }) = cx.try_global() else {
                return None;
            };
            inbox.upgrade()?.read(cx).reader().read(cx).key()
        });
        assert_eq!(selected, Some(mail[1]));
    }

    #[gpui_kit::test]
    fn mail_arriving_under_do_not_disturb_is_saved_for_its_summary(cx: &mut gpui_kit::TestAppContext) {
        let (saves, saved) = async_channel::unbounded();
        let mut quiet = Desktop {
            saves: Some(saves),
            ..Desktop::detached()
        };
        quiet.notifier.set_quiet(true);
        cx.update(|cx| {
            cx.set_global(quiet);
            mail_changed(InboxChange::Arrived(vec![new_mail(1), new_mail(2)]), cx);
        });
        let mut restarted = load(&saved.try_recv().unwrap()).0;
        let mail = [2, 1].map(|uid| new_mail(uid).key).to_vec();
        assert_eq!(
            restarted.set_quiet(false).map(|alert| alert.kind),
            Some(AlertKind::Summary { mail })
        );
    }

    #[gpui_kit::test]
    async fn removing_an_account_drops_its_mail_held_under_do_not_disturb(cx: &mut gpui_kit::TestAppContext) {
        cx.executor().allow_parking();
        let directory = tempfile::tempdir().unwrap();
        let account = keep_demo_mail(crate::Profile::scratch(directory.path()), 1, cx)[0].account;
        let (saves, saved) = async_channel::unbounded();
        let removing = cx.update(|cx| {
            let desktop = cx.global_mut::<Desktop>();
            desktop.saves = Some(saves);
            desktop.notifier.set_quiet(true);
            let mut held = new_mail(1);
            held.key.account = account;
            mail_changed(InboxChange::Arrived(vec![held]), cx);
            let mail = crate::kept_mail(cx).unwrap().clone();
            mail.update(cx, |mail, cx| mail.remove_account(account, cx))
        });
        removing.await;
        let last_saved = std::iter::from_fn(|| saved.try_recv().ok()).last().unwrap();
        assert_eq!(load(&last_saved).0.set_quiet(false), None);
    }

    #[gpui_kit::test]
    fn a_change_made_again_before_it_is_written_is_answered_once(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notifications");
        std::fs::create_dir(path.with_extension("new")).unwrap();
        let [first, second] = cx.update(|cx| {
            start_on(path, cx);
            [false, true].map(|on| change(|cx| set_notifies(on, cx), cx))
        });
        cx.run_until_parked();
        assert!(first.try_recv().is_err_and(|error| error.is_closed()));
        assert!(second.try_recv().unwrap().is_err());
        assert!(cx.update(|cx| notifies(cx)));
    }

    struct Switches {
        seen: std::rc::Rc<std::cell::Cell<(bool, bool)>>,
    }

    impl gpui_kit::Render for Switches {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            cx: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            self.seen.set((notifies(cx), wants_to_keep_running(cx)));
            gpui_kit::div()
        }
    }

    #[gpui_kit::test]
    async fn the_notification_switches_redraw_when_changed(cx: &mut gpui_kit::TestAppContext) {
        let seen = std::rc::Rc::new(std::cell::Cell::new((true, true)));
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Desktop::detached());
        });
        let opening = cx.update(|cx| {
            let seen = seen.clone();
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |_, cx| {
                cx.new(|_| Switches { seen })
            })
        });
        opening.await.expect("open the window");
        cx.run_until_parked();
        cx.update(|cx| {
            set_notifies(false, cx);
            set_keep_running(false, cx);
        });
        cx.run_until_parked();
        assert_eq!(seen.get(), (false, false));
    }
}
