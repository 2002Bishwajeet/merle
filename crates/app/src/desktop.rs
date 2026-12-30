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
pub(crate) use macos::{any_window_miniaturized, panel_takes, show_about_panel};
#[cfg(windows)]
use windows as platform;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use engine::{
    AccountId, Address, Alert, AlertId, AlertKind, Category, FILING_WAIT, IconNumber, InboxChange, MailKey,
    MailboxId, NewMail, Notifier, NotifyShows, Settings, Uid,
};
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::{
    App, AppContext as _, Div, Global, InteractiveElement as _, MouseButton, MouseMoveEvent, SharedString,
    Stateful, Task, Window,
};
use jiff::tz::TimeZone;
use mail_render::{Bytes, Sheet};

use crate::mail::AccountState;
use crate::{Mail, format};

/// More notifications than this on screen close the oldest: on Linux each one holds a D-Bus
/// connection.
const MAX_SHOWN: usize = 5;
/// How many of a summary's messages, from the newest, are looked up for the senders it names.
const SENDERS_AMONG: usize = 50;
/// How often a quiet time looks whether it is over. A timer stands still while the computer sleeps, so
/// one set for the end would come late.
const CLOCK_CHECK: Duration = Duration::from_secs(60);
/// The bundle the installer makes (`package.metadata.packager` in crates/app/Cargo.toml): macOS shows
/// its name and icon, and keeps its permission. A build run outside it shows no notifications.
const BUNDLE: &str = "io.github.2002bishwajeet.merle";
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
    PauseUntilTomorrow,
    Resume,
    SetKeepRunning(bool),
    /// The system has the user's answer to [`ask_permission`].
    Answered,
    /// The notification server shows `AlertId` under this id; macOS shows every one under 0.
    Shown(AlertId, u32),
    Closed(AlertId),
}

/// A notification as the platform shows it.
#[cfg_attr(test, derive(Debug))]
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
    /// The number on the icon, or `None` when the user wants none.
    unread: Option<usize>,
    /// Whether [`ask_permission`] has asked in this run.
    asked: bool,
    /// Looks at the clock again while a quiet time that ends by itself lasts.
    watching_clock: Option<Task<()>>,
    saves: Option<async_channel::Sender<String>>,
    /// Hears how the user's last change of a switch was written, until its write starts.
    changed: Option<async_channel::Sender<Kept>>,
    shown: BTreeMap<AlertId, u32>,
    requests: async_channel::Sender<Request>,
    /// What the platform would have been given to show.
    #[cfg(test)]
    told: Vec<Notice>,
    /// Each badge the Dock icon would have been given.
    #[cfg(test)]
    badges: Vec<Option<String>>,
    /// What the computer's clock says, when a test sets it.
    #[cfg(test)]
    clock: Option<SystemTime>,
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
    let (notifier, keep_running) = load(&std::fs::read_to_string(&path).unwrap_or_default());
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
    let (notifier, keep_running) = load(&saved);
    let (requests, received) = async_channel::unbounded();
    cx.set_global(Desktop {
        notifier,
        keep_running,
        viewing: Vec::new(),
        unread: None,
        asked: false,
        watching_clock: None,
        saves: state_file.map(|path| spawn_writer(path, cx)),
        changed: None,
        shown: BTreeMap::new(),
        requests: requests.clone(),
        #[cfg(test)]
        told: Vec::new(),
        #[cfg(test)]
        badges: Vec::new(),
        #[cfg(test)]
        clock: None,
        #[cfg(any(target_os = "linux", windows))]
        tray: None,
    });
    cx.spawn(async move |cx| {
        // What to show and name takes the mail and its settings, which the caller keeps open after this.
        cx.update(recover);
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
    {
        linux::spawn_tray(requests, cx);
        linux::heed_memory_warnings(cx);
    }
    #[cfg(windows)]
    windows::start(requests, cx);
}

/// What the print dialog would have been given, each with its title, for the tests that set it.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Printed(pub(crate) Vec<(String, Bytes)>);

#[cfg(test)]
impl Global for Printed {}

/// Opens the system's print dialog over `window` and prints `pdf`, named `title`, as the user says
/// there. Fails with why it couldn't, never because the user called it off.
pub(crate) fn print(title: String, pdf: Bytes, window: &Window, cx: &mut App) -> Task<Result<(), String>> {
    #[cfg(test)]
    if cx.has_global::<Printed>() {
        cx.global_mut::<Printed>().0.push((title, pdf));
        return Task::ready(Ok(()));
    }
    platform::print(title, pdf, window, cx)
}

/// The paper the system prints on.
pub(crate) fn paper() -> Sheet {
    platform::paper()
}

/// Reports what sync changed in an Inbox, as [`engine::InboxChanges`] tells it: new mail
/// notifies, and mail read, moved or deleted anywhere withdraws its notification.
pub fn mail_changed(change: InboxChange, cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    match change {
        InboxChange::Arrived(mail) => {
            follow_clock(cx);
            let (viewing, settings) = (viewing(cx), settings(cx));
            let notifier = &mut cx.global_mut::<Desktop>().notifier;
            let alerts = notifier.arrived(&mail, &viewing, &settings);
            save(cx);
            show(alerts, cx);
            wait_for_filing(cx);
        }
        InboxChange::Gone(gone) => withdraw(&gone, cx),
    }
}

/// The mailboxes whose list the user has in front of them.
fn viewing(cx: &App) -> Vec<MailboxId> {
    match cx.active_window() {
        Some(_) => cx.global::<Desktop>().viewing.clone(),
        None => Vec::new(),
    }
}

fn settings(cx: &App) -> Settings {
    crate::kept_mail(cx).map_or_default(|kept| kept.read(cx).settings().clone())
}

/// Some mail may have been filed under a category: what notifies only from Primary may go now.
pub fn mail_filed(cx: &mut App) {
    raise_filed(&[], cx);
}

/// Raises what is filed already of the mail that waits for it, and the rest once it had
/// [`FILING_WAIT`].
fn wait_for_filing(cx: &mut App) {
    raise_filed(&[], cx);
    let waiting = cx.global::<Desktop>().notifier.waiting();
    if waiting.is_empty() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FILING_WAIT).await;
        cx.update(|cx| raise_filed(&waiting, cx));
    })
    .detach();
}

