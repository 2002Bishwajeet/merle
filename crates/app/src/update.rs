//! Updates (#273): Merle checks its channel's manifest on GitHub at start and once a day, downloads
//! a newer package in the background, and installs it when the user restarts. Every
//! package is checked against the minisign key compiled in, once when it downloads and again just
//! before it is installed, and the manifest itself is trusted only once its own signature by that
//! key checks out (docs/RELEASING.md, "Signing updates").

use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use cargo_packager_updater::semver::Version;
use cargo_packager_updater::url::Url;
use cargo_packager_updater::{
    Config, Error, RemoteRelease, RemoteReleaseData, Update, UpdaterBuilder, target,
};
use engine::UpdateChannel;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    Anchor, AnyWindowHandle, App, AsyncApp, Entity, Global, PromptButton, PromptLevel, SharedString,
    WeakEntity, Window,
};
use jiff::tz::TimeZone;
use rustls::crypto::aws_lc_rs;
use tempfile::NamedTempFile;

use crate::format;
use crate::mail::Mail;
use crate::settings;
use crate::texts::paragraph;

/// The manifest the release workflow attaches to every stable release. GitHub redirects this to
/// the newest release that isn't a pre-release.
const MANIFEST: &str = "https://github.com/2002Bishwajeet/merle/releases/latest/download/latest.json";
/// The newest alpha's manifest. GitHub has no such redirect for pre-releases, so the release
/// workflow replaces this copy, on the release tagged `alpha`, with each alpha it publishes.
const ALPHA_MANIFEST: &str =
    "https://github.com/2002Bishwajeet/merle/releases/download/alpha/latest-alpha.json";
/// The newest beta's manifest, kept the same way on the release tagged `beta`.
const BETA_MANIFEST: &str = "https://github.com/2002Bishwajeet/merle/releases/download/beta/latest-beta.json";
/// The minisign public key releases are signed with, as `cargo packager signer generate` prints
/// it. A build without one never checks.
const PUBLIC_KEY: &str = include_str!("../../../packaging/updater.pub");
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// The longest a check or a download may take before it counts as failed.
const TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// More than a manifest or its signature ever holds; a longer answer isn't one.
const MAX_MANIFEST: u64 = 64 * 1024;

/// How this copy of Merle was installed, which decides whether it can replace itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Install {
    AppImage,
    /// `Merle.app` on macOS.
    App,
    /// The Windows NSIS installer.
    Nsis,
    /// The .deb, which belongs to the system's package manager.
    Deb,
    /// A build run from the source tree.
    Unpackaged,
}

impl Install {
    pub(crate) fn detect() -> Self {
        let Ok(exe) = std::env::current_exe() else {
            return Self::Unpackaged;
        };
        let uninstaller = exe.with_file_name("uninstall.exe").is_file();
        install_kind(
            std::env::consts::OS,
            &exe,
            std::env::var_os("APPIMAGE").is_some(),
            uninstaller,
        )
    }

    fn updates_itself(self) -> bool {
        matches!(self, Self::AppImage | Self::App | Self::Nsis)
    }

    /// Whether macOS's notification centre takes a call from it: outside an app bundle the call aborts.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn in_app_bundle(self) -> bool {
        self == Self::App
    }
}

/// The install `exe` belongs to on `os`. An AppImage sets `APPIMAGE` for what it runs, the .deb
/// puts Merle under `/usr`, and the NSIS installer leaves `uninstall.exe` beside it.
fn install_kind(os: &str, exe: &Path, appimage: bool, uninstaller: bool) -> Install {
    match os {
        "linux" if appimage => Install::AppImage,
        "linux" if exe.starts_with("/usr") => Install::Deb,
        "macos"
            if exe
                .ancestors()
                .any(|dir| dir.extension().is_some_and(|ext| ext == "app")) =>
        {
            Install::App
        }
        "windows" if uninstaller => Install::Nsis,
        _ => Install::Unpackaged,
    }
}

/// Whether `offered` is a later release than `current`, by semver: never a downgrade, and a
/// pre-release comes before its release.
fn newer(current: &Version, offered: &Version) -> bool {
    offered > current
}

fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package versions are semver")
}

/// The channel `version` was released on. A pre-release Merle doesn't know counts as an alpha, the
/// least stable.
fn released_on(version: &Version) -> UpdateChannel {
    match version.pre.split('.').next() {
        Some("") => UpdateChannel::Stable,
        Some("beta") => UpdateChannel::Beta,
        _ => UpdateChannel::Alpha,
    }
}

/// The channel a build of `version` follows: the one the user chose, or the one it was released on.
fn followed(chosen: Option<UpdateChannel>, version: &Version) -> UpdateChannel {
    chosen.unwrap_or_else(|| released_on(version))
}

pub(crate) fn channel(cx: &App) -> UpdateChannel {
    followed(settings::chosen_update_channel(cx), &current_version())
}

/// The manifests `channel` reads, its own first.
fn manifests(channel: UpdateChannel) -> &'static [&'static str] {
    match channel {
        UpdateChannel::Stable => &[MANIFEST],
        UpdateChannel::Beta => &[BETA_MANIFEST, MANIFEST],
        UpdateChannel::Alpha => &[ALPHA_MANIFEST, BETA_MANIFEST, MANIFEST],
    }
}

fn config(channel: UpdateChannel, public_key: &str) -> Config {
    Config {
        endpoints: manifests(channel)
            .iter()
            .map(|manifest| Url::parse(manifest).expect("the manifests are valid URLs"))
            .collect(),
        pubkey: public_key.to_owned(),
        windows: None,
    }
}

/// Points TLS at the system's certificates on Linux, as cargo-packager-updater's `check` would
/// otherwise do itself by writing `SSL_CERT_FILE` and `SSL_CERT_DIR` from a background thread.
///
/// # Safety
///
/// It writes the environment, so call it before any thread starts: first thing in `main`.
#[allow(unsafe_code)]
pub unsafe fn set_certificate_paths() {
    #[cfg(target_os = "linux")]
    for (name, path) in [
        ("SSL_CERT_FILE", "/etc/ssl/certs/ca-certificates.crt"),
        ("SSL_CERT_DIR", "/etc/ssl/certs"),
    ] {
        if std::env::var_os(name).is_none() {
            // SAFETY: the caller guarantees no other thread runs yet.
            unsafe { std::env::set_var(name, path) };
        }
    }
}

/// The newest release above `current` that any of `config`'s manifests offers. Only the first
/// one, the channel's own, has to answer: the others aren't there before the first beta and the
/// first stable release. A channel refuses a release of a less stable one: the signature says who
/// made a manifest, not which channel it is for. Blocks.
fn find_newest(current: &Version, channel: UpdateChannel, config: &Config) -> Result<Option<Update>, Error> {
    let version = |update: &Update| Version::parse(&update.version).ok();
    let mut newest: Option<Update> = None;
    let mut failed = None;
    for (index, manifest) in config.endpoints.iter().enumerate() {
        let one = Config {
            endpoints: vec![manifest.clone()],
            ..config.clone()
        };
        match find(current, one) {
            Ok(Some(update)) if version(&update).is_none_or(|version| released_on(&version) > channel) => {
                failed = Some(Error::Network(format!(
                    "{manifest} offers {}, which isn't for the {} channel",
                    update.version,
                    channel.key()
                )));
            }
            Ok(found) => newest = newest.into_iter().chain(found).max_by_key(version),
            Err(error) if index == 0 => failed = Some(error),
            Err(error) => log::info!("no other release to offer: {error}"),
        }
    }
    match (newest, failed) {
        (None, Some(error)) => Err(error),
        (newest, _) => Ok(newest),
    }
}

/// Asks `config`'s manifest for a release newer than `current`, by the version its signature
/// vouches for, so a changed manifest can't offer an older package as a newer release. Blocks, so
/// run it off the UI thread. The requests carry no version, platform or other identifier.
fn find(current: &Version, config: Config) -> Result<Option<Update>, Error> {
    // cargo-packager-updater's own, `ring`, has no quantum-safe key exchange. Set already from the second check on.
    aws_lc_rs::default_provider().install_default().ok();
    let signed = signed_release(&config)?;
    if !newer(current, &signed.version) {
        return Ok(None);
    }
    let update = UpdaterBuilder::new(current.clone(), config)
        .version_comparator(|current, release| newer(&current, &release.version))
        .timeout(TIMEOUT)
        .build()?
        .check();
    match update {
        Ok(Some(update)) if is_signed(&signed, &update) => Ok(Some(update)),
        Err(error) if !matches!(error, Error::ReleaseNotFound) => Err(error),
        _ => Err(Error::Network(
            "the manifest changed after its signature was checked".to_owned(),
        )),
    }
}