/// Raises the waiting mail of each account that has it all filed by now, so mail that came together
/// is announced together. That among `overdue` waits for no other, and counts as filed in Primary if
/// it isn't.
fn raise_filed(overdue: &[MailKey], cx: &mut App) {
    let waiting = cx
        .try_global::<Desktop>()
        .map_or_default(|desktop| desktop.notifier.waiting());
    let Some(kept) = crate::kept_mail(cx).filter(|_| !waiting.is_empty()) else {
        return;
    };
    let store = kept.read(cx).store();
    let mail: Vec<(NewMail, Option<Category>)> = waiting
        .into_iter()
        .filter_map(|key| {
            let message = store.message_at(key.mailbox, key.uid).ok().flatten()?;
            let filed = store.filed_under(message.id).ok().flatten();
            let category = filed.or(overdue.contains(&key).then_some(Category::Primary));
            Some((NewMail::of(key, &message.envelope, message.flags.seen), category))
        })
        .collect();
    let unfiled = mail.iter().filter(|(_, category)| category.is_none());
    let unfiled: HashSet<AccountId> = unfiled.map(|(mail, _)| mail.key.account).collect();
    let filed: Vec<(NewMail, Category)> = mail
        .into_iter()
        .filter(|(mail, _)| overdue.contains(&mail.key) || !unfiled.contains(&mail.key.account))
        .filter_map(|(mail, category)| Some((mail, category?)))
        .collect();
    if filed.is_empty() {
        return;
    }
    follow_clock(cx);
    let (viewing, settings) = (viewing(cx), settings(cx));
    let notifier = &mut cx.global_mut::<Desktop>().notifier;
    let alerts = notifier.filed(&filed, &viewing, &settings);
    save(cx);
    show(alerts, cx);
}

/// Raises what the last run queued and never showed, unless it is a quiet time.
fn recover(cx: &mut App) {
    follow_clock(cx);
    raise_held(cx);
    wait_for_filing(cx);
}

/// Raises the mail held in a quiet time, now over, or by the last run.
fn raise_held(cx: &mut App) {
    forget_unchosen(cx);
    let settings = settings(cx);
    let held = cx.global_mut::<Desktop>().notifier.recovered(&settings);
    show(held, cx);
}

fn now(cx: &App) -> SystemTime {
    #[cfg(test)]
    if let Some(now) = cx.global::<Desktop>().clock {
        return now;
    }
    let _ = cx;
    SystemTime::now()
}

/// Begins or ends a quiet time as the clock says, before mail is raised and every [`CLOCK_CHECK`] while
/// one lasts. The end of one raises what came in it.
fn follow_clock(cx: &mut App) {
    let (now, zone, settings) = (now(cx), TimeZone::system(), settings(cx));
    let notifier = &mut cx.global_mut::<Desktop>().notifier;
    let was_paused = notifier.paused_until(&zone).is_some();
    let ended = notifier.follow_clock(now, &zone, &settings);
    let resumed = was_paused && notifier.paused_until(&zone).is_none();
    if ended || resumed {
        quiet_changed(ended, cx);
    } else if was_paused {
        // The day a pause ends on is called "Today" once midnight passed.
        cx.refresh_windows();
    }
    watch_clock(cx);
}

fn watch_clock(cx: &mut App) {
    let waits = cx.global::<Desktop>().notifier.waits_for_clock();
    let watching = waits.then(|| {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(CLOCK_CHECK).await;
            cx.update(follow_clock);
        })
    });
    cx.global_mut::<Desktop>().watching_clock = watching;
}

/// Shows and keeps what makes it a quiet time now, and raises what came in the one that `ended`.
fn quiet_changed(ended: bool, cx: &mut App) {
    if ended {
        raise_held(cx);
    }
    save(cx);
    update_tray(cx);
    cx.refresh_windows();
}

/// Drops the mail held for a summary that the user has since chosen not to hear of.
fn forget_unchosen(cx: &mut App) {
    let Some(kept) = crate::kept_mail(cx) else { return };
    let kept = kept.read(cx);
    let category = |key: MailKey| {
        let message = kept.store().message_at(key.mailbox, key.uid).ok().flatten()?;
        kept.store().category(message.id).ok().flatten()
    };
    let mut unchosen = cx.global::<Desktop>().notifier.unshown();
    unchosen.retain(|&key| {
        !kept
            .settings()
            .notifies(key.account, category(key).unwrap_or_default())
    });
    withdraw(&unchosen, cx);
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

/// The unread count the tray, or the Dock icon on macOS, shows; `None` shows none.
pub fn set_unread(count: Option<usize>, cx: &mut App) {
    if cx
        .try_global::<Desktop>()
        .is_some_and(|desktop| desktop.unread != count)
    {
        cx.global_mut::<Desktop>().unread = count;
        update_tray(cx);
    }
}

/// Asks the system, once in a run, to allow notifications and the number on the icon, as soon as there
/// is an account and the user has either on. Only macOS wants to be asked, and only by an app bundle:
/// elsewhere the answer is there at once.
pub(crate) fn ask_permission(cx: &mut App) {
    let due = cx.try_global::<Desktop>().is_some_and(|desktop| !desktop.asked)
        && crate::kept_mail(cx).is_some_and(|kept| {
            let kept = kept.read(cx);
            let numbered = kept.settings().icon_number != IconNumber::None;
            !kept.accounts().is_empty() && (numbered || notifies(cx))
        });
    if !due {
        return;
    }
    let desktop = cx.global_mut::<Desktop>();
    desktop.asked = true;
    let requests = desktop.requests.clone();
    #[cfg(target_os = "macos")]
    if crate::update::Install::detect().in_app_bundle() {
        cx.background_spawn(async move { macos::ask_permission(requests) })
            .detach();
        return;
    }
    let _ = requests.try_send(Request::Answered);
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

/// Whether the system lets Merle show notifications, or `None` where it doesn't say. Only macOS does, and
/// only once the user has answered it.
pub(crate) fn allowed(cx: &App) -> Task<Option<bool>> {
    #[cfg(target_os = "macos")]
    if crate::update::Install::detect().in_app_bundle() {
        let (answer, answered) = async_channel::bounded(1);
        return cx.background_spawn(async move {
            macos::allowed(answer);
            answered.recv().await.ok().flatten()
        });
    }
    let _ = cx;
    Task::ready(None)
}

/// Opens the page of the system's settings that lets Merle show notifications.
pub(crate) fn open_system_settings(cx: &App) {
    cx.open_url(&format!(
        "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id={BUNDLE}"
    ));
}

/// That notifications are paused and until when, or `None` when they aren't paused.
pub fn paused(cx: &App) -> Option<SharedString> {
    paused_until(cx).map(|when| text!("notifications.paused_until", when = when))
}

/// Until when notifications are paused, if they are: "Tomorrow, 08:00".
pub(crate) fn paused_until(cx: &App) -> Option<String> {
    let zone = TimeZone::system();
    let until = cx.try_global::<Desktop>()?.notifier.paused_until(&zone)?;
    Some(format::when(until, now(cx), &zone))
}

/// Pauses the notifications until tomorrow morning, or resumes them.
pub fn set_paused(paused: bool, cx: &mut App) {
    if cx.has_global::<Desktop>() {
        handle(&pause_request(paused), cx);
    }
}

fn pause_request(pause: bool) -> Request {
    match pause {
        true => Request::PauseUntilTomorrow,
        false => Request::Resume,
    }
}

/// What the palette and the tray call the command that pauses the notifications, or ends their pause.
pub(crate) fn pause_label(paused: bool) -> SharedString {
    match paused {
        true => text!("notifications.resume"),
        false => text!("notifications.pause"),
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
        let (kept, keep_running) = load(&still);
        set_notifies(!kept.quiet(), cx);
        set_keep_running(keep_running, cx);
        let (now, zone, settings) = (now(cx), TimeZone::system(), settings(cx));
        let notifier = &mut cx.global_mut::<Desktop>().notifier;
        let ended = notifier.take_pause(&kept, now, &zone, &settings);
        quiet_changed(ended, cx);
        watch_clock(cx);
        error
    });
    let _ = changed.try_send(kept);
}

/// Whether closing the last window leaves the app running in the tray.
pub fn keeps_running(cx: &App) -> bool {
    #[cfg(feature = "driver")]
    if crate::reopen::times().is_some() {
        return true;
    }
    cx.try_global::<Desktop>()
        .is_some_and(|desktop| desktop.keep_running && desktop.has_tray())
}

/// The Dock icon's badge for `unread` messages.
#[cfg(any(target_os = "macos", test))]
fn dock_badge(unread: Option<usize>) -> Option<String> {
    unread
        .filter(|&unread| unread > 0)
        .map(|unread| unread.to_string())
}

/// The log's line when macOS allows Merle no `notifications` or no `number` on its icon.
#[cfg(target_os = "macos")]
fn denied(notifications: bool, number: bool) -> Option<&'static str> {
    match (notifications, number) {
        (true, true) => None,
        (true, false) => Some("macOS doesn't let Merle show a number on its icon"),
        (false, true) => Some("macOS doesn't let Merle show notifications"),
        (false, false) => Some("macOS doesn't let Merle show notifications or a number on its icon"),
    }
}

/// What the tray icon shows and its menu's switches.
#[cfg(any(target_os = "linux", windows))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TrayState {
    unread: Option<usize>,
    quiet: bool,
    paused: bool,
    keep_running: bool,
}