/// Reads `config`'s manifest and the signature the release writes beside it as `<manifest>.sig`,
/// and returns the release it offers once the signature checks out against `config`'s key. A
/// manifest that isn't there is `ReleaseNotFound`: its channel has no release yet.
fn signed_release(config: &Config) -> Result<RemoteRelease, Error> {
    let manifest = config.endpoints.first().ok_or(Error::EmptyEndpoints)?;
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .user_agent(ureq::config::AutoHeaderValue::None)
        .build()
        .new_agent();
    let get = |url: &str| {
        agent
            .get(url)
            .call()
            .and_then(|mut response| {
                response
                    .body_mut()
                    .with_config()
                    .limit(MAX_MANIFEST)
                    .read_to_vec()
            })
            .map_err(|error| match error {
                ureq::Error::StatusCode(404) if url == manifest.as_str() => Error::ReleaseNotFound,
                ureq::Error::StatusCode(_) | ureq::Error::BodyExceedsLimit(_) => {
                    Error::Network(format!("{url}: {error}"))
                }
                _ => unreachable(format!("{url}: {error}")),
            })
    };
    let bytes = get(manifest.as_str())?;
    let signature = get(&format!("{manifest}.sig"))?;
    verify(&bytes, String::from_utf8_lossy(&signature).trim(), &config.pubkey)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// The error for a request that got no HTTP answer, where `Error::Network` is an answer of no use.
fn unreachable(why: String) -> Error {
    std::io::Error::new(ErrorKind::NotConnected, why).into()
}

fn is_signed(signed: &RemoteRelease, update: &Update) -> bool {
    target().is_some_and(|platform| is_signed_for(signed, update, &platform))
}

/// Whether `update` is the release `signed` offers: its version, and the package and format `signed`
/// lists for `platform`, not another platform's or format's.
fn is_signed_for(signed: &RemoteRelease, update: &Update, platform: &str) -> bool {
    let entry = match &signed.data {
        RemoteReleaseData::Dynamic(entry) => Some(entry),
        RemoteReleaseData::Static { platforms } => platforms.get(platform),
    };
    update.version == signed.version.to_string()
        && entry.is_some_and(|entry| {
            entry.url == update.download_url
                && entry.signature == update.signature
                && entry.format.to_string() == update.format.to_string()
        })
}

/// An update downloaded and verified, waiting for the user to restart.
pub(crate) struct Ready {
    update: Update,
    package: NamedTempFile,
}

/// Where a downloaded package waits for the restart: the user's cache directory, on disk, where
/// the system's temporary directory can be tmpfs and keep the package in memory.
fn downloads() -> Option<PathBuf> {
    dirs::cache_dir().map(|cache| cache.join("merle").join("updates"))
}

const PACKAGE_PREFIX: &str = "merle-update-";

/// Removes the packages an earlier run left in `downloads` (it quit or crashed before the restart),
/// except `keep`, the one this run has waiting for its restart.
fn remove_stale(downloads: &Path, keep: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(downloads) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let stale =
            entry.file_name().to_string_lossy().starts_with(PACKAGE_PREFIX) && keep != Some(path.as_path());
        if stale && let Err(error) = std::fs::remove_file(&path) {
            log::warn!("can't remove the old update {}: {error}", path.display());
        }
    }
}

/// Downloads `update`, which the updater checks against its signature first, into a file in
/// `downloads`, so the package doesn't stay in memory until the restart. Blocks.
fn download(update: Update, downloads: &Path) -> Result<Ready, Error> {
    let bytes = update.download()?;
    std::fs::create_dir_all(downloads)?;
    let mut package = tempfile::Builder::new()
        .prefix(PACKAGE_PREFIX)
        .tempfile_in(downloads)?;
    package.write_all(&bytes)?;
    package.flush()?;
    Ok(Ready { update, package })
}

/// Checks the downloaded package against its signature again, as the file could have changed
/// since, and only then puts it in place of this install. The file is removed first, as a restart
/// after the install never drops it. Blocks; on Windows the installer takes over and this process
/// exits.
fn install(ready: &Ready) -> Result<(), Error> {
    let bytes = std::fs::read(ready.package.path())?;
    std::fs::remove_file(ready.package.path())?;
    verify(&bytes, &ready.update.signature, &ready.update.config.pubkey)?;
    ready.update.install(bytes)
}

/// Checks `bytes` against a minisign `signature` by `public_key`, both base64 as the manifest and
/// `cargo packager signer generate` give them.
fn verify(bytes: &[u8], signature: &str, public_key: &str) -> Result<(), Error> {
    let decode = |text: &str| {
        String::from_utf8(BASE64.decode(text)?).map_err(|_| Error::SignatureUtf8(text.to_owned()))
    };
    let public_key = minisign_verify::PublicKey::decode(&decode(public_key)?)?;
    let signature = minisign_verify::Signature::decode(&decode(signature)?)?;
    Ok(public_key.verify(bytes, &signature, true)?)
}

/// Where the updater is.
pub(crate) enum State {
    Idle,
    Checking,
    /// No newer release was out then.
    UpToDate(SystemTime),
    Downloading(String),
    Ready(Box<Ready>),
    /// A newer release this install can't replace itself with.
    Available(String),
    Installing(String),
    /// The check failed, or the download of the version it found.
    Failed {
        download: Option<String>,
        reason: String,
    },
    InstallFailed {
        version: String,
        reason: String,
    },
}

impl State {
    fn failed(download: Option<String>, error: &Error) -> Self {
        Self::Failed {
            download,
            reason: reason(error),
        }
    }

    pub(crate) fn busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(_) | Self::Ready(_) | Self::Installing(_)
        )
    }

    /// Whether a check or an install has ended with something to tell.
    fn found_out(&self) -> bool {
        matches!(
            self,
            Self::UpToDate(_)
                | Self::Ready(_)
                | Self::Available(_)
                | Self::Failed { .. }
                | Self::InstallFailed { .. }
        )
    }
}

/// Where the updater is, in a few words.
fn headline(state: Option<&State>) -> SharedString {
    match state {
        None => text!("update.off_headline"),
        Some(State::Idle) => text!("update.not_checked"),
        Some(State::Checking) => text!("update.checking"),
        Some(State::UpToDate(_)) => text!("update.current"),
        Some(State::Downloading(version)) => text!("update.downloading", version = version),
        Some(State::Ready(ready)) => text!("update.ready", version = ready.update.version),
        Some(State::Available(version)) => text!("update.out", version = version),
        Some(State::Installing(version)) => text!("update.installing", version = version),
        Some(State::Failed { download: None, .. }) => text!("update.not_checked_now"),
        Some(State::Failed {
            download: Some(version),
            ..
        }) => text!("update.not_downloaded", version = version),
        Some(State::InstallFailed { version, .. }) => text!("update.not_installed", version = version),
    }
}

/// Why `error` ended a check, a download or an install, in a sentence for the user.
fn reason(error: &Error) -> String {
    match error {
        Error::Reqwest(_) => text!("update.no_answer").into(),
        Error::Io(error) if error.kind() == ErrorKind::NotConnected => text!("update.no_answer").into(),
        Error::ReleaseNotFound => text!("update.no_version").to_string(),
        Error::Network(_) | Error::Http(_) => text!("update.no_usable_answer").to_string(),
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => {
            text!("update.not_signed").to_string()
        }
        other => {
            let detail = other.to_string();
            text!("update.other_failure", detail = detail.trim_end_matches('.')).into()
        }
    }
}

/// What the button on the About page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    CheckNow,
    TryAgain,
    Restart,
}

impl Offer {
    pub(crate) fn label(self) -> SharedString {
        match self {
            Self::CheckNow => text!("update.check_now"),
            Self::TryAgain => text!("trouble.try_again"),
            Self::Restart => text!("update.restart"),
        }
    }
}

/// What the About page says about updates, and its one button. A build that never checks has none.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) words: SharedString,
    pub(crate) offer: Option<Offer>,
    /// What the button does is under way.
    pub(crate) busy: bool,
}