/// Makes `bar` move the window on macOS, where the title bar is transparent and the top bar
/// stands in for it ([`crate::window_options`]); a double click zooms or minimises as the user
/// set. As GPUI Kit's `TitleBar` does: a press a control took (it prevents the default) never
/// moves the window. Elsewhere the system title bar moves it, and `bar` is left as it is.
pub(crate) fn drag_area(bar: Stateful<Div>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    if !crate::MACOS {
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
            unread: None,
            asked: false,
            watching_clock: None,
            saves: None,
            changed: None,
            shown: BTreeMap::new(),
            requests: async_channel::unbounded().0,
            #[cfg(test)]
            told: Vec::new(),
            #[cfg(test)]
            badges: Vec::new(),
            #[cfg(test)]
            clock: None,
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
            paused: self.notifier.paused_until(&TimeZone::system()).is_some(),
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
            follow_clock(cx);
            let ended = cx.global_mut::<Desktop>().notifier.set_quiet(quiet);
            quiet_changed(ended, cx);
            ask_permission(cx);
        }
        Request::PauseUntilTomorrow => {
            let (now, zone, settings) = (now(cx), TimeZone::system(), settings(cx));
            let notifier = &mut cx.global_mut::<Desktop>().notifier;
            notifier.pause_until_tomorrow(now, &zone, &settings);
            quiet_changed(false, cx);
            watch_clock(cx);
        }
        Request::Resume => {
            let (now, zone, settings) = (now(cx), TimeZone::system(), settings(cx));
            let notifier = &mut cx.global_mut::<Desktop>().notifier;
            let ended = notifier.resume(now, &zone, &settings);
            quiet_changed(ended, cx);
            watch_clock(cx);
        }
        Request::SetKeepRunning(keep_running) => {
            cx.global_mut::<Desktop>().keep_running = keep_running;
            save(cx);
            update_tray(cx);
            cx.refresh_windows();
        }
        Request::Answered => {
            // The Dock may have dropped the badge set before the answer, and AppKit may skip an equal one.
            #[cfg(target_os = "macos")]
            macos::show_badge(None);
            update_tray(cx);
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
    #[cfg(test)]
    let notices = {
        cx.global_mut::<Desktop>().told.extend(notices);
        Vec::<Notice>::new()
    };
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

/// Shows the tray icon and its menu, if there is one, in the language in use.
pub(crate) fn show_tray(cx: &mut App) {
    if cx.has_global::<Desktop>() {
        update_tray(cx);
    }
}

fn update_tray(cx: &mut App) {
    #[cfg(test)]
    {
        let desktop = cx.global_mut::<Desktop>();
        desktop.badges.push(dock_badge(desktop.unread));
    }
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
fn load(text: &str) -> (Notifier, bool) {
    let keep_running = !text.lines().any(|line| line == QUIT_ON_CLOSE);
    (Notifier::load(text), keep_running)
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

/// The title and the body of the notification for a message `from` someone about `subject` in `account`,
/// when it `shows` that much.
pub(crate) fn sample(
    shows: NotifyShows,
    account: AccountId,
    from: Address,
    subject: String,
    cx: &App,
) -> (String, String) {
    let key = MailKey {
        account,
        mailbox: MailboxId(0),
        uid: const { Uid::new(1).expect("1 isn't zero") },
    };
    let alert = Alert {
        id: AlertId(0),
        kind: AlertKind::Message {
            key,
            from: Some(from),
            subject: Some(subject),
            encrypted: false,
        },
        shows,
        sound: false,
    };
    let Notice { title, body, .. } = notice(alert, cx);
    (title, body)
}

fn notice(alert: Alert, cx: &App) -> Notice {
    let names_senders = alert.shows != NotifyShows::OnlyThatMailCame;
    let kept = crate::kept_mail(cx).map(|kept| kept.read(cx));
    let account = |key: MailKey| {
        kept.filter(|kept| names_senders || kept.accounts().len() > 1)
            .and_then(|kept| account_of(key, kept))
    };
    let (title, body, opens) = match alert.kind {
        AlertKind::Message { key, .. } if !names_senders => {
            let title = match account(key) {
                None => text!("notify.new_mail"),
                Some(account) => text!("notify.new_mail_in", account = account),
            };
            (title.into(), String::new(), Request::Open(Some(key)))
        }
        AlertKind::Message {
            key,
            from,
            subject,
            encrypted,
        } => {
            let body = if alert.shows == NotifyShows::SenderOnly {
                String::new()
            } else if encrypted {
                text!("notify.encrypted").into()
            } else {
                format::subject(subject.as_deref())
            };
            (format::sender(from.as_ref()), body, Request::Open(Some(key)))
        }
        AlertKind::Summary { mail } => {
            let senders = kept
                .filter(|_| names_senders)
                .map_or_default(|kept| senders_of(&mail, kept));
            (
                summary_title(mail.len(), mail.first().and_then(|&key| account(key))),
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

fn account_of(key: MailKey, kept: &Mail) -> Option<String> {
    let mut accounts = kept.accounts().iter();
    accounts
        .find(|state| state.account.id == key.account)
        .map(AccountState::label)
}

/// Up to three senders of `mail`, each once: two to name, and whether there are others.
fn senders_of(mail: &[MailKey], kept: &Mail) -> Vec<String> {
    let mut senders = Vec::new();
    for key in mail.iter().take(SENDERS_AMONG) {
        let message = kept.store().message_at(key.mailbox, key.uid).ok().flatten();
        let Some(from) = message.and_then(|message| message.envelope.from.into_iter().next()) else {
            continue;
        };
        let sender = format::sender(Some(&from));
        if !senders.contains(&sender) {
            senders.push(sender);
        }
        if senders.len() == 3 {
            break;
        }
    }
    senders
}

fn summary_title(count: usize, account: Option<String>) -> String {
    match account {
        None => plural!("notify.new", count),
        Some(account) => plural!("notify.new_in", count, account = account),
    }
    .into()
}

fn summary_body(senders: &[String]) -> String {
    match senders {
        [first, second, _, ..] => text!("notify.and_others", first = first, second = second).into(),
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

/// The tray icon's tooltip line, empty when the user wants no number.
#[cfg(any(target_os = "linux", windows))]
fn unread_label(unread: Option<usize>) -> String {
    match unread {
        None => String::new(),
        Some(0) => text!("tray.no_unread").into(),
        Some(unread) => plural!("tray.unread", unread).into(),
    }
}

#[cfg(test)]
mod tests {
    use engine::{MailboxRole, NotifyMail};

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
            shows: NotifyShows::SenderAndSubject,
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
    fn a_message_shows_its_sender_and_only_what_the_settings_and_its_encryption_allow(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let named = || Some(grace(Some("Grace Hopper")));
        let sender_only = Alert {
            shows: NotifyShows::SenderOnly,
            ..message(named(), None, true)
        };
        let shown = [
            message(named(), Some("Lunch?"), false),
            message(Some(grace(None)), None, true),
            sender_only,
        ]
        .map(|alert| {
            let notice = cx.update(|cx| notice(alert, cx));
            (notice.title, notice.body)
        });
        let expected = [
            ("Grace Hopper", "Lunch?"),
            ("grace@example.org", "Encrypted message"),
            ("Grace Hopper", ""),
        ];
        assert_eq!(
            shown,
            expected.map(|(title, body)| (title.to_owned(), body.to_owned()))
        );
    }

    #[gpui_kit::test]
    fn the_sample_says_what_a_real_notification_would(cx: &mut gpui_kit::TestAppContext) {
        for shows in [
            NotifyShows::SenderAndSubject,
            NotifyShows::SenderOnly,
            NotifyShows::OnlyThatMailCame,
        ] {
            let AlertKind::Message { key, .. } = message(None, None, false).kind else {
                unreachable!("message() makes a message alert");
            };
            let mail = NewMail {
                key,
                from: Some(grace(Some("Grace Hopper"))),
                subject: Some("Lunch?".into()),
                encrypted: false,
                seen: false,
            };
            let settings = Settings {
                notify_shows: shows,
                ..Settings::default()
            };
            let alerts = Notifier::default().arrived(&[mail], &[], &settings);
            let [alert] = <[Alert; 1]>::try_from(alerts).expect("one message makes one alert");
            let (real, sample) = cx.update(|cx| {
                let real = notice(alert, cx);
                let from = grace(Some("Grace Hopper"));
                (
                    (real.title, real.body),
                    sample(shows, AccountId(1), from, "Lunch?".into(), cx),
                )
            });
            assert_eq!(sample, real, "{shows:?}");
        }
    }

    #[test]
    fn the_dock_badge_is_the_unread_count_and_nothing_at_zero() {
        assert_eq!(
            [None, Some(0), Some(1), Some(1200)].map(dock_badge),
            [None, None, Some("1".into()), Some("1200".into())]
        );
    }

    /// Keeps `profile`'s mail, which has no account yet, and answers with what the desktop hears.
    fn keep_no_account(
        profile: crate::Profile,
        cx: &mut gpui_kit::TestAppContext,
    ) -> async_channel::Receiver<Request> {
        let (requests, received) = async_channel::unbounded();
        cx.update(|cx| {
            cx.set_global(Desktop {
                requests,
                ..Desktop::detached()
            });
            let mail = Mail::open(profile, cx).unwrap();
            crate::keep_mail(mail, cx);
        });
        received
    }

    fn add_demo_account(cx: &mut gpui_kit::TestAppContext) {
        change(cx, |mail, cx| {
            crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
        });
    }

    #[gpui_kit::test]
    fn the_system_is_asked_once_there_is_an_account_and_something_to_show(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let heard = keep_no_account(crate::Profile::scratch(directory.path()), cx);
        change(cx, Mail::reload);
        let without_account = heard.len();
        add_demo_account(cx);
        let with_account = heard.len();
        add_demo_account(cx);
        choose(cx, |settings| settings.icon_number = IconNumber::Primary);
        cx.update(|cx| set_notifies(false, cx));
        assert_eq!((without_account, with_account, heard.len()), (0, 1, 1));
    }

    #[gpui_kit::test]
    fn turning_notifications_on_asks_the_system_when_the_icon_has_no_number(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let heard = keep_no_account(crate::Profile::scratch(directory.path()), cx);
        cx.update(|cx| set_notifies(false, cx));
        choose(cx, |settings| settings.icon_number = IconNumber::None);
        add_demo_account(cx);
        let with_neither = heard.len();
        cx.update(|cx| set_notifies(true, cx));
        assert_eq!((with_neither, heard.len()), (0, 1));
    }

    #[gpui_kit::test]
    fn the_number_is_set_again_once_the_system_answers(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        keep_demo_mail(crate::Profile::scratch(directory.path()), 0, cx);
        let badges = cx.update(|cx| {
            cx.global_mut::<Desktop>().badges.clear();
            handle(&Request::Answered, cx);
            std::mem::take(&mut cx.global_mut::<Desktop>().badges)
        });
        assert_eq!(badges, [Some(crate::demo::NEWSLETTERS.len().to_string())]);
    }

    #[test]
    fn keep_running_is_on_until_turned_off_and_survives_a_restart_with_the_queue() {
        assert!(load("").1, "on by default");
        let mut notifier = Notifier::default();
        notifier.set_quiet(true);
        for keep_running in [true, false] {
            let (queue, kept) = load(&state(&notifier, keep_running));
            assert_eq!((queue.quiet(), kept), (true, keep_running));
        }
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
            encrypted: false,
            seen: false,
        }
    }

    #[test]
    fn quitting_closes_every_notification_the_server_shows() {
        let mut desktop = Desktop::detached();
        let alerts = desktop
            .notifier
            .arrived(&[new_mail(1), new_mail(2)], &[], &Settings::default());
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
        let alerts = desktop
            .notifier
            .arrived(&[new_mail(1)], &[], &Settings::default());
        desktop.notifier.withdraw(&[new_mail(1).key]);
        assert_eq!(desktop.record_shown(alerts[0].id, 7), [7]);
        assert!(desktop.take_on_screen().is_empty());
    }

    #[test]
    fn mail_marked_read_here_closes_its_notifications() {
        let mut desktop = Desktop::detached();
        let alerts = desktop.notifier.arrived(
            &[new_mail(1), new_mail(2), new_mail(3)],
            &[],
            &Settings::default(),
        );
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
        let alerts = desktop.notifier.arrived(&mail, &[], &Settings::default());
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
        let mut counts = vec![unread(cx)];
        for _ in 0..2 {
            mail.update(cx, |mail, cx| {
                crate::demo::seed(mail.store_mut(), 0).unwrap();
                mail.reload(cx);
            });
            counts.push(unread(cx));
        }
        let newsletters = crate::demo::NEWSLETTERS.len();
        assert_eq!(counts, [0, newsletters, 2 * newsletters].map(Some));
    }

    #[gpui_kit::test]
    async fn mail_read_elsewhere_withdraws_its_notification(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let (mail, alert) = cx.update(|cx| {
            cx.set_global(Desktop::detached());
            let mail = crate::Mail::open(profile, cx).unwrap();
            crate::keep_mail(mail.clone(), cx);
            let alerts =
                cx.global_mut::<Desktop>()
                    .notifier
                    .arrived(&[new_mail(1)], &[], &Settings::default());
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
    fn a_summary_counts_its_messages_and_names_its_account() {
        assert_eq!(
            [
                summary_title(1, Some("Work".into())),
                summary_title(5, Some("Work".into())),
                summary_title(3, None),
            ],
            [
                "1 new message in Work",
                "5 new messages in Work",
                "3 new messages"
            ]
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

    fn unread(cx: &mut gpui_kit::TestAppContext) -> Option<usize> {
        cx.update(|cx| cx.global::<Desktop>().unread)
    }

    /// Changes the mail [`keep_demo_mail`] keeps.
    fn change<R>(
        cx: &mut gpui_kit::TestAppContext,
        change: impl FnOnce(&mut Mail, &mut gpui_kit::Context<Mail>) -> R,
    ) -> R {
        let changed = cx.update(|cx| {
            let mail = crate::kept_mail(cx).unwrap().clone();
            mail.update(cx, change)
        });
        cx.run_until_parked();
        changed
    }

    fn choose(cx: &mut gpui_kit::TestAppContext, choice: impl FnOnce(&mut Settings)) {
        change(cx, |mail, cx| mail.change_settings(choice, cx)).unwrap();
    }

    /// Stores `raw` as the newest mail of `mailbox`, the Inbox of the last demo account, as sync does.
    fn store_mail(cx: &mut gpui_kit::TestAppContext, raw: &[u8], mailbox: MailboxId) -> NewMail {
        change(cx, |mail, cx| {
            let account = mail.accounts().last().unwrap().account.id;
            let id = crate::demo::announce(mail.store_mut(), raw).unwrap().unwrap();
            mail.reload(cx);
            let envelope = mail.store().message(id).unwrap().unwrap().envelope;
            let uid = *mail.store().uids(mailbox).unwrap().last().unwrap();
            let key = MailKey {
                account,
                mailbox,
                uid,
            };
            NewMail::of(key, &envelope, false)
        })
    }

    fn arrive(cx: &mut gpui_kit::TestAppContext, mail: Vec<NewMail>) {
        cx.update(|cx| mail_changed(InboxChange::Arrived(mail), cx));
        cx.run_until_parked();
    }

    /// Files all mail under categories, and says so as the service does.
    fn file(cx: &mut gpui_kit::TestAppContext) {
        change(cx, |mail, cx| {
            crate::demo::file(mail.store_mut()).unwrap();
            mail.reload(cx);
        });
    }

    fn pass(cx: &mut gpui_kit::TestAppContext, time: std::time::Duration) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    /// The title and body of each notification the system was given since the last call.
    fn told(cx: &mut gpui_kit::TestAppContext) -> Vec<(String, String)> {
        let told = cx.update(|cx| std::mem::take(&mut cx.global_mut::<Desktop>().told));
        told.into_iter()
            .map(|notice| (notice.title, notice.body))
            .collect()
    }

    fn minutes_from_grace() -> Vec<(String, String)> {
        vec![("Grace Hopper".into(), "Minutes from Thursday".into())]
    }

    #[gpui_kit::test]
    fn only_that_mail_came_tells_the_system_no_name_address_or_subject(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_demo_mail(crate::Profile::scratch(directory.path()), 0, cx)[0].mailbox;
        choose(cx, |settings| {
            settings.notify_shows = NotifyShows::OnlyThatMailCame;
        });
        let mut mail: Vec<NewMail> = (0..6)
            .map(|_| store_mail(cx, crate::demo::UNDOWNLOADED, inbox))
            .collect();
        let four = mail.split_off(2);
        let one = mail.split_off(1);
        cx.update(|cx| set_notifies(false, cx));
        arrive(cx, mail);
        cx.update(|cx| set_notifies(true, cx));
        arrive(cx, one);
        arrive(cx, four);
        let expected = ["1 new message", "New mail", "4 new messages"];
        assert_eq!(told(cx), expected.map(|title| (title.to_owned(), String::new())));
    }

    #[gpui_kit::test]
    fn only_that_mail_came_says_to_which_of_several_accounts(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        keep_demo_mail(crate::Profile::scratch(directory.path()), 0, cx);
        let account = change(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 0).unwrap();
            mail.reload(cx);
            account
        });
        choose(cx, |settings| {
            settings.notify_shows = NotifyShows::OnlyThatMailCame;
        });
        let mut mail = new_mail(1);
        mail.key.account = account;
        arrive(cx, vec![mail]);
        assert_eq!(
            told(cx),
            [("New mail in demo2@example.org".to_owned(), String::new())]
        );
    }

    /// Has the computer's clock say `local`.
    fn set_clock(cx: &mut gpui_kit::TestAppContext, local: &str) {
        let local: jiff::civil::DateTime = local.parse().unwrap();
        let now = TimeZone::system().to_timestamp(local).unwrap();
        cx.update(|cx| cx.global_mut::<Desktop>().clock = Some(now.try_into().unwrap()));
    }

    /// Keeps a demo account whose quiet hours, 22:00 to 08:00, have begun, and answers with its Inbox.
    fn keep_quiet_hours(profile: crate::Profile, cx: &mut gpui_kit::TestAppContext) -> MailboxId {
        let inbox = keep_demo_mail(profile, 0, cx)[0].mailbox;
        choose(cx, |settings| {
            settings.quiet_hours = true;
            settings.notify_sound = engine::NotifySound::All;
        });
        set_clock(cx, "2026-12-29T23:00");
        inbox
    }

    fn one_message_from_grace() -> Vec<(String, String)> {
        vec![("1 new message in demo1@example.org".into(), "Grace Hopper".into())]
    }

    #[gpui_kit::test]
    fn a_computer_that_slept_past_the_end_shows_the_summary_when_it_wakes(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_quiet_hours(crate::Profile::scratch(directory.path()), cx);
        let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox);
        arrive(cx, vec![mail]);
        pass(cx, CLOCK_CHECK);
        let night = told(cx);
        set_clock(cx, "2026-12-31T09:15");
        pass(cx, CLOCK_CHECK);
        let awake = told(cx);
        pass(cx, CLOCK_CHECK);
        assert_eq!(
            (night, awake, told(cx)),
            (vec![], one_message_from_grace(), vec![])
        );
    }

    #[gpui_kit::test]
    fn merle_started_after_the_end_shows_the_summary_then(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_quiet_hours(crate::Profile::scratch(directory.path()), cx);
        let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox);
        arrive(cx, vec![mail]);
        let mut started = |local: &str| {
            cx.update(|cx| {
                let saved = cx.global::<Desktop>().notifier.save();
                cx.set_global(Desktop {
                    notifier: Notifier::load(&saved),
                    ..Desktop::detached()
                });
            });
            set_clock(cx, local);
            cx.update(recover);
            told(cx)
        };
        assert_eq!(
            [started("2026-12-30T07:59"), started("2026-12-30T10:00")],
            [vec![], one_message_from_grace()]
        );
    }

    #[gpui_kit::test]
    fn the_icon_counts_mail_that_comes_while_quiet_and_nothing_sounds(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_quiet_hours(crate::Profile::scratch(directory.path()), cx);
        let before = unread(cx).unwrap();
        let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox);
        arrive(cx, vec![mail]);
        assert_eq!((told(cx), unread(cx)), (vec![], Some(before + 1)));
        set_clock(cx, "2026-12-30T08:00");
        pass(cx, CLOCK_CHECK);
        let sounds = cx.update(|cx| {
            let told = &cx.global::<Desktop>().told;
            told.iter().map(|notice| notice.sound).collect::<Vec<_>>()
        });
        assert_eq!(sounds, [false]);
    }

    #[gpui_kit::test]
    fn a_pause_is_kept_in_the_state_file_and_ends_by_itself(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notifications");
        cx.update(|cx| start_on(path.clone(), cx));
        set_clock(cx, "2026-12-29T15:00");
        cx.update(|cx| set_paused(true, cx));
        cx.run_until_parked();
        cx.update(|cx| start_on(path, cx));
        set_clock(cx, "2026-12-29T15:00");
        cx.update(recover);
        let kept = cx.update(|cx| paused(cx));
        set_clock(cx, "2026-12-30T08:00");
        pass(cx, CLOCK_CHECK);
        assert_eq!(
            (kept.as_deref(), cx.update(|cx| paused(cx))),
            (Some("Notifications paused until Tomorrow, 08:00"), None)
        );
    }

    /// Keeps a demo account that notifies only from Primary, and answers with its Inbox.
    fn keep_primary_only(profile: crate::Profile, cx: &mut gpui_kit::TestAppContext) -> MailboxId {
        let MailKey { account, mailbox, .. } = keep_demo_mail(profile, 0, cx)[0];
        choose(cx, |settings| {
            settings.notify_accounts.set(account, NotifyMail::Primary);
        });
        mailbox
    }

    #[gpui_kit::test]
    fn mail_filed_as_promotions_tells_the_system_nothing(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_primary_only(crate::Profile::scratch(directory.path()), cx);
        let filed_after = store_mail(cx, crate::demo::PROMOTION, inbox);
        arrive(cx, vec![filed_after]);
        file(cx);
        let filed_before = store_mail(cx, crate::demo::PROMOTION, inbox);
        file(cx);
        arrive(cx, vec![filed_before]);
        pass(cx, FILING_WAIT);
        assert_eq!(told(cx), []);
    }

    #[gpui_kit::test]
    fn mail_filed_late_tells_the_system_once(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_primary_only(crate::Profile::scratch(directory.path()), cx);
        let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox);
        arrive(cx, vec![mail]);
        pass(cx, FILING_WAIT / 2);
        let before = told(cx);
        file(cx);
        let filed = told(cx);
        pass(cx, FILING_WAIT);
        assert_eq!((before, filed, told(cx)), (vec![], minutes_from_grace(), vec![]));
    }

    #[gpui_kit::test]
    fn mail_that_came_together_and_is_filed_in_parts_raises_one_summary(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_primary_only(crate::Profile::scratch(directory.path()), cx);
        choose(cx, |settings| {
            settings.notify_shows = NotifyShows::OnlyThatMailCame;
        });
        let filed = [(); 2].map(|()| store_mail(cx, crate::demo::UNDOWNLOADED, inbox));
        file(cx);
        let unfiled = [(); 2].map(|()| store_mail(cx, crate::demo::UNDOWNLOADED, inbox));
        arrive(cx, [filed, unfiled].concat());
        let before = told(cx);
        file(cx);
        let summary = ("4 new messages".to_owned(), String::new());
        assert_eq!((before, told(cx)), (vec![], vec![summary]));
    }

    #[gpui_kit::test]
    fn mail_not_filed_in_time_counts_as_primary(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_primary_only(crate::Profile::scratch(directory.path()), cx);
        let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox);
        arrive(cx, vec![mail]);
        pass(cx, FILING_WAIT);
        let overdue = told(cx);
        file(cx);
        assert_eq!((overdue, told(cx)), (minutes_from_grace(), vec![]));
    }

    #[gpui_kit::test]
    fn mail_not_filed_when_the_app_quit_tells_the_system_after_a_restart(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_primary_only(crate::Profile::scratch(directory.path()), cx);
        let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox);
        arrive(cx, vec![mail]);
        cx.update(|cx| {
            let saved = cx.global::<Desktop>().notifier.save();
            cx.set_global(Desktop {
                notifier: Notifier::load(&saved),
                ..Desktop::detached()
            });
            recover(cx);
        });
        file(cx);
        assert_eq!(told(cx), minutes_from_grace());
    }

    #[gpui_kit::test]
    fn do_not_disturb_counts_no_mail_of_an_account_set_to_nothing_since(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_demo_mail(crate::Profile::scratch(directory.path()), 0, cx)[0].mailbox;
        let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox);
        let account = mail.key.account;
        cx.update(|cx| set_notifies(false, cx));
        arrive(cx, vec![mail]);
        choose(cx, |settings| {
            settings.notify_accounts.set(account, NotifyMail::Nothing);
        });
        cx.update(|cx| set_notifies(true, cx));
        assert_eq!(told(cx), []);
    }

    #[gpui_kit::test]
    fn an_account_at_nothing_still_counts_on_the_icon(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_demo_mail(crate::Profile::scratch(directory.path()), 0, cx)[0];
        choose(cx, |settings| {
            settings.notify_accounts.set(inbox.account, NotifyMail::Nothing);
        });
        for number in [IconNumber::All, IconNumber::Primary] {
            choose(cx, |settings| settings.icon_number = number);
            let before = unread(cx).unwrap();
            let mail = store_mail(cx, crate::demo::UNDOWNLOADED, inbox.mailbox);
            arrive(cx, vec![mail]);
            assert_eq!((told(cx), unread(cx)), (vec![], Some(before + 1)), "{number:?}");
        }
    }

    #[gpui_kit::test]
    fn the_number_on_the_icon_counts_what_was_chosen(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_demo_mail(crate::Profile::scratch(directory.path()), 0, cx)[0].mailbox;
        change(cx, |mail, cx| {
            crate::demo::categorise(mail.store_mut()).unwrap();
            mail.reload(cx);
        });
        let [primary, promotions] = [Category::Primary, Category::Promotions].map(|category| {
            change(cx, |mail, _| {
                let uids = mail.store().unread_uids_filed(inbox, category);
                uids.unwrap().len()
            })
        });
        let all = crate::demo::NEWSLETTERS.len() + 2;
        assert!(promotions > 0 && primary + promotions < all);
        let counted = [IconNumber::All, IconNumber::Primary, IconNumber::None].map(|number| {
            choose(cx, |settings| settings.icon_number = number);
            unread(cx)
        });
        choose(cx, |settings| {
            settings.icon_number = IconNumber::Primary;
            settings.categories.turn_on(Category::Promotions, false);
        });
        assert_eq!(counted, [Some(all), Some(primary), None]);
        assert_eq!(unread(cx), Some(primary + promotions));
    }

    #[gpui_kit::test]
    fn the_number_on_the_icon_follows_the_tab_a_message_is_moved_to(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let inbox = keep_demo_mail(crate::Profile::scratch(directory.path()), 0, cx)[0].mailbox;
        choose(cx, |settings| settings.icon_number = IconNumber::Primary);
        let MailKey { account, uid, .. } = store_mail(cx, crate::demo::UNDOWNLOADED, inbox).key;
        file(cx);
        let before = unread(cx).unwrap();
        let after = [Category::Updates, Category::Primary].map(|category| {
            change(cx, |mail, cx| {
                let message = mail.store().message_at(inbox, uid).unwrap().unwrap().id;
                mail.move_to_category(account, &[message], category, cx)
            })
            .unwrap();
            unread(cx)
        });
        assert_eq!(after, [Some(before - 1), Some(before)]);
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
                shows: NotifyShows::SenderAndSubject,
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
        restarted.set_quiet(false);
        let summaries = restarted.recovered(&Settings::default()).into_iter();
        assert_eq!(
            summaries.map(|alert| alert.kind).collect::<Vec<_>>(),
            [AlertKind::Summary { mail }]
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
        assert_eq!(load(&last_saved).0.unshown(), []);
    }

    #[gpui_kit::test]
    fn a_change_made_again_before_it_is_written_is_answered_once(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notifications");
        std::fs::create_dir(path.with_extension("new")).unwrap();
        let [first, second] = cx.update(|cx| {
            start_on(path, cx);
            [false, true].map(|on| super::change(|cx| set_notifies(on, cx), cx))
        });
        cx.run_until_parked();
        assert!(first.try_recv().is_err_and(|error| error.is_closed()));
        assert!(second.try_recv().unwrap().is_err());
        assert!(cx.update(|cx| notifies(cx)));
    }

    #[gpui_kit::test]
    fn a_change_that_is_not_written_leaves_the_pause_with_the_end_it_had(cx: &mut gpui_kit::TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notifications");
        cx.update(|cx| start_on(path.clone(), cx));
        set_clock(cx, "2026-12-29T15:00");
        cx.update(|cx| set_paused(true, cx));
        cx.run_until_parked();
        std::fs::create_dir(path.with_extension("new")).unwrap();
        let failed = |set: fn(&mut App), cx: &mut gpui_kit::TestAppContext| {
            let kept = cx.update(|cx| super::change(set, cx));
            cx.run_until_parked();
            kept.try_recv().unwrap().is_err()
        };

        set_clock(cx, "2026-12-30T01:00");
        let resumed = (
            failed(|cx| set_paused(false, cx), cx),
            cx.update(|cx| paused_until(cx)),
        );
        assert_eq!(resumed, (true, Some("Today, 08:00".to_owned())));

        set_clock(cx, "2026-12-30T09:00");
        pass(cx, CLOCK_CHECK);
        let over = cx.update(|cx| paused_until(cx));
        let quieted = (
            failed(|cx| set_notifies(false, cx), cx),
            cx.update(|cx| paused_until(cx)),
        );
        assert_eq!((over, quieted), (None, (true, None)));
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