pub(crate) fn report(state: Option<&State>, now: SystemTime, zone: &TimeZone) -> Report {
    let headline = headline(state);
    let failed = |words| (words, Some(Offer::TryAgain));
    let (words, offer) = match state {
        None => (text!("update.never_checks"), None),
        Some(State::UpToDate(checked)) => (
            text!("update.checked", when = format::checked(*checked, now, zone)),
            Some(Offer::CheckNow),
        ),
        Some(State::Available(version)) => (
            text!("update.out_package_manager", version = version),
            Some(Offer::CheckNow),
        ),
        Some(State::Failed {
            download: None,
            reason,
        }) => failed(text!("update.check_failed", why = reason)),
        Some(State::Failed {
            download: Some(version),
            reason,
        }) => failed(text!("update.download_failed", version = version, why = reason)),
        Some(State::InstallFailed { version, reason }) => {
            failed(text!("update.install_failed", version = version, why = reason))
        }
        Some(State::Ready(_) | State::Installing(_)) => (headline, Some(Offer::Restart)),
        Some(State::Idle | State::Checking | State::Downloading(_)) => (headline, Some(Offer::CheckNow)),
    };
    Report {
        words,
        offer,
        busy: matches!(
            state,
            Some(State::Checking | State::Downloading(_) | State::Installing(_))
        ),
    }
}

/// The one toast an update gets, once it is ready or, for an install that can't replace itself,
/// once it is out.
fn toast_text(state: &State) -> Option<SharedString> {
    match state {
        State::Ready(ready) => Some(text!("update.ready_toast", version = ready.update.version)),
        State::Available(version) => Some(text!("update.out_toast", version = version)),
        _ => None,
    }
}

/// What the checker is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    /// The daily check, which the user can turn off.
    Scheduled,
    /// The user chose Check now.
    Now,
}

pub(crate) struct Updates {
    pub(crate) state: State,
    requests: async_channel::Sender<Request>,
    toasted: bool,
    /// The user asked from the menu, so the next answer is told in a dialog.
    asked: bool,
}

impl Global for Updates {}

impl Updates {
    fn new(requests: async_channel::Sender<Request>) -> Self {
        Self {
            state: State::Idle,
            requests,
            toasted: false,
            asked: false,
        }
    }
}

/// Starts checking for updates, at once and then daily, when this build has a public key and an
/// install that updates. Call once, from `main`; the driver and the tests leave it out.
pub fn start(mail: &Entity<Mail>, cx: &mut App) {
    let public_key = PUBLIC_KEY.trim();
    let install = Install::detect();
    if public_key.is_empty() || install == Install::Unpackaged {
        return;
    }
    let Some(downloads) = downloads() else {
        log::warn!("Merle has no cache directory to download updates to");
        return;
    };
    let (requests, received) = async_channel::bounded(1);
    cx.set_global(Updates::new(requests.clone()));
    schedule(requests, cx);
    let mail = mail.downgrade();
    cx.spawn(async move |cx| {
        let stale = downloads.clone();
        cx.background_executor()
            .spawn(async move { remove_stale(&stale, None) })
            .await;
        while let Ok(request) = received.recv().await {
            if cx.update(|cx| wanted(request, &mail, cx)) {
                let config = cx.update(|cx| config(channel(cx), public_key));
                run(config, downloads.clone(), install, cx).await;
            }
        }
    })
    .detach();
}

/// Asks for a scheduled check now and every [`EVERY`] after.
fn schedule(requests: async_channel::Sender<Request>, cx: &App) {
    cx.spawn(async move |cx| {
        while !requests.is_closed() {
            let _ = requests.try_send(Request::Scheduled);
            cx.background_executor().timer(EVERY).await;
        }
    })
    .detach();
}

fn wanted(request: Request, mail: &WeakEntity<Mail>, cx: &App) -> bool {
    let Some(updates) = cx.try_global::<Updates>() else {
        return false;
    };
    let automatic = || {
        mail.upgrade()
            .is_some_and(|mail| mail.read(cx).settings().check_updates)
    };
    !updates.state.busy() && (request == Request::Now || updates.asked || automatic())
}

/// Checks once. What it finds is dropped when the user switched channels meanwhile.
async fn run(config: Config, downloads: PathBuf, install: Install, cx: &mut AsyncApp) {
    let followed = cx.update(|cx| {
        set_state(State::Checking, cx);
        channel(cx)
    });
    let state = check(config, followed, downloads, install, cx).await;
    cx.update(|cx| {
        let switched = channel(cx) != followed;
        set_state(if switched { State::Idle } else { state }, cx);
    });
}

async fn check(
    config: Config,
    channel: UpdateChannel,
    downloads: PathBuf,
    install: Install,
    cx: &mut AsyncApp,
) -> State {
    let current = current_version();
    let found = cx
        .background_executor()
        .spawn(async move { find_newest(&current, channel, &config) })
        .await;
    let update = match found {
        Ok(Some(update)) => update,
        Ok(None) => return State::UpToDate(SystemTime::now()),
        Err(error) => {
            log::warn!("can't check for updates: {error}");
            return State::failed(None, &error);
        }
    };
    let version = update.version.clone();
    if !install.updates_itself() {
        return State::Available(version);
    }
    cx.update(|cx| set_state(State::Downloading(version.clone()), cx));
    let downloaded = cx
        .background_executor()
        .spawn(async move { download(update, &downloads) })
        .await;
    downloaded.map_or_else(
        |error| {
            log::warn!("Merle {version} didn't download: {error}");
            State::failed(Some(version.clone()), &error)
        },
        |ready| State::Ready(Box::new(ready)),
    )
}

fn set_state(state: State, cx: &mut App) {
    if !cx.has_global::<Updates>() {
        return;
    }
    let updates = cx.global_mut::<Updates>();
    updates.state = state;
    if updates.state.found_out()
        && std::mem::take(&mut updates.asked)
        && let Some(window) = front_window(cx)
        && window.update(cx, |_, window, cx| tell(window, cx)).is_ok()
    {
        cx.refresh_windows();
        return;
    }
    let updates = cx.global_mut::<Updates>();
    let toast = if updates.toasted {
        None
    } else {
        toast_text(&updates.state)
    };
    updates.toasted |= toast.is_some();
    cx.refresh_windows();
    if let Some(text) = toast {
        show_toast(text, cx);
    }
}

struct UpdateToast;

/// Shows `text` in the active window, or the first, at the bottom left like the undo toast.
fn show_toast(text: SharedString, cx: &mut App) {
    let Some(window) = front_window(cx) else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| window.push_notification(toast(text), cx));
}

fn front_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.active_window().or_else(|| cx.windows().first().copied())
}

fn toast(text: impl Into<SharedString>) -> Notification {
    Notification::new()
        .id::<UpdateToast>()
        .placement(Anchor::BottomLeft)
        .message(text.into())
        .autohide(true)
}

/// Checks now and says what it found in a dialog, at once when an update is ready. The dialog can
/// also restart into the update, as Settings is out of reach until an account is added.
pub(crate) fn check_and_tell(window: &mut Window, cx: &mut App) {
    let state = cx.try_global::<Updates>().map(|updates| &updates.state);
    if matches!(state, None | Some(State::Ready(_))) {
        tell(window, cx);
        return;
    }
    let under_way = state.filter(|state| state.busy()).unwrap_or(&State::Checking);
    let text = headline(Some(under_way));
    cx.global_mut::<Updates>().asked = true;
    window.push_notification(toast(text), cx);
    check_now(cx);
}

/// Says where the updater is in a dialog of `window`, which offers the restart once an update is ready.
fn tell(window: &mut Window, cx: &mut App) {
    let state = cx.try_global::<Updates>().map(|updates| &updates.state);
    let ready = matches!(state, Some(State::Ready(_)));
    let message = headline(state);
    let detail = match state {
        None => text!("update.from_github").to_string(),
        Some(State::Ready(_)) => text!("update.restarts").to_string(),
        Some(State::Available(_)) => text!("update.use_package_manager").into(),
        Some(State::Failed { reason, .. }) => reason.clone(),
        Some(State::InstallFailed { reason, .. }) => {
            paragraph(&[reason.clone().into(), text!("update.check_again")])
        }
        Some(_) => text!("update.your_version", version = env!("CARGO_PKG_VERSION")).into(),
    };
    let answers = if ready {
        cx.global_mut::<Updates>().toasted = true;
        vec![
            PromptButton::ok(text!("update.restart")),
            PromptButton::cancel(text!("update.later")),
        ]
    } else {
        vec![PromptButton::ok(text!("dialog.ok"))]
    };
    window.remove_notification::<UpdateToast>(cx);
    let answer = window.prompt(PromptLevel::Info, &message, Some(&detail), &answers, cx);
    if ready {
        cx.spawn(async move |cx| {
            if answer.await == Ok(0) {
                cx.update(|cx| {
                    let updates = cx.global_mut::<Updates>();
                    updates.asked |= matches!(updates.state, State::Ready(_));
                    restart(cx);
                });
            }
        })
        .detach();
    }
}

/// Shows `version` as downloaded and ready, for the driver's screenshots. Its package is empty
/// and unsigned, so Restart to update fails the signature check and installs nothing.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn pretend_ready(version: &str, cx: &mut App) -> Result<(), Error> {
    let update = Update {
        config: Config::default(),
        body: None,
        current_version: env!("CARGO_PKG_VERSION").to_owned(),
        version: version.to_owned(),
        date: None,
        target: String::new(),
        extract_path: std::path::PathBuf::new(),
        download_url: Url::parse(MANIFEST)?,
        signature: String::new(),
        timeout: None,
        headers: Default::default(),
        format: cargo_packager_updater::UpdateFormat::AppImage,
    };
    let package = tempfile::NamedTempFile::new()?;
    pretend(State::Ready(Box::new(Ready { update, package })), cx);
    Ok(())
}

/// Shows the updater at `state`, for the driver's screenshots. Nothing answers a check.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn pretend(state: State, cx: &mut App) {
    if !cx.has_global::<Updates>() {
        let (requests, _) = async_channel::bounded(1);
        cx.set_global(Updates::new(requests));
    }
    set_state(state, cx);
}

/// Shows a check that just found no update, or that `failed`, for the driver's screenshots.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn pretend_checked(failed: bool, cx: &mut App) {
    let state = match failed {
        true => State::failed(None, &unreachable("pretended".to_owned())),
        false => State::UpToDate(SystemTime::now()),
    };
    pretend(state, cx);
}

pub(crate) fn check_now(cx: &mut App) {
    if let Some(updates) = cx.try_global::<Updates>() {
        let _ = updates.requests.try_send(Request::Now);
    }
}

/// Drops what the last check found on the channel just left, a downloaded package included, and
/// asks for a check of the new one. A check under way drops its own result.
pub(crate) fn channel_switched(cx: &mut App) {
    if !cx.has_global::<Updates>() {
        return;
    }
    let updates = cx.global_mut::<Updates>();
    if !matches!(
        updates.state,
        State::Checking | State::Downloading(_) | State::Installing(_)
    ) {
        updates.state = State::Idle;
    }
    let _ = updates.requests.try_send(Request::Scheduled);
}

/// Installs the update that is ready and starts Merle again. Only the user asks for this.
pub(crate) fn restart(cx: &mut App) {
    if !cx.has_global::<Updates>() {
        return;
    }
    let updates = cx.global_mut::<Updates>();
    let ready = match std::mem::replace(&mut updates.state, State::Idle) {
        State::Ready(ready) => ready,
        other => {
            updates.state = other;
            return;
        }
    };
    let version = ready.update.version.clone();
    updates.state = State::Installing(version.clone());
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        let installed = cx
            .background_executor()
            .spawn(async move { install(&ready) })
            .await;
        cx.update(|cx| match installed {
            Ok(()) => {
                if let Some(appimage) = std::env::var_os("APPIMAGE") {
                    cx.set_restart_path(appimage.into());
                }
                cx.restart();
            }
            Err(error) => {
                log::warn!("the update didn't install: {error}");
                let reason = reason(&error);
                set_state(State::InstallFailed { version, reason }, cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, WindowOptions};

    use super::*;
    use crate::Profile;
    use crate::settings::{Area, SettingsScreen};

    /// The key of this platform in the manifest's `platforms`.
    fn platform_key() -> String {
        target().unwrap()
    }

    /// Serves files by path over HTTP on a local port, and keeps the head of every request.
    struct Server {
        url: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Server {
        /// Serves what `files` lists for the server's own URL.
        fn start(files: impl FnOnce(&str) -> Vec<(&'static str, Vec<u8>)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let files = files(&url);
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let mut head = Vec::new();
                    let mut byte = [0u8];
                    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).into_owned();
                    let path = head.split_whitespace().nth(1).unwrap_or_default().to_owned();
                    seen.lock().unwrap().push(head);
                    let response = match files.iter().find(|(served, _)| *served == path) {
                        Some((_, body)) => {
                            let mut response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                            .into_bytes();
                            response.extend_from_slice(body);
                            response
                        }
                        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec(),
                    };
                    let _ = stream.write_all(&response);
                }
            });
            Self { url, requests }
        }

        fn config(&self, public_key: &str) -> Config {
            Config {
                endpoints: vec![format!("{}/latest.json", self.url).parse().unwrap()],
                pubkey: public_key.to_owned(),
                windows: None,
            }
        }

        fn heads(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }

        fn paths(&self) -> Vec<String> {
            self.heads()
                .iter()
                .map(|head| head.split_whitespace().nth(1).unwrap_or_default().to_owned())
                .collect()
        }
    }

    /// A throwaway minisign key pair, made in memory for the test and never written anywhere.
    struct Signer(minisign::KeyPair);

    /// The key test releases sign their manifests with: one per test process.
    static RELEASE_KEY: std::sync::LazyLock<minisign::KeyPair> =
        std::sync::LazyLock::new(|| minisign::KeyPair::generate_unencrypted_keypair().unwrap());

    impl Signer {
        /// The release key, which also signs the manifests [`release`] serves.
        fn new() -> Self {
            Self(RELEASE_KEY.clone())
        }

        /// A key of its own, which the release doesn't use.
        fn another() -> Self {
            Self(minisign::KeyPair::generate_unencrypted_keypair().unwrap())
        }

        fn public_key(&self) -> String {
            BASE64.encode(self.0.pk.to_box().unwrap().to_string())
        }

        fn sign(&self, data: &[u8]) -> String {
            let signature = minisign::sign(Some(&self.0.pk), &self.0.sk, data, None, None).unwrap();
            BASE64.encode(signature.to_string())
        }
    }

    const PACKAGE: &[u8] = b"Merle 0.4.0 as an AppImage";

    /// A release server whose manifest, signed by the release key, offers `version` as `served`,
    /// with `signature` for it.
    fn release(version: &str, signature: String, served: &[u8]) -> Server {
        serve(version, signature, served, |manifest| {
            Some(Signer::new().sign(manifest))
        })
    }

    /// A release server like [`release`]'s, whose manifest has the signature `sign` gives for it,
    /// if any.
    fn serve(
        version: &str,
        signature: String,
        served: &[u8],
        sign: impl FnOnce(&[u8]) -> Option<String>,
    ) -> Server {
        let served = served.to_vec();
        Server::start(move |url| {
            let platform = platform_key();
            let manifest = serde_json::json!({
                "version": version,
                "platforms": {
                    platform: {
                        "url": format!("{url}/merle.AppImage"),
                        "signature": signature,
                        "format": "appimage",
                    },
                },
            })
            .to_string()
            .into_bytes();
            let mut files = vec![("/merle.AppImage", served)];
            if let Some(signature) = sign(&manifest) {
                files.push(("/latest.json.sig", signature.into_bytes()));
            }
            files.push(("/latest.json", manifest));
            files
        })
    }

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// Finds and downloads the update `server` offers to Merle 0.1.0.
    fn fetch(server: &Server, signer: &Signer) -> Result<Ready, Error> {
        let update = find(&version("0.1.0"), server.config(&signer.public_key()))?.expect("an update");
        download(update, &std::env::temp_dir())
    }

    /// Runs the checker once for `install`, as `start` would, and waits for it.
    fn run_once(cx: &mut TestAppContext, config: Config, install: Install) {
        let (requests, _received) = async_channel::bounded(1);
        cx.update(|cx| cx.set_global(Updates::new(requests)));
        cx.update(|cx| cx.spawn(async move |cx| run(config, std::env::temp_dir(), install, cx).await))
            .detach();
        cx.run_until_parked();
    }

    /// A server with the release `alpha` in the alpha channel's manifest and `stable` in the
    /// stable one's, both signed by the release key, or no manifest for `None`.
    fn channels(alpha: Option<&str>, stable: Option<&str>) -> Server {
        all_channels(alpha, None, stable)
    }

    /// A server like [`channels`]', with the release `beta` in the beta channel's manifest.
    fn all_channels(alpha: Option<&str>, beta: Option<&str>, stable: Option<&str>) -> Server {
        let releases = [(ALPHA_MANIFEST, alpha), (BETA_MANIFEST, beta), (MANIFEST, stable)].map(
            |(manifest, version)| {
                let version = version.map(str::to_owned);
                (served_path(manifest), version)
            },
        );
        Server::start(move |url| {
            let signer = Signer::new();
            let mut files = Vec::new();
            for ((path, signature_path), version) in releases {
                let Some(version) = version else { continue };
                let manifest = serde_json::json!({
                    "version": version,
                    "platforms": {
                        platform_key(): {
                            "url": format!("{url}/merle.AppImage"),
                            "signature": signer.sign(PACKAGE),
                            "format": "appimage",
                        },
                    },
                })
                .to_string()
                .into_bytes();
                files.push((signature_path, signer.sign(&manifest).into_bytes()));
                files.push((path, manifest));
            }
            files
        })
    }

    /// The paths a test server has `manifest` and its signature at.
    fn served_path(manifest: &str) -> (&'static str, &'static str) {
        if manifest == ALPHA_MANIFEST {
            ("/latest-alpha.json", "/latest-alpha.json.sig")
        } else if manifest == BETA_MANIFEST {
            ("/latest-beta.json", "/latest-beta.json.sig")
        } else {
            ("/latest.json", "/latest.json.sig")
        }
    }

    /// What Merle `current` on `channel` is offered by `server`.
    fn offered(current: &str, channel: UpdateChannel, server: &Server) -> Result<Option<String>, Error> {
        let config = Config {
            endpoints: manifests(channel)
                .iter()
                .map(|manifest| {
                    format!("{}{}", server.url, served_path(manifest).0)
                        .parse()
                        .unwrap()
                })
                .collect(),
            ..server.config(&Signer::new().public_key())
        };
        find_newest(&version(current), channel, &config).map(|update| update.map(|update| update.version))
    }

    #[test]
    fn alpha_is_offered_the_newest_of_alpha_beta_and_stable() {
        for (alpha, beta, stable, expected) in [
            ("0.2.0-alpha.9", Some("0.2.0-beta.1"), None, Some("0.2.0-beta.1")),
            ("0.3.0-alpha.1", Some("0.2.0-beta.1"), None, Some("0.3.0-alpha.1")),
            (
                "0.2.0-alpha.9",
                Some("0.2.0-beta.1"),
                Some("0.2.0"),
                Some("0.2.0"),
            ),
            ("0.2.0-alpha.9", None, None, Some("0.2.0-alpha.9")),
            ("0.2.0-alpha.8", None, Some("0.1.9"), None),
        ] {
            let server = all_channels(Some(alpha), beta, stable);
            let offered = offered("0.2.0-alpha.8", UpdateChannel::Alpha, &server).unwrap();
            assert_eq!(offered.as_deref(), expected, "{alpha}, {beta:?}, {stable:?}");
        }
    }

    #[test]
    fn beta_is_offered_the_newer_of_beta_and_stable_and_never_asks_for_alphas() {
        for (beta, stable, expected) in [
            ("0.2.0-beta.2", None, Some("0.2.0-beta.2")),
            ("0.2.0-beta.2", Some("0.2.0"), Some("0.2.0")),
            ("0.3.0-beta.1", Some("0.2.0"), Some("0.3.0-beta.1")),
            ("0.2.0-beta.1", Some("0.1.1"), None),
        ] {
            let server = all_channels(Some("0.4.0-alpha.1"), Some(beta), stable);
            let offered = offered("0.2.0-beta.1", UpdateChannel::Beta, &server).unwrap();
            assert_eq!(offered.as_deref(), expected, "{beta}, {stable:?}");
            let asked = server.paths();
            assert!(!asked.iter().any(|path| path.contains("alpha")), "{asked:?}");
        }
    }

    #[test]
    fn a_channel_refuses_a_signed_release_of_a_less_stable_one() {
        for (channel, beta, stable) in [
            (UpdateChannel::Beta, Some("0.3.0-alpha.1"), None),
            (UpdateChannel::Beta, Some("0.3.0-rc.1"), None),
            (UpdateChannel::Stable, None, Some("0.3.0-beta.1")),
            (UpdateChannel::Stable, None, Some("0.3.0-alpha.1")),
        ] {
            let offered = offered("0.2.0", channel, &all_channels(None, beta, stable));
            assert!(
                matches!(offered, Err(Error::Network(_))),
                "{channel:?}: {offered:?}"
            );
        }
        let server = all_channels(None, Some("0.3.0-alpha.1"), Some("0.2.1"));
        let stable = offered("0.2.0", UpdateChannel::Beta, &server).unwrap();
        assert_eq!(stable.as_deref(), Some("0.2.1"));
    }

    #[test]
    fn only_a_check_without_an_answer_blames_the_connection() {
        let signer = Signer::new();
        let unsigned = serve("0.4.0", signer.sign(PACKAGE), PACKAGE, |_| None);
        let offline = Config {
            endpoints: vec!["http://127.0.0.1:1/latest.json".parse().unwrap()],
            ..unsigned.config(&signer.public_key())
        };
        let beta = |offers| offered("0.2.0", UpdateChannel::Beta, &all_channels(None, offers, None));
        let why = [
            beta(None).unwrap_err(),
            beta(Some("0.3.0-alpha.1")).unwrap_err(),
            find(&version("0.1.0"), unsigned.config(&signer.public_key())).unwrap_err(),
            find(&version("0.1.0"), offline).unwrap_err(),
        ]
        .map(|error| reason(&error));
        assert_eq!(
            why,
            [
                "This channel has no version yet.",
                "GitHub gave no usable answer.",
                "GitHub gave no usable answer.",
                "GitHub didn't answer. Check your internet connection.",
            ]
        );
    }

    #[gpui_kit::test]
    async fn about_offers_the_beta_channel_and_saves_it(cx: &mut TestAppContext) {
        let (_directory, window, mail, _received) = open_settings(cx).await;
        click(cx, window, "update-channel-beta");
        let (saved, followed) = cx.update(|cx| {
            (
                mail.read(cx).store().settings().unwrap().update_channel,
                channel(cx),
            )
        });
        assert_eq!(
            (saved, followed),
            (Some(UpdateChannel::Beta), UpdateChannel::Beta)
        );
    }

    #[test]
    fn a_build_follows_the_channel_it_was_released_on_until_another_is_chosen() {
        use UpdateChannel::{Alpha, Beta, Stable};
        let follows = [
            (None, "0.2.0-alpha.3", Alpha),
            (None, "0.2.0-beta.1", Beta),
            (None, "0.2.0-rc.1", Alpha),
            (None, "0.2.0", Stable),
            (Some(Stable), "0.2.0-alpha.3", Stable),
            (Some(Beta), "0.2.0-alpha.3", Beta),
            (Some(Alpha), "0.2.0", Alpha),
        ];
        for (chosen, build, expected) in follows {
            assert_eq!(followed(chosen, &version(build)), expected, "{chosen:?}, {build}");
        }
        let read = |channel| {
            config(channel, "")
                .endpoints
                .iter()
                .map(|url| url.path().to_owned())
                .collect::<Vec<_>>()
        };
        let stable = "/2002Bishwajeet/merle/releases/latest/download/latest.json";
        let beta = "/2002Bishwajeet/merle/releases/download/beta/latest-beta.json";
        let alpha = "/2002Bishwajeet/merle/releases/download/alpha/latest-alpha.json";
        assert_eq!(
            [read(Stable), read(Beta), read(Alpha)],
            [
                vec![stable.to_owned()],
                vec![beta.into(), stable.into()],
                vec![alpha.into(), beta.into(), stable.into()]
            ]
        );
    }

    #[test]
    fn an_alpha_switched_to_stable_waits_for_a_newer_stable_release() {
        for (stable, expected) in [("0.2.0", None), ("0.3.0", Some("0.3.0"))] {
            let server = channels(Some("0.3.0-alpha.2"), Some(stable));
            let offered = offered("0.3.0-alpha.1", UpdateChannel::Stable, &server).unwrap();
            assert_eq!(offered.as_deref(), expected, "{stable}");
            let asked = server.paths();
            assert!(!asked.iter().any(|path| path.contains("alpha")), "{asked:?}");
        }
    }

    #[test]
    fn a_missing_alpha_manifest_fails_the_check_unless_a_stable_release_is_newer() {
        let old = offered(
            "0.2.0-alpha.3",
            UpdateChannel::Alpha,
            &channels(None, Some("0.1.9")),
        );
        assert!(matches!(old, Err(Error::ReleaseNotFound)), "{old:?}");
        let new = offered(
            "0.2.0-alpha.3",
            UpdateChannel::Alpha,
            &channels(None, Some("0.2.0")),
        );
        assert_eq!(new.unwrap().as_deref(), Some("0.2.0"));
    }

    #[gpui_kit::test]
    async fn switching_channels_is_saved_and_drops_the_update_waiting(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, window, mail, received) = open_settings(cx).await;
        let idle =
            |cx: &mut TestAppContext| cx.update(|cx| matches!(cx.global::<Updates>().state, State::Idle));
        click(cx, window, "update-channel-alpha");
        let _ = received.try_recv();
        let signer = Signer::new();
        let ready = fetch(&release("0.4.0", signer.sign(PACKAGE), PACKAGE), &signer).unwrap();
        cx.update(|cx| set_state(State::Ready(Box::new(ready)), cx));
        click(cx, window, "update-channel-alpha");
        let same_channel = (idle(cx), received.try_recv().ok());
        click(cx, window, "update-channel-stable");
        let switched = (idle(cx), received.try_recv().ok());
        let saved = cx.update(|cx| mail.read(cx).store().settings().unwrap().update_channel);
        assert_eq!(
            (same_channel, switched, saved),
            (
                (false, None),
                (true, Some(Request::Scheduled)),
                Some(UpdateChannel::Stable)
            )
        );
    }

    #[gpui_kit::test]
    async fn a_check_under_way_when_the_channel_changes_offers_nothing(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, window, _mail, _received) = open_settings(cx).await;
        click(cx, window, "update-channel-alpha");
        let signer = Signer::new();
        let server = release("9.0.0", signer.sign(PACKAGE), PACKAGE);
        let config = server.config(&signer.public_key());
        let state = |cx: &mut TestAppContext| cx.update(|cx| headline(Some(&cx.global::<Updates>().state)));
        cx.update(|cx| {
            cx.spawn(async move |cx| run(config, std::env::temp_dir(), Install::Deb, cx).await)
                .detach();
        });
        while state(cx) != headline(Some(&State::Checking)) {
            assert!(cx.executor().tick(), "the check never started");
        }
        click(cx, window, "update-channel-stable");
        assert_eq!(state(cx), headline(Some(&State::Idle)));
    }

    #[test]
    fn a_signed_update_is_verified_and_kept_in_the_downloads_directory() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let directory = tempfile::tempdir().unwrap();
        let downloads = directory.path().join("merle").join("updates");
        let update = find(&version("0.1.0"), server.config(&signer.public_key())).unwrap();
        let ready = download(update.expect("an update"), &downloads).unwrap();
        let kept = std::fs::read(ready.package.path()).unwrap();
        assert_eq!(
            (ready.update.version.as_str(), kept.as_slice()),
            ("0.4.0", PACKAGE)
        );
        assert_eq!(ready.package.path().parent(), Some(downloads.as_path()));
    }

    #[test]
    fn a_tampered_package_is_rejected_and_nothing_is_kept() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), b"Merle 0.4.0 with something added");
        let fetched = fetch(&server, &signer);
        assert!(matches!(fetched, Err(Error::Minisign(_))), "{:?}", fetched.err());
    }

    #[test]
    fn a_package_signed_with_another_key_is_rejected() {
        let signer = Signer::new();
        let server = release("0.4.0", Signer::another().sign(PACKAGE), PACKAGE);
        let fetched = fetch(&server, &signer);
        assert!(matches!(fetched, Err(Error::Minisign(_))), "{:?}", fetched.err());
    }

    #[test]
    fn a_manifest_changed_after_signing_is_refused() {
        let signer = Signer::new();
        let server = serve("0.4.0", signer.sign(PACKAGE), PACKAGE, |manifest| {
            let signed = String::from_utf8_lossy(manifest).replace("0.4.0", "0.2.0");
            Some(signer.sign(signed.as_bytes()))
        });
        let found = find(&version("0.3.0"), server.config(&signer.public_key()));
        assert!(matches!(found, Err(Error::Minisign(_))), "{found:?}");
        assert_eq!(server.paths(), ["/latest.json", "/latest.json.sig"]);
    }

    #[test]
    fn an_unsigned_manifest_is_refused() {
        let signer = Signer::new();
        let server = serve("0.4.0", signer.sign(PACKAGE), PACKAGE, |_| None);
        let found = find(&version("0.1.0"), server.config(&signer.public_key()));
        assert!(matches!(found, Err(Error::Network(_))), "{found:?}");
        assert_eq!(server.paths(), ["/latest.json", "/latest.json.sig"]);
    }

    #[test]
    fn a_manifest_signed_with_another_key_is_refused() {
        let signer = Signer::new();
        let server = serve("0.4.0", signer.sign(PACKAGE), PACKAGE, |manifest| {
            Some(Signer::another().sign(manifest))
        });
        let found = find(&version("0.1.0"), server.config(&signer.public_key()));
        assert!(matches!(found, Err(Error::Minisign(_))), "{found:?}");
    }

    #[test]
    fn an_update_that_is_not_the_signed_release_is_refused() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let config = server.config(&signer.public_key());
        let signed = signed_release(&config).unwrap();
        let update = find(&version("0.1.0"), config).unwrap().expect("an update");
        let later = Update {
            version: "0.5.0".to_owned(),
            ..update.clone()
        };
        let older_package = Update {
            signature: signer.sign(b"Merle 0.2.0 as an AppImage"),
            ..update.clone()
        };
        assert_eq!(
            [
                is_signed(&signed, &update),
                is_signed(&signed, &later),
                is_signed(&signed, &older_package)
            ],
            [true, false, false]
        );
    }

    #[test]
    fn an_update_signed_for_another_platform_or_format_is_refused() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let config = server.config(&signer.public_key());
        let signed = signed_release(&config).unwrap();
        let update = find(&version("0.1.0"), config).unwrap().expect("an update");
        let with = |key: &str| {
            let mut signed = signed.clone();
            let RemoteReleaseData::Static { platforms } = &mut signed.data else {
                panic!("a static manifest");
            };
            let mine = platforms.remove(&platform_key()).unwrap();
            platforms.insert(key.to_owned(), mine);
            signed
        };
        assert!(is_signed_for(&with(&platform_key()), &update, &platform_key()));
        assert!(!is_signed_for(
            &with("elsewhere-x86_64"),
            &update,
            &platform_key()
        ));
        let other_format = Update {
            format: cargo_packager_updater::UpdateFormat::Nsis,
            ..update
        };
        assert!(!is_signed_for(&signed, &other_format, &platform_key()));
    }

    #[test]
    fn packages_from_an_earlier_run_are_removed_and_the_waiting_one_is_kept() {
        let downloads = tempfile::tempdir().unwrap();
        let old = downloads.path().join("merle-update-old");
        let waiting = downloads.path().join("merle-update-waiting");
        let other = downloads.path().join("notes.txt");
        for file in [&old, &waiting, &other] {
            std::fs::write(file, b"x").unwrap();
        }
        remove_stale(downloads.path(), Some(&waiting));
        assert_eq!(
            [old.exists(), waiting.exists(), other.exists()],
            [false, true, true]
        );
        remove_stale(downloads.path(), None);
        assert!(!waiting.exists());
    }

    #[test]
    fn a_package_changed_after_download_is_not_installed() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let ready = fetch(&server, &signer).unwrap();
        std::fs::write(ready.package.path(), b"Merle 0.4.0, swapped on disk").unwrap();
        let installed = install(&ready);
        assert!(matches!(installed, Err(Error::Minisign(_))), "{installed:?}");
    }

    #[test]
    fn downloads_go_to_the_users_cache_directory() {
        let downloads = downloads().expect("a cache directory");
        let cache = dirs::cache_dir().expect("a cache directory");
        assert!(
            downloads.starts_with(&cache) && !downloads.starts_with(std::env::temp_dir()),
            "{}",
            downloads.display()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_package_is_removed_once_installed() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let downloads = tempfile::tempdir().unwrap();
        let update = find(&version("0.1.0"), server.config(&signer.public_key())).unwrap();
        let mut ready = download(update.expect("an update"), downloads.path()).unwrap();
        let appimage = downloads.path().join("merle.AppImage");
        std::fs::write(&appimage, b"Merle 0.1.0 as an AppImage").unwrap();
        ready.update.extract_path = appimage.clone();
        let package = ready.package.path().to_owned();
        install(&ready).unwrap();
        assert_eq!(
            (std::fs::read(&appimage).unwrap().as_slice(), package.exists()),
            (PACKAGE, false)
        );
    }

    #[test]
    fn checking_leaves_the_environment_unchanged() {
        #[allow(unsafe_code)]
        // SAFETY: nextest runs each test in a process of its own, and this one starts no thread
        // before it.
        unsafe {
            set_certificate_paths();
        }
        let before: Vec<_> = std::env::vars_os().collect();
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let update = find(&version("0.1.0"), server.config(&signer.public_key())).unwrap();
        assert!(update.is_some());
        assert_eq!(std::env::vars_os().collect::<Vec<_>>(), before);
    }

    #[test]
    fn a_check_offers_a_quantum_safe_key_exchange_first() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        find(&version("0.1.0"), server.config(&signer.public_key())).unwrap();
        let used = rustls::crypto::CryptoProvider::get_default().expect("the check chose one");
        assert_eq!(used.kx_groups[0].name(), rustls::NamedGroup::X25519MLKEM768);
    }

    #[test]
    fn a_signed_downgrade_is_not_offered() {
        let signer = Signer::new();
        for offered in ["0.1.0", "0.0.9", "v0.1.0-rc.1"] {
            let server = release(offered, signer.sign(PACKAGE), PACKAGE);
            let found = find(&version("0.1.0"), server.config(&signer.public_key())).unwrap();
            assert!(found.is_none(), "{offered} was offered to 0.1.0");
            assert_eq!(server.paths(), ["/latest.json", "/latest.json.sig"]);
        }
    }

    #[test]
    fn the_check_and_its_signature_send_no_identifiers() {
        let signer = Signer::new();
        let server = release("0.1.0", signer.sign(PACKAGE), PACKAGE);
        find(&version("0.1.0"), server.config(&signer.public_key())).unwrap();
        let heads = server.heads();
        let firsts: Vec<_> = heads.iter().filter_map(|head| head.lines().next()).collect();
        assert_eq!(
            firsts,
            ["GET /latest.json HTTP/1.1", "GET /latest.json.sig HTTP/1.1"]
        );
        let headers: Vec<String> = heads
            .iter()
            .flat_map(|head| head.lines().skip(1))
            .filter_map(|line| line.split_once(':'))
            .map(|(name, _)| name.to_ascii_lowercase())
            .collect();
        assert!(
            headers
                .iter()
                .all(|name| ["host", "accept", "accept-encoding"].contains(&name.as_str())),
            "{headers:?}"
        );
    }

    #[test]
    fn versions_compare_by_semver_and_never_downgrade() {
        let pairs = [
            ("0.9.0", "0.10.0", true),
            ("0.4.0-rc.1", "0.4.0", true),
            ("0.4.0", "0.4.1", true),
            ("0.4.0", "0.4.0", false),
            ("0.4.0", "0.3.9", false),
            ("0.4.0", "0.4.0-rc.1", false),
            ("1.0.0", "0.99.0", false),
        ];
        for (current, offered, expected) in pairs {
            assert_eq!(
                newer(&version(current), &version(offered)),
                expected,
                "{current} -> {offered}"
            );
        }
    }

    #[test]
    fn appimage_app_and_windows_installs_update_themselves_and_a_deb_does_not() {
        let kinds = [
            install_kind(
                "linux",
                Path::new("/tmp/.mount_merleX/usr/bin/merle"),
                true,
                false,
            ),
            install_kind(
                "macos",
                Path::new("/Applications/Merle.app/Contents/MacOS/merle"),
                false,
                false,
            ),
            install_kind(
                "windows",
                Path::new(r"C:\Users\ann\AppData\Local\Merle\merle.exe"),
                false,
                true,
            ),
            install_kind("linux", Path::new("/usr/bin/merle"), false, false),
            install_kind(
                "linux",
                Path::new("/home/ann/merle/target/release/merle"),
                false,
                false,
            ),
            install_kind(
                "windows",
                Path::new(r"C:\src\merle\target\release\merle.exe"),
                false,
                false,
            ),
        ];
        assert_eq!(
            kinds,
            [
                Install::AppImage,
                Install::App,
                Install::Nsis,
                Install::Deb,
                Install::Unpackaged,
                Install::Unpackaged,
            ]
        );
        let updating: Vec<bool> = kinds.iter().map(|kind| kind.updates_itself()).collect();
        assert_eq!(updating, [true, true, true, false, false, false]);
    }

    #[test]
    fn only_merle_in_an_app_bundle_may_call_the_notification_centre() {
        let bundled = [
            "/Applications/Merle.app/Contents/MacOS/merle",
            "/Users/ann/merle/target/release/merle",
            "/Users/ann/merle/target/debug/deps/app-0123456789abcdef",
        ]
        .map(|exe| install_kind("macos", Path::new(exe), false, false).in_app_bundle());
        assert_eq!(bundled, [true, false, false]);
    }

    #[test]
    fn a_ready_update_says_restart_to_update() {
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let ready = State::Ready(Box::new(fetch(&server, &signer).unwrap()));
        assert_eq!(
            (headline(Some(&ready)), toast_text(&ready).as_deref()),
            (
                "Merle 0.4.0 is ready".into(),
                Some("Merle 0.4.0 is ready · Restart to update")
            )
        );
    }

    #[test]
    fn every_update_state_has_its_words_and_one_button() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_925_600);
        let checked = now - Duration::from_secs((9 * 60 + 48) * 60);
        let signer = Signer::new();
        let ready = fetch(&release("0.4.0", signer.sign(PACKAGE), PACKAGE), &signer).unwrap();
        let version = || "0.4.0".to_owned();
        let install_failed = State::InstallFailed {
            version: version(),
            reason: "No space left.".to_owned(),
        };
        let (check, again, restart) = (Some("Check now"), Some("Try again"), Some("Restart to update"));
        let states = [
            (None, "This build never checks for updates", None, false),
            (
                Some(State::Idle),
                "Merle hasn't checked for updates yet",
                check,
                false,
            ),
            (Some(State::Checking), "Checking for updates…", check, true),
            (
                Some(State::UpToDate(checked)),
                "Up to date, checked today at 08:12",
                check,
                false,
            ),
            (
                Some(State::Downloading(version())),
                "Downloading Merle 0.4.0…",
                check,
                true,
            ),
            (
                Some(State::Ready(Box::new(ready))),
                "Merle 0.4.0 is ready",
                restart,
                false,
            ),
            (
                Some(State::Available(version())),
                "Merle 0.4.0 is out. Update with your package manager.",
                check,
                false,
            ),
            (
                Some(State::Installing(version())),
                "Installing Merle 0.4.0…",
                restart,
                true,
            ),
            (
                Some(State::failed(None, &unreachable(String::new()))),
                "Couldn't check for updates. GitHub didn't answer. Check your internet connection.",
                again,
                false,
            ),
            (
                Some(install_failed),
                "Merle 0.4.0 didn't install. No space left.",
                again,
                false,
            ),
        ];
        for (state, words, button, busy) in states {
            let report = report(state.as_ref(), now, &TimeZone::UTC);
            assert_eq!(
                (report.words.as_str(), report.offer.map(Offer::label), report.busy),
                (words, button.map(SharedString::from), busy)
            );
        }
    }

    #[gpui_kit::test]
    fn a_failed_check_and_a_failed_download_say_why(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let signer = Signer::new();
        let nothing = Server::start(|_| Vec::new());
        let tampered = release("0.4.0", signer.sign(PACKAGE), b"Merle 0.4.0 with something added");
        let words = [nothing, tampered].map(|server| {
            run_once(cx, server.config(&signer.public_key()), Install::AppImage);
            cx.update(|cx| {
                let state = &cx.global::<Updates>().state;
                report(Some(state), SystemTime::now(), &TimeZone::UTC).words
            })
        });
        assert_eq!(
            words,
            [
                "Couldn't check for updates. This channel has no version yet.",
                "Merle 0.4.0 didn't download. It isn't signed with Merle's key, so Merle didn't use it.",
            ]
        );
    }

    #[gpui_kit::test]
    fn a_release_is_downloaded_in_the_background_once_its_manifest_checks_out(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        run_once(cx, server.config(&signer.public_key()), Install::AppImage);
        let kept = cx.update(|cx| match &cx.global::<Updates>().state {
            State::Ready(ready) => std::fs::read(ready.package.path()).ok(),
            _ => None,
        });
        assert_eq!(kept.as_deref(), Some(PACKAGE));
        assert_eq!(
            server.paths(),
            [
                "/latest.json",
                "/latest.json.sig",
                "/latest.json",
                "/merle.AppImage"
            ]
        );
    }

    #[gpui_kit::test]
    fn a_deb_install_is_told_to_use_its_package_manager_and_downloads_nothing(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        run_once(cx, server.config(&signer.public_key()), Install::Deb);
        let toast = cx.update(|cx| toast_text(&cx.global::<Updates>().state));
        assert_eq!(
            toast.as_deref(),
            Some("Merle 0.4.0 is out · Update with your package manager")
        );
        assert_eq!(
            server.paths(),
            ["/latest.json", "/latest.json.sig", "/latest.json"]
        );
    }

    #[gpui_kit::test]
    async fn checks_at_start_and_again_every_day(cx: &mut TestAppContext) {
        let (requests, received) = async_channel::bounded(1);
        cx.update(|cx| schedule(requests, cx));
        cx.run_until_parked();
        let at_start = received.try_recv().ok();
        cx.executor().advance_clock(EVERY / 2);
        cx.run_until_parked();
        let half_a_day = received.try_recv().ok();
        cx.executor().advance_clock(EVERY / 2);
        cx.run_until_parked();
        let a_day = received.try_recv().ok();
        assert_eq!(
            (at_start, half_a_day, a_day),
            (Some(Request::Scheduled), None, Some(Request::Scheduled))
        );
    }

    /// Opens Settings on a new profile at About, with an updater whose requests come out of the
    /// receiver.
    async fn open_settings(
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        gpui_kit::AnyWindowHandle,
        Entity<Mail>,
        async_channel::Receiver<Request>,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let mail = cx
            .update(|cx| Mail::open(Profile::scratch(directory.path()), cx))
            .unwrap();
        let (requests, received) = async_channel::bounded(1);
        cx.update(|cx| cx.set_global(Updates::new(requests)));
        let shown = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| SettingsScreen::new(shown, window, cx))
            })
        });
        let (window, screen) = opening.await.expect("open the settings window");
        cx.update_window(window, |_, window, cx| {
            screen.update(cx, |screen, cx| screen.show(Area::About, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        (directory, window, mail, received)
    }

    fn click(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: &'static str) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn about_checks_automatically_by_default_and_offers_check_now(cx: &mut TestAppContext) {
        let (_directory, window, mail, received) = open_settings(cx).await;
        let saved =
            |cx: &mut TestAppContext| cx.update(|cx| mail.read(cx).store().settings().unwrap().check_updates);
        let by_default = (saved(cx), cx.update(|cx| mail.read(cx).settings().check_updates));
        click(cx, window, "check-now");
        let asked = received.try_recv().ok();
        click(cx, window, "check-updates");
        assert_eq!(
            (by_default, asked, saved(cx)),
            ((true, true), Some(Request::Now), false)
        );
    }

    #[gpui_kit::test]
    async fn the_channel_and_the_daily_check_are_set_with_the_keyboard(cx: &mut TestAppContext) {
        let (_directory, window, mail, _received) = open_settings(cx).await;
        let beta = |settings: &mut engine::Settings| settings.update_channel = Some(UpdateChannel::Beta);
        cx.update(|cx| mail.update(cx, |mail, cx| mail.change_settings(beta, cx)))
            .unwrap();
        let saved = |cx: &mut TestAppContext| cx.update(|cx| mail.read(cx).store().settings().unwrap());
        let press = |key: &str, cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        // The source, the report, Check now, then the radios, where only the chosen one is a stop.
        for key in ["tab", "tab", "tab", "tab", "down"] {
            press(key, cx);
        }
        let channel = saved(cx).update_channel;
        press("tab", cx);
        press("space", cx);
        assert_eq!(
            (channel, saved(cx).check_updates),
            (Some(UpdateChannel::Alpha), false)
        );
    }

    #[gpui_kit::test]
    async fn only_a_check_from_the_menu_says_merle_is_up_to_date(cx: &mut TestAppContext) {
        let (_directory, window, _mail, received) = open_settings(cx).await;
        cx.update(|cx| set_state(State::UpToDate(SystemTime::now()), cx));
        let unasked = cx.has_pending_prompt();
        ask_and_end(cx, window, State::UpToDate(SystemTime::now()));
        assert_eq!(
            (unasked, received.try_recv().ok(), cx.pending_prompt()),
            (
                false,
                Some(Request::Now),
                Some((
                    "Merle is up to date".to_owned(),
                    format!("You have version {}.", env!("CARGO_PKG_VERSION"))
                ))
            )
        );
        cx.simulate_prompt_answer("OK");
        cx.update(|cx| set_state(State::UpToDate(SystemTime::now()), cx));
        assert!(!cx.has_pending_prompt());
    }

    /// Asks for a check as the menu does, then has the updater end in `state`.
    fn ask_and_end(cx: &mut TestAppContext, window: AnyWindowHandle, state: State) {
        cx.update_window(window, |_, window, cx| check_and_tell(window, cx))
            .unwrap();
        cx.update(|cx| set_state(state, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn a_failed_check_from_the_menu_says_so(cx: &mut TestAppContext) {
        let (_directory, window, _mail, _received) = open_settings(cx).await;
        ask_and_end(cx, window, State::failed(None, &unreachable(String::new())));
        assert_eq!(
            cx.pending_prompt(),
            Some((
                "Couldn't check for updates".to_owned(),
                "GitHub didn't answer. Check your internet connection.".to_owned()
            ))
        );
    }

    #[gpui_kit::test]
    async fn the_menu_offers_a_ready_update_and_restarts_only_when_told(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, window, _mail, _received) = open_settings(cx).await;
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let ready = fetch(&server, &signer).unwrap();
        // The install refuses it, so choosing the restart installs nothing.
        std::fs::write(ready.package.path(), b"changed").unwrap();
        ask_and_end(cx, window, State::Ready(Box::new(ready)));
        let offered = cx.pending_prompt().map(|(message, _)| message);
        cx.simulate_prompt_answer("Later");
        cx.run_until_parked();
        let waits = cx.update(|cx| matches!(cx.global::<Updates>().state, State::Ready(_)));
        cx.update_window(window, |_, window, cx| check_and_tell(window, cx))
            .unwrap();
        cx.simulate_prompt_answer("Restart to update");
        cx.run_until_parked();
        let told = cx.pending_prompt().map(|(message, _)| message);
        assert_eq!(
            (offered.as_deref(), waits, told.as_deref()),
            (
                Some("Merle 0.4.0 is ready"),
                true,
                Some("Merle 0.4.0 didn't install")
            )
        );
    }

    #[gpui_kit::test]
    async fn a_check_the_user_asked_for_survives_a_switch_of_channel_with_automatic_checks_off(
        cx: &mut TestAppContext,
    ) {
        let (_directory, window, mail, received) = open_settings(cx).await;
        click(cx, window, "check-updates");
        ask_and_end(cx, window, State::Checking);
        let asked = received.try_recv().ok();
        let other = match cx.update(|cx| channel(cx)) {
            UpdateChannel::Stable => "update-channel-alpha",
            UpdateChannel::Beta | UpdateChannel::Alpha => "update-channel-stable",
        };
        click(cx, window, other);
        cx.update(|cx| set_state(State::Idle, cx));
        let next = received.try_recv().unwrap();
        let mail = mail.downgrade();
        let runs = cx.update(|cx| wanted(next, &mail, cx));
        cx.update(|cx| set_state(State::UpToDate(SystemTime::now()), cx));
        let told = cx.has_pending_prompt();
        let runs_unasked = cx.update(|cx| wanted(next, &mail, cx));
        assert_eq!(
            (asked, next, runs, told, runs_unasked),
            (Some(Request::Now), Request::Scheduled, true, true, false)
        );
    }

    #[gpui_kit::test]
    async fn the_ready_toast_shows_once(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (_directory, window, _mail, _received) = open_settings(cx).await;
        let signer = Signer::new();
        let server = release("0.4.0", signer.sign(PACKAGE), PACKAGE);
        let toasts = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| window.notifications(cx).len())
                .unwrap()
        };
        let first = fetch(&server, &signer).unwrap();
        cx.update(|cx| set_state(State::Ready(Box::new(first)), cx));
        cx.run_until_parked();
        let shown = toasts(cx);
        for wait in [Duration::from_secs(6), Duration::from_secs(1)] {
            cx.executor().advance_clock(wait);
            cx.run_until_parked();
        }
        let hidden = toasts(cx);
        let again = fetch(&server, &signer).unwrap();
        cx.update(|cx| {
            set_state(State::Checking, cx);
            set_state(State::Ready(Box::new(again)), cx);
        });
        cx.run_until_parked();
        assert_eq!((shown, hidden, toasts(cx)), (1, 0, 0));
    }
}
