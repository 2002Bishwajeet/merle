//! Settings (#26, #263): one view per area, shown in the sheet while the sidebar lists the
//! areas. Each is one column of plain rows, but About (docs/DESIGN.md, "Settings"). Every control saves itself
//! and says so. This file has the screen, the areas and saving; each area has a file of its own, and
//! `controls` what they share.

mod about;
mod accounts;
mod agents;
mod appearance;
mod compose;
mod contacts;
pub(crate) mod controls;
mod encryption;
mod identities;
mod inbox;
mod notifications;
mod own_keys;
mod photo_sample;
mod preview;
mod rules;
mod senders;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use engine::{AccountId, Appearance, Category, Density, Settings, TextSize, UpdateChannel};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::SliderState;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window, actions,
    div,
};
use mail_pgp::{Fingerprint, PublicKey};
use mail_smime::Certificate;

use crate::account_trouble::Fix;
use crate::mail::Mail;
use crate::reasons::said;
use crate::spelling::Languages;
use crate::tab_editor::{TabEditor, TabEditorEvent};
use crate::texts;
use crate::theme;
use crate::{desktop, menu};

pub(crate) use accounts::item;
pub(crate) use contacts::standing;
pub(crate) use controls::{fingerprint, segment};
pub(crate) use inbox::{category_label, category_name};

use controls::view_title;

actions!(settings, [CloseSettings]);

pub(crate) const KEY_CONTEXT: &str = "Settings";
/// How long the "Saved" stamp stays after a control saves.
pub(crate) const SAVED_FOR: Duration = Duration::from_secs(2);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseSettings, Some(KEY_CONTEXT))]);
}

/// The settings in effect, for views that don't hold the profile.
#[derive(Default)]
struct Current(Settings);

impl Global for Current {}

/// Makes `settings` the ones in effect and redraws every window with them.
pub(crate) fn publish(settings: &Settings, cx: &mut App) {
    cx.set_global(Current(settings.clone()));
    if texts::speak(settings.language.as_deref()) {
        menu::show(cx);
        desktop::show_tray(cx);
    }
    theme::apply(settings, cx);
    cx.refresh_windows();
}

/// Has `change` give a view the texts it holds, rather than asks for as it draws, in a new language.
pub(crate) fn on_change<V: 'static>(
    window: &Window,
    cx: &mut Context<V>,
    change: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> Subscription {
    cx.observe_global_in::<Current>(window, change)
}

pub fn appearance(cx: &App) -> Appearance {
    cx.try_global::<Current>()
        .map_or_else(Appearance::default, |current| current.0.appearance)
}

fn checks_updates(cx: &App) -> bool {
    cx.try_global::<Current>().map_or_else(
        || Settings::default().check_updates,
        |current| current.0.check_updates,
    )
}

/// The update channel the user chose, if they did.
pub(crate) fn chosen_update_channel(cx: &App) -> Option<UpdateChannel> {
    cx.try_global::<Current>()
        .and_then(|current| current.0.update_channel)
}

pub fn density(cx: &App) -> Density {
    cx.try_global::<Current>()
        .map_or_else(Density::default, |current| current.0.density)
}

/// Whether buttons, tooltips, the search field and toasts name their keys (docs/DESIGN.md, "Keys").
pub(crate) fn show_keys(cx: &App) -> bool {
    cx.try_global::<Current>()
        .is_some_and(|current| current.0.show_keys)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    Close,
    AddAccount,
    ImportMail,
    EditAccount(AccountId),
    /// Do what ends the account's trouble.
    FixAccount(AccountId, Fix),
    AccountRemoved,
    /// Show the approval card of the send an agent asks for.
    ReadAgentSend,
    /// Open a tab in the tab editor, or with `None` a new one.
    EditTab(Option<Category>),
}

/// A settings area: one view each, listed in the sidebar while Settings is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Area {
    #[default]
    Accounts,
    Appearance,
    Inbox,
    Rules,
    Notifications,
    Compose,
    Encryption,
    Agents,
    About,
}

impl Area {
    pub const ALL: [Self; 9] = [
        Self::Accounts,
        Self::Appearance,
        Self::Inbox,
        Self::Rules,
        Self::Notifications,
        Self::Compose,
        Self::Encryption,
        Self::Agents,
        Self::About,
    ];

    /// The area's name, in the sidebar and as its view's title.
    pub fn label(self) -> SharedString {
        match self {
            Self::Accounts => text!("accounts.title"),
            Self::Appearance => text!("appearance.title"),
            Self::Inbox => text!("mailbox.inbox"),
            Self::Rules => text!("rules.title"),
            Self::Notifications => text!("notifications.title"),
            Self::Compose => text!("sidebar.compose"),
            Self::Encryption => text!("encryption.title"),
            Self::Agents => text!("agents.title"),
            Self::About => text!("about.title"),
        }
    }

    /// What the ids of its row and its view name it by, in every language.
    pub fn key(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::Appearance => "Appearance",
            Self::Inbox => "Inbox",
            Self::Rules => "Rules",
            Self::Notifications => "Notifications",
            Self::Compose => "Compose",
            Self::Encryption => "Encryption",
            Self::Agents => "Agents",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Accounts => IconName::CircleUser,
            Self::Appearance => IconName::Palette,
            Self::Inbox => IconName::Inbox,
            Self::Rules => IconName::ListFilter,
            Self::Notifications => IconName::Bell,
            Self::Compose => IconName::SquarePen,
            Self::Encryption => IconName::Lock,
            Self::Agents => IconName::Bot,
            Self::About => IconName::Info,
        }
    }
}

enum Check {
    Running,
    Passed,
    Failed(SharedString),
}

pub struct SettingsScreen {
    mail: Entity<Mail>,
    focus: FocusHandle,
    area: Area,
    scroll: ScrollHandle,
    /// Whether `Pictures in mail` has come into view, once the reader led there.
    pictures_in_view: Option<Rc<Cell<bool>>>,
    /// Clears the "Saved" stamp a while after the last control saved.
    saved: Option<Task<()>>,
    /// The control whose last change wasn't saved, and why.
    failed: Option<(SharedString, SharedString)>,
    /// The row that is open.
    opened: Option<SharedString>,
    checks: HashMap<AccountId, Check>,
    /// What became of asking gravatar.com about an account, unless it answered.
    lookups: HashMap<AccountId, Check>,
    /// How the search for the address book of each account went.
    contacts_checks: HashMap<AccountId, Check>,
    /// The focus of each account's row, in Accounts and in Agents.
    rows: HashMap<AccountId, FocusHandle>,
    /// The account that is open in Accounts.
    account: Option<accounts::OpenAccount>,
    identity: Option<identities::IdentityForm>,
    rule: Option<rules::RuleForm>,
    keys: Vec<PublicKey>,
    /// When the last backup of each of `keys` was written.
    backups: HashMap<Fingerprint, SystemTime>,
    /// The user's own S/MIME certificates.
    certificates: Vec<Certificate>,
    pkcs12: Option<encryption::Pkcs12Import>,
    /// Everyone else whose key or certificate is kept.
    people: contacts::People,
    /// The keys and certificates being read off the UI thread.
    loading_contacts: Option<Task<()>>,
    keys_note: Option<own_keys::KeysNote>,
    key_form: Option<own_keys::KeyForm>,
    /// A key being imported, saved or given an expiry.
    key_work: Option<Task<()>>,
    /// The open row of a key, so Tab goes on from there once an action is done.
    key_focus: FocusHandle,
    /// Whether `opened` is what the user chose in Encryption, rather than the row it opens on.
    key_opened: bool,
    /// The name or address typed to find a person among `people`, or the address to look for a key of.
    find: Entity<InputState>,
    finding: Option<Task<()>>,
    /// The address to add to the agents' recipient allowlist.
    allow: Entity<InputState>,
    senders: senders::Senders,
    /// The higher level picked for the account that is open in Agents, waiting for `Allow`.
    widening: Option<agents::Widening>,
    /// Whether the account open in Agents shows its folders, encrypted mail and changes.
    extras_open: bool,
    /// The activity log in Agents, read off the UI thread.
    log: agents::Log,
    /// What `Show how…` shows in Agents, once pressed: the command, or none for this install.
    connect: Option<Option<SharedString>>,
    /// The rows of the tabs, while Inbox shows.
    tabs: Option<Entity<TabEditor>>,
    /// What spelling can be checked in.
    languages: Languages,
    /// The language the names were last written in.
    language: Option<String>,
    text_size: Entity<SliderState>,
    /// The text size the slider was last put at.
    text_size_shown: TextSize,
    /// What About shows, while it does.
    about: Option<about::About>,
    /// What Notifications keeps.
    page: notifications::Page,
}

impl EventEmitter<SettingsEvent> for SettingsScreen {}

impl Focusable for SettingsScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsScreen {
    pub fn new(mail: Entity<Mail>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(text!("contacts.find_by")));
        cx.subscribe(&find, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })
        .detach();
        // A person's row isn't drawn, nor holds the focus, once it is scrolled out of view.
        cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx))
            .detach();
        let allow = cx.new(|cx| InputState::new(window, cx).placeholder("name@example.org"));
        cx.on_release(|this, cx| {
            if let Some(Err(error)) = this.keep_name(cx) {
                log::warn!("an account's name wasn't saved: {error}");
            }
        })
        .detach();
        let size = mail.read(cx).settings().text_size;
        let text_size = Self::text_size_slider(size, window, cx);
        cx.observe_in(&mail, window, |this, mail, window, cx| {
            this.show_text_size(window, cx);
            let settings = mail.read(cx).settings();
            if this.language != settings.language {
                this.language.clone_from(&settings.language);
                this.find.update(cx, |find, cx| {
                    find.set_placeholder(text!("contacts.find_by"), window, cx);
                });
            }
        })
        .detach();
        let mut screen = Self {
            language: mail.read(cx).settings().language.clone(),
            mail,
            focus,
            area: Area::default(),
            scroll: ScrollHandle::new(),
            pictures_in_view: None,
            saved: None,
            failed: None,
            opened: None,
            checks: HashMap::new(),
            lookups: HashMap::new(),
            contacts_checks: HashMap::new(),
            rows: HashMap::new(),
            account: None,
            identity: None,
            rule: None,
            keys: Vec::new(),
            backups: HashMap::new(),
            certificates: Vec::new(),
            pkcs12: None,
            people: contacts::People::default(),
            loading_contacts: None,
            keys_note: None,
            key_form: None,
            key_work: None,
            key_focus: cx.focus_handle(),
            key_opened: false,
            find,
            finding: None,
            allow,
            senders: senders::Senders::new(window, cx),
            widening: None,
            extras_open: false,
            log: agents::Log::default(),
            connect: None,
            tabs: None,
            languages: Languages::default(),
            text_size,
            text_size_shown: size,
            about: None,
            page: notifications::Page::new(cx),
        };
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.follow_permission(cx);
            }
        })
        .detach();
        cx.observe(&screen.mail, |this, _, cx| this.follow_log(cx))
            .detach();
        screen.reload_keys(cx);
        screen
    }

    pub fn area(&self) -> Area {
        self.area
    }

    /// Shows `area`'s view, with the focus in it so Esc returns to the mail.
    pub fn show(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) {
        self.close_account(window, cx);
        self.area = area;
        self.scroll = ScrollHandle::new();
        self.pictures_in_view = None;
        self.saved = None;
        self.failed = None;
        self.opened = None;
        self.widening = None;
        self.extras_open = false;
        self.log = agents::Log::default();
        self.connect = None;
        self.follow_log(cx);
        self.identity = None;
        self.rule = None;
        self.key_opened = false;
        self.people.close();
        self.find.update(cx, |find, cx| find.set_value("", window, cx));
        self.key_form = None;
        self.keys_note = None;
        self.about = match area {
            Area::About => self.about.take().or_else(|| Some(about::About::new(cx))),
            _ => None,
        };
        self.tabs = (area == Area::Inbox).then(|| self.tab_rows(window, cx));
        self.page = notifications::Page::new(cx);
        self.follow_permission(cx);
        if area == Area::Inbox {
            self.senders.read(self.mail.read(cx));
        }
        if area == Area::Compose {
            self.load_languages(cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Shows Inbox with `Pictures in mail` in view.
    pub(crate) fn show_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Area::Inbox, window, cx);
        self.pictures_in_view = Some(Rc::default());
    }

    /// Applies `change` to the settings, keeps it in the store and stamps the view "Saved", or says
    /// under the control `id` why it isn't. Whether it was saved.
    pub(crate) fn save(
        &mut self,
        id: impl Into<SharedString>,
        change: impl FnOnce(&mut Settings),
        cx: &mut Context<Self>,
    ) -> bool {
        let saved = self.mail.update(cx, |mail, cx| mail.change_settings(change, cx));
        self.report(id, saved.map_err(said), cx)
    }

    /// Stamps a change made with the control `id` "Saved", or says under it why it isn't.
    fn report(
        &mut self,
        id: impl Into<SharedString>,
        saved: Result<(), String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let done = saved.is_ok();
        match saved {
            Ok(()) => self.stamp(cx),
            Err(error) => {
                self.saved = None;
                self.failed = Some((id.into(), text!("settings.not_saved", error = error)));
                cx.notify();
            }
        }
        done
    }

    fn tab_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TabEditor> {
        let tabs = cx.new(|cx| TabEditor::in_settings(self.mail.clone(), window, cx));
        cx.subscribe(&tabs, |this, _, event: &TabEditorEvent, cx| match event {
            TabEditorEvent::Edit(tab) => cx.emit(SettingsEvent::EditTab(*tab)),
            TabEditorEvent::Saved => this.stamp(cx),
            _ => {}
        })
        .detach();
        tabs
    }

    /// Shows the quiet "Saved" stamp for a while.
    pub(crate) fn stamp(&mut self, cx: &mut Context<Self>) {
        self.failed = None;
        self.saved = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            this.update(cx, |this, cx| {
                this.saved = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Whether a connection test, a question to gravatar.com, work on a key, a certificate import, a key
    /// lookup, or reading contacts' keys and certificates is under way, or About's print isn't here yet.
    pub fn checking(&self, cx: &App) -> bool {
        self.checks
            .values()
            .chain(self.lookups.values())
            .chain(self.contacts_checks.values())
            .any(|check| matches!(check, Check::Running))
            || self.key_work.is_some()
            || self.loading_contacts.is_some()
            || self
                .pkcs12
                .as_ref()
                .is_some_and(|import| import.importing.is_some())
            || self.finding.is_some()
            || self.about.as_ref().is_some_and(|about| about.loading(cx))
            || self.tabs.as_ref().is_some_and(|tabs| !tabs.read(cx).settled())
    }

    fn reload_keys(&mut self, cx: &mut Context<Self>) {
        match self.mail.update(cx, |mail, _| mail.public_keys()) {
            Ok(keys) => self.keys = keys,
            Err(error) => self.note(own_keys::OWN_KEYS, Err(said(error)), cx),
        }
        let mail = self.mail.read(cx);
        let fingerprints = self.keys.iter().map(PublicKey::fingerprint);
        self.backups = fingerprints
            .filter_map(|key| mail.key_backup(&key).map(|at| (key, at)))
            .collect();
        let reading = mail.kept_keys(cx);
        self.loading_contacts = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |this, cx| {
                match read {
                    Ok(kept) => {
                        this.certificates = kept.own;
                        this.people.list(kept.others);
                    }
                    Err(error) => this.note(contacts::CONTACT_KEYS, Err(error), cx),
                }
                this.loading_contacts = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn check(&mut self, account: AccountId, cx: &mut Context<Self>) {
        let testing = self.mail.update(cx, |mail, cx| mail.test_account(account, cx));
        cx.spawn(async move |this, cx| {
            let result = testing.await;
            this.update(cx, |this, cx| {
                let check = match result {
                    Ok(()) => Check::Passed,
                    Err(error) => Check::Failed(error.into()),
                };
                this.tested(account, check, cx);
            })
            .ok();
        })
        .detach();
        self.tested(account, Check::Running, cx);
    }

    fn confirm_remove(
        &mut self,
        account: AccountId,
        label: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(text!("settings.remove_account", label = label))
                .description(text!("settings.remove_account_note"))
                .ok_text(text!("dialog.remove"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| this.remove(account, cx)).ok();
                    true
                })
        });
    }

    fn remove(&mut self, account: AccountId, cx: &mut Context<Self>) {
        self.account = None;
        self.checks.remove(&account);
        self.lookups.remove(&account);
        self.contacts_checks.remove(&account);
        self.mail
            .update(cx, |mail, cx| mail.remove_account(account, cx))
            .detach();
        cx.emit(SettingsEvent::AccountRemoved);
        cx.notify();
    }
}

impl Render for SettingsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = v_flex()
            .id(SharedString::from(format!("settings-view/{}", self.area.key())))
            .test_support()
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &CloseSettings, window, cx| {
                if !this.cancel_widening(window, cx) {
                    cx.emit(SettingsEvent::Close);
                }
            }))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .text_color(cx.theme().foreground);
        let groups = match self.area {
            Area::Accounts => self.accounts(window, cx),
            Area::Appearance => self.appearance(window, cx),
            Area::Inbox => self.inbox(cx),
            Area::Rules => self.rules(cx),
            Area::Notifications => self.notifications(window, cx),
            Area::Compose => self.compose(window, cx),
            Area::Encryption => self.encryption(window, cx),
            Area::Agents => self.agents(cx),
            Area::About => return self.about(view, window, cx).into_any_element(),
        };
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let title = match self.area {
            Area::Notifications => self.notifications_title(cx),
            area => view_title(area.label(), self.saved.is_some(), cx),
        };
        let narrow = theme::one_pane(window);
        let picture = (self.area == Area::Appearance)
            .then(|| preview::mail_picture(self.mail.read(cx).settings(), narrow, cx));
        let (over, beside) = if narrow { (picture, None) } else { (None, picture) };
        let (side, top) = theme::settings_inset(narrow);
        let view = view.px(side).pt(top).pb(side).child(
            v_flex()
                .id("settings-column")
                .test_support()
                .w_full()
                .max_w(match self.area {
                    Area::Appearance if !narrow => theme::appearance_width(),
                    _ => theme::settings_width(),
                })
                .child(div().pb(space.xl).child(title))
                .children(over.map(|picture| div().pb(space.xl).child(picture)))
                .child(v_flex().w_full().gap(space.xxl + space.sm).children(groups)),
        );
        match beside {
            Some(picture) => div()
                .relative()
                .size_full()
                .child(view)
                .child(picture)
                .into_any_element(),
            None => view.into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        AnyWindowHandle, Bounds, Hsla, ObjectFit, Pixels, RenderImage, Rgba, Role, TestAppContext,
        WindowOptions, point, px, size,
    };

    use engine::trust::KnownBy;
    use engine::{Acceptance, AgentAccess, AgentTool, Agents, NotifyMail};
    use mail_smime::testing::Ca;

    use crate::agents::hidden_at_first;

    use super::controls::spaced;
    use super::*;

    #[test]
    fn a_fingerprint_reads_in_groups_of_four() {
        assert_eq!(spaced("ABCD1234EF"), "ABCD 1234 EF");
    }

    /// The settings on a store with what `prepare` puts there, in a window tall enough for any area.
    async fn open_settings(cx: &mut TestAppContext, prepare: impl FnOnce(&mut mail_store::Store)) -> Opened {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        open_in_app(cx, prepare).await
    }

    /// As [`open_settings`], in an app that is already set up.
    async fn open_in_app(cx: &mut TestAppContext, prepare: impl FnOnce(&mut mail_store::Store)) -> Opened {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        prepare(&mut store);
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shown = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| SettingsScreen::new(shown, window, cx))
            })
        });
        let (window, screen) = opening.await.expect("open the settings window");
        let mut tall = crate::theme::window_size();
        tall.height *= 4.;
        cx.simulate_window_resize(window, tall);
        // A field says that it was left only in the active window.
        cx.update_window(window, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        Opened {
            _directory: directory,
            window,
            mail,
            screen,
        }
    }

    struct Opened {
        _directory: tempfile::TempDir,
        window: AnyWindowHandle,
        mail: Entity<Mail>,
        screen: Entity<SettingsScreen>,
    }

    impl Opened {
        fn show(&self, area: Area, cx: &mut TestAppContext) {
            self.act(cx, |window, cx| {
                self.screen.update(cx, |screen, cx| screen.show(area, window, cx));
            });
        }

        fn act(&self, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App)) {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx);
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }

        fn click(&self, id: &str, cx: &mut TestAppContext) {
            let id = SharedString::from(id.to_owned());
            self.act(cx, |window, cx| window.click(id, cx));
        }

        fn press(&self, key: &str, cx: &mut TestAppContext) {
            self.act(cx, |window, cx| window.press(key, cx));
        }

        fn find(&self, id: &str, cx: &mut TestAppContext) -> Option<ElementSnapshot> {
            let id = SharedString::from(id.to_owned());
            cx.update_window(self.window, |_, window, _| window.try_find(id))
                .unwrap()
        }

        /// Whether the row's button says the row is open, and whether it has the focus.
        fn row(&self, id: &str, cx: &mut TestAppContext) -> (Option<bool>, Option<bool>) {
            let row = self.find(id, cx).expect("the row shows");
            (row.expanded(), row.focused())
        }

        /// Moves the focus with Tab to `id`, then presses `key`.
        fn reach(&self, id: &str, key: &str, cx: &mut TestAppContext) {
            for _ in 0..60 {
                if self.find(id, cx).and_then(|found| found.focused()) == Some(true) {
                    self.press(key, cx);
                    return;
                }
                self.press("tab", cx);
            }
            panic!("Tab never reaches {id}");
        }

        fn input(&self, text: &str, cx: &mut TestAppContext) {
            self.act(cx, |window, cx| window.input(text, cx));
        }

        /// What `id` says to a screen reader, if it shows.
        fn says(&self, id: &str, cx: &mut TestAppContext) -> Option<String> {
            self.find(id, cx)?.label().map(str::to_owned)
        }

        /// The user's keys in the store.
        fn own_keys(&self, cx: &mut TestAppContext) -> Vec<PublicKey> {
            self.mail.update(cx, |mail, _| mail.public_keys()).unwrap()
        }

        fn stored(&self, cx: &mut TestAppContext) -> Settings {
            cx.update(|cx| self.mail.read(cx).store().settings().unwrap())
        }
    }

    fn one_account(store: &mut mail_store::Store) {
        crate::demo::seed(store, 0).unwrap();
    }

    #[gpui_kit::test]
    async fn known_senders_are_listed_with_their_source_and_removed(cx: &mut TestAppContext) {
        const BOB: &str = "bob@example.net";
        const MACHINE: &str = "no-reply@example.net";
        let opened = open_settings(cx, |store| {
            one_account(store);
            let now = SystemTime::now();
            for (email, by) in [(BOB, KnownBy::Sent), ("eve@example.net", KnownBy::Replied)] {
                assert!(store.know_sender(email, by, now).unwrap());
            }
        })
        .await;
        opened.show(Area::Inbox, cx);
        let known = |email: &str, cx: &mut TestAppContext| {
            cx.update(|cx| opened.mail.read(cx).store().knows(email).unwrap())
        };
        let add = |email: &str, cx: &mut TestAppContext| {
            opened.click("known-sender-address", cx);
            opened.input(email, cx);
            opened.click("known-sender-add", cx);
        };
        let row = format!("known-{BOB}");
        let said = opened.says(&row, cx).unwrap();
        assert!(
            said.starts_with("bob@example.net. You wrote to them · since "),
            "{said}"
        );
        let said = opened.says("known-eve@example.net", cx).unwrap();
        assert!(said.contains("They answered your mail"), "{said}");

        opened.click(&format!("forget-{BOB}"), cx);
        assert_eq!((opened.says(&row, cx), known(BOB, cx)), (None, false));
        add(BOB, cx);
        let said = opened.says(&row, cx).unwrap();
        assert!(said.contains("Added by you") && known(BOB, cx), "{said}");
        add(MACHINE, cx);
        let refused = opened.says("failed/known-senders", cx).is_some();
        assert_eq!((refused, known(MACHINE, cx)), (true, false));
    }

    #[gpui_kit::test]
    async fn whom_the_user_knows_changes_off_the_ui_thread(cx: &mut TestAppContext) {
        const BOB: &str = "bob@example.net";
        let opened = open_settings(cx, one_account).await;
        let mail = &opened.mail;
        let knows = |cx: &mut TestAppContext| cx.update(|cx| mail.read(cx).store().knows(BOB).unwrap());
        let adding = cx.update(|cx| mail.read(cx).know_sender(BOB.into(), cx));
        assert!(!knows(cx), "nothing is written yet");
        assert!(adding.await.unwrap() && knows(cx));
        let removing = cx.update(|cx| mail.read(cx).remove_known_sender(BOB.into(), cx));
        assert!(knows(cx), "nothing is written yet");
        removing.await.unwrap();
        assert!(!knows(cx));
        assert!(
            cx.update(|cx| mail.read(cx).know_sender(BOB.into(), cx))
                .await
                .unwrap()
        );
        let forgetting = cx.update(|cx| mail.read(cx).forget_contact(BOB.into(), cx));
        assert!(knows(cx), "nothing is written yet");
        forgetting.await.unwrap();
        assert!(!knows(cx));
    }

    #[gpui_kit::test]
    async fn a_suggested_server_is_trusted_only_once_confirmed(cx: &mut TestAppContext) {
        let mut account = None;
        let opened = open_settings(cx, |store| {
            let id = crate::demo::seed(store, 0).unwrap();
            let seen = ["mx.example.org".to_owned()];
            for other in 0..10 {
                let domain = format!("{other}.example.net");
                store.saw_server_ids(id, &seen, &domain).unwrap();
            }
            store.saw_server_ids(id, &seen, "example.org").unwrap();
            account = Some(id);
        })
        .await;
        let account = account.unwrap();
        let trust = |cx: &mut TestAppContext| {
            let trust = cx.update(|cx| opened.mail.read(cx).store().account_trust(account).unwrap());
            (trust.authserv_ids, trust.lookups)
        };
        opened.click(&format!("account-{}", account.0), cx);
        assert_eq!(trust(cx), (Vec::new(), false));
        assert!(opened.find("sender-lookups", cx).is_none(), "folded away");

        // It shows with the others the account trusts.
        opened.click("trust-suggested", cx);
        assert_eq!(trust(cx).0, ["mx.example.org"]);
        assert!(opened.find("trust-suggested", cx).is_none());
        opened.click("trusted-server-address", cx);
        opened.input("Relay.Example.org", cx);
        opened.click("trusted-server-add", cx);
        opened.click("trusted-server-mx.example.org", cx);
        opened.click("sender-lookups", cx);
        assert_eq!(trust(cx), (vec!["relay.example.org".to_owned()], true));
        opened.click("sender-checks", cx);
        assert!(opened.find("sender-lookups", cx).is_none(), "folded again");
    }

    #[gpui_kit::test]
    async fn the_inbox_area_sets_junk_filtering_per_account_pop3_ones_too(cx: &mut TestAppContext) {
        let mut accounts = Vec::new();
        let opened = open_settings(cx, |store| {
            accounts.extend([(); 2].map(|()| crate::demo::seed(store, 0).unwrap()));
        })
        .await;
        opened.show(Area::Inbox, cx);
        for toggle in ["junk-filter", "junk-trust"] {
            opened.click(&format!("{toggle}-{}", accounts[1].0), cx);
        }
        let kept = opened.stored(cx).junk;
        let kept: Vec<_> = accounts
            .iter()
            .map(|&account| (kept.filters(account), kept.trusts_server(account)))
            .collect();
        assert_eq!(kept, [(true, false), (false, true)]);

        let mut pop3 = None;
        let with_pop3 = open_settings(cx, |store| {
            one_account(store);
            let mut account = store.accounts().unwrap().remove(0);
            pop3 = Some(account.id);
            account.protocol = engine::Protocol::Pop3 {
                delete_after_days: None,
            };
            store.save_account(&account).unwrap();
        })
        .await;
        with_pop3.show(Area::Inbox, cx);
        let pop3 = pop3.unwrap().0;
        assert!(with_pop3.find(&format!("junk-filter-{pop3}"), cx).is_some());
    }

    /// The rules of `account` in the store, and the id of each.
    fn rules_of(opened: &Opened, account: AccountId, cx: &mut TestAppContext) -> Vec<(u64, engine::Rule)> {
        let rules = cx.update(|cx| opened.mail.read(cx).store().rules(account).unwrap());
        rules.into_iter().map(|(id, rule)| (id.0, rule)).collect()
    }

    fn rule(account: AccountId, name: &str, sender: &str, action: engine::RuleAction) -> engine::Rule {
        engine::Rule {
            account,
            name: name.into(),
            enabled: true,
            matches: engine::Matches::All,
            conditions: vec![engine::Condition::Text {
                field: engine::TextField::From,
                operator: engine::Operator::Contains,
                value: sender.into(),
            }],
            actions: vec![action],
        }
    }

    #[gpui_kit::test]
    async fn rules_are_written_and_edited_in_a_form_that_says_what_is_missing(cx: &mut TestAppContext) {
        let mut account = AccountId(0);
        let opened = open_settings(cx, |store| account = crate::demo::seed(store, 0).unwrap()).await;
        opened.show(Area::Rules, cx);
        opened.click(&format!("add-rule-{}", account.0), cx);
        opened.input("Big reports", cx);
        opened.click("rule-condition-0-value", cx);
        opened.input("grace@", cx);
        opened.click("add-condition", cx);
        opened.click("rule-condition-1-field", cx);
        opened.click("rule-condition-1-field-4", cx);
        opened.click("rule-condition-1-value", cx);
        opened.input("huge", cx);
        opened.click("finish-rule", cx);
        let no_size = opened.says("rule-error", cx);
        opened.click("rule-condition-1-value", cx);
        for _ in 0..4 {
            opened.press("backspace", cx);
        }
        opened.input("5 MB", cx);
        opened.press("enter", cx);
        let no_folder = opened.says("rule-error", cx);
        opened.click("rule-action-0-folder", cx);
        opened.click("rule-action-0-folder-Archive", cx);
        opened.click("add-action", cx);
        opened.click("rule-action-1-deed", cx);
        opened.click("rule-action-1-deed-4", cx);
        opened.click("rule-action-1-tag", cx);
        opened.input("work", cx);
        opened.press("enter", cx);
        assert_eq!(
            (no_size, no_folder, opened.find("rule-name", cx).is_some()),
            (
                Some("Write a size as 500 KB or 5 MB.".into()),
                Some(engine::RuleRefused::NoFolder.to_string()),
                false
            )
        );
        let mut written = rule(
            account,
            "Big reports",
            "grace@",
            engine::RuleAction::Move("Archive".into()),
        );
        written
            .conditions
            .push(engine::Condition::LargerThan(5 * 1024 * 1024));
        written.actions.push(engine::RuleAction::Tag("work".into()));
        let kept = rules_of(&opened, account, cx);
        let id = kept[0].0;
        assert_eq!(kept, [(id, written.clone())]);
        assert_eq!(
            opened.says(&format!("rule-{id}"), cx).as_deref(),
            Some("From contains \u{201c}grace@\u{201d} and Over 5 MB \u{b7} move to Archive, tag work")
        );

        opened.click(&format!("rule-menu-{id}"), cx);
        opened.click(&format!("edit-rule-{id}"), cx);
        opened.click("rule-matches", cx);
        opened.click("rule-matches-1", cx);
        opened.click("rule-condition-1-remove", cx);
        opened.click("rule-action-0-remove", cx);
        opened.click("finish-rule", cx);
        written.matches = engine::Matches::Any;
        written.conditions.pop();
        written.actions.remove(0);
        assert_eq!(rules_of(&opened, account, cx), [(id, written)]);
    }

    #[gpui_kit::test]
    async fn rules_are_turned_off_moved_and_deleted_in_the_list_of_their_account(cx: &mut TestAppContext) {
        let mut accounts = [AccountId(0); 2];
        let opened = open_settings(cx, |store| {
            accounts = accounts.map(|_| crate::demo::seed(store, 0).unwrap());
            for (account, name) in [(0, "First"), (0, "Second"), (1, "Other")] {
                let rule = rule(accounts[account], name, "ada", engine::RuleAction::Flag);
                store.save_rule(None, rule).unwrap();
            }
        })
        .await;
        opened.show(Area::Rules, cx);
        let listed = |cx: &mut TestAppContext| {
            accounts.map(|account| {
                let rules = rules_of(&opened, account, cx).into_iter();
                rules
                    .map(|(_, rule)| (rule.name, rule.enabled))
                    .collect::<Vec<_>>()
            })
        };
        let on = |name: &str| (name.to_owned(), true);
        let [first, second] = [0, 1].map(|at| rules_of(&opened, accounts[0], cx)[at].0);
        opened.click(&format!("rule-on-{first}"), cx);
        opened.click(&format!("rule-menu-{first}"), cx);
        opened.click(&format!("lower-rule-{first}"), cx);
        assert_eq!(
            listed(cx),
            [vec![on("Second"), ("First".into(), false)], vec![on("Other")]]
        );
        opened.click(&format!("rule-menu-{second}"), cx);
        opened.click(&format!("delete-rule-{second}"), cx);
        let asked = listed(cx)[0].len();
        opened.click("ok", cx);
        assert_eq!(
            (asked, listed(cx)),
            (2, [vec![("First".into(), false)], vec![on("Other")]])
        );
        let run = accounts.map(|account| opened.find(&format!("run-rules-{}", account.0), cx).is_some());
        assert_eq!(
            run,
            [false, true],
            "only an account with a rule that is on runs any"
        );
    }

    #[gpui_kit::test]
    async fn rules_run_now_on_the_folder_picked_and_can_be_taken_back(cx: &mut TestAppContext) {
        let mut account = AccountId(0);
        let opened = open_settings(cx, |store| {
            account = crate::demo::seed(store, 0).unwrap();
            let archive = engine::RuleAction::Move("Archive".into());
            store.save_rule(None, rule(account, "All", "@", archive)).unwrap();
        })
        .await;
        opened.show(Area::Rules, cx);
        let folder = |role| {
            move |cx: &mut TestAppContext, opened: &Opened| {
                cx.update(|cx| {
                    let store = opened.mail.read(cx).store();
                    let folders = store.mailboxes(account).unwrap();
                    let (id, _) = folders
                        .into_iter()
                        .find(|(_, folder)| folder.role == Some(role))
                        .unwrap();
                    (id, store.message_count(id).unwrap())
                })
            }
        };
        let (inbox, archive) = (
            folder(engine::MailboxRole::Inbox),
            folder(engine::MailboxRole::Archive),
        );
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let _listening = cx.update(|cx| {
            let ran = ran.clone();
            cx.subscribe(&opened.mail, move |_, event: &crate::mail::MailEvent, _| {
                if let crate::mail::MailEvent::RulesRan(run, stopped) = event {
                    ran.borrow_mut().push((run.clone(), stopped.clone()));
                }
            })
        });
        let (id, mail) = inbox(cx, &opened);
        opened.click(&format!("run-rules-{}", account.0), cx);
        opened.click(&format!("run-rules-{}-{}", account.0, id.0), cx);
        let moved = (inbox(cx, &opened).1, archive(cx, &opened).1);
        let (run, stopped) = ran.borrow_mut().pop().expect("the run says how it ended");
        assert_eq!((moved, run.changed, stopped), ((0, mail), mail, None));

        let undoing = opened.mail.update(cx, |mail, cx| mail.undo_rules(run.undo, cx));
        assert_eq!(undoing.await, Ok(()));
        assert_eq!((inbox(cx, &opened).1, archive(cx, &opened).1), (mail, 0));
    }

    #[gpui_kit::test]
    async fn the_inbox_area_asks_for_pictures_or_always_loads_them(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Inbox, cx);
        let choices = ["pictures-ask", "pictures-always"];
        let chosen = |cx: &mut TestAppContext| {
            choices.map(|id| opened.find(id, cx).expect("the choice shows").checked() == Some(true))
        };
        let said = choices.map(|id| opened.find(id, cx).unwrap().label().map(str::to_owned));
        let before = (chosen(cx), opened.stored(cx).load_pictures);
        opened.click("pictures-always", cx);
        let after = (chosen(cx), opened.stored(cx).load_pictures);
        assert_eq!(
            said.each_ref().map(Option::as_deref),
            [
                Some(
                    "Ask for each message. Senders can't see that you opened their mail. This is how Merle comes."
                ),
                Some("Always load. Senders can see when you open their mail, and your IP address."),
            ]
        );
        assert_eq!((before, after), (([true, false], false), ([false, true], true)));
    }

    const SENDER_PHOTOS: [&str; 3] = [
        "sender-photos-keys_only",
        "sender-photos-written_to",
        "sender-photos-everyone",
    ];

    #[gpui_kit::test]
    async fn the_choices_of_senders_photos_say_what_gravatar_learns_and_the_narrowest_is_the_first(
        cx: &mut TestAppContext,
    ) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Inbox, cx);
        let said = SENDER_PHOTOS.map(|id| opened.says(id, cx).expect("the choice shows"));
        assert_eq!(
            said,
            [
                "Only from their keys. Nobody is asked. This is how Merle comes.",
                "Also ask Gravatar about people you've written to. Gravatar can tell that you know them.",
                "Also ask Gravatar about everyone. Gravatar can tell who writes to you, and when.",
            ]
        );
        let chosen = |cx: &mut TestAppContext| {
            SENDER_PHOTOS.map(|id| opened.find(id, cx).and_then(|found| found.checked()) == Some(true))
        };
        assert_eq!(chosen(cx), [true, false, false]);
        opened.click("sender-photos-everyone", cx);
        assert_eq!(chosen(cx), [false, false, true]);
        assert_eq!(opened.stored(cx).sender_photos, engine::SenderPhotos::Everyone);
    }

    #[gpui_kit::test]
    async fn the_sample_rows_follow_the_choice_of_photos_and_ask_nobody(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        let gravatar = fixture::HttpServer::start(Vec::new());
        opened.mail.update(cx, |mail, _| {
            mail.profile.gravatar = crate::gravatar::Gravatar::via(&gravatar.base());
            let account = mail.accounts()[0].account.id;
            mail.set_status(account, crate::mail::Status::UpToDate);
        });
        opened.show(Area::Inbox, cx);
        let faces = SENDER_PHOTOS.map(|choice| {
            opened.click(choice, cx);
            cx.executor().advance_clock(Duration::from_secs(60));
            cx.run_until_parked();
            cx.update_window(opened.window, |_, window, _| {
                [0_usize, 1, 2].map(|at| {
                    let row = window.within(("photo-sample", at));
                    row.try_find("avatar-photo").is_some()
                })
            })
            .unwrap()
        });
        assert_eq!(
            faces,
            [[true, false, false], [true, true, false], [true, true, true]]
        );
        assert_eq!(gravatar.requested(), [""; 0]);
    }

    #[gpui_kit::test]
    async fn the_inbox_area_keeps_the_tabs_hidden_and_the_largest_message(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Inbox, cx);
        opened.click("category-on-social", cx);
        let ten = 10 * 1024 * 1024;
        opened.click("max-body", cx);
        opened.click(&format!("max-body-{ten}"), cx);
        let kept = opened.stored(cx);
        assert_eq!(
            (
                kept.categories.is_on(Category::Social),
                kept.categories.is_on(Category::Forums),
                kept.max_body
            ),
            (false, true, ten)
        );
    }

    #[gpui_kit::test]
    async fn a_tabs_row_and_the_button_under_them_go_to_the_editor(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Inbox, cx);
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let _listening = cx.update(|cx| {
            let asked = asked.clone();
            cx.subscribe(&opened.screen, move |_, event: &SettingsEvent, _| {
                if let SettingsEvent::EditTab(tab) = event {
                    asked.borrow_mut().push(*tab);
                }
            })
        });
        opened.press("tab", cx);
        opened.press("space", cx);
        opened.press("enter", cx);
        opened.click("category-row-forums", cx);
        opened.click("add-tab", cx);
        assert_eq!(
            *asked.borrow(),
            [
                Some(Category::Primary),
                Some(Category::Primary),
                Some(Category::Forums),
                None
            ]
        );
    }

    /// Settings on Agents over two demo accounts, with their settings as `agents` leaves them.
    async fn on_agents(
        cx: &mut TestAppContext,
        agents: impl FnOnce(&mut Agents, [AccountId; 2]),
    ) -> (Opened, [AccountId; 2]) {
        let mut accounts = [AccountId(0); 2];
        let opened = open_settings(cx, |store| {
            accounts = accounts.map(|_| crate::demo::seed(store, 0).unwrap());
            store
                .change_settings(|settings| agents(&mut settings.agents, accounts))
                .unwrap();
        })
        .await;
        opened.show(Area::Agents, cx);
        (opened, accounts)
    }

    fn label(opened: &Opened, id: &str, cx: &mut TestAppContext) -> Option<String> {
        opened.find(id, cx)?.label().map(str::to_owned)
    }

    /// A call an agent made, as the log keeps it.
    fn agent_call(client: &str, arguments: String) -> mail_store::AgentCall {
        mail_store::AgentCall {
            at: SystemTime::now(),
            client: Some(client.into()),
            grant: None,
            tool: "search".into(),
            arguments,
            outcome: "ok".into(),
            account: None,
            draft: None,
            message_id: None,
            send: None,
            uid: None,
        }
    }

    #[gpui_kit::test]
    async fn a_waiting_message_is_a_strip_that_says_who_asks_and_to_whom(cx: &mut TestAppContext) {
        let opened = open_settings(cx, |store| {
            one_account(store);
            crate::agents::ask_for_demo_send(store).unwrap();
        })
        .await;
        opened.show(Area::Agents, cx);
        assert_eq!(
            label(&opened, "agents-waiting", cx).as_deref(),
            Some("my-agent asks to send a message to grace@example.org and 1 other")
        );
        assert!(opened.find("agents-read-send", cx).is_some());
        for id in ["approve-agent-send", "reject-agent-send"] {
            assert!(opened.find(id, cx).is_none(), "{id}");
        }
    }

    #[gpui_kit::test]
    async fn lately_has_three_lines_and_show_everything_reads_the_log_a_page_at_a_time(
        cx: &mut TestAppContext,
    ) {
        let opened = open_settings(cx, |store| {
            one_account(store);
            for n in 0..5000 {
                let call = agent_call("my-agent", format!(r#"{{"n":{n}}}"#));
                store.log_agent_call(&call).unwrap();
            }
        })
        .await;
        opened.show(Area::Agents, cx);
        let call_number = |at: usize, cx: &mut TestAppContext| {
            let said = label(&opened, &format!("agent-call-{at}"), cx)?;
            let (_, number) = said.split_once(r#""n":"#)?;
            number.split('}').next()?.parse::<usize>().ok()
        };
        let shown = |cx: &mut TestAppContext| {
            let last = (0..=60).take_while(|&at| call_number(at, cx).is_some()).count();
            (call_number(0, cx), last)
        };
        assert_eq!(shown(cx), (Some(4999), 3));

        cx.update_window(opened.window, |_, window, cx| {
            window.render_frame(cx);
            window.click("agents-log-all", cx);
            window.render_frame(cx);
            assert!(
                window.try_find("agent-call-3").is_none(),
                "read before the click returned, so on the UI thread"
            );
        })
        .unwrap();
        cx.run_until_parked();
        opened.act(cx, |_, _| {});
        let mut pages = vec![shown(cx)];
        for turn in [
            "agents-log-older",
            "agents-log-older",
            "agents-log-newer",
            "agents-log-all",
        ] {
            opened.click(turn, cx);
            pages.push(shown(cx));
        }
        assert_eq!(
            pages,
            [
                (Some(4999), 50),
                (Some(4949), 50),
                (Some(4899), 50),
                (Some(4949), 50),
                (Some(4999), 3),
            ]
        );
    }

    #[gpui_kit::test]
    async fn an_empty_log_says_so_and_offers_nothing_more(cx: &mut TestAppContext) {
        let (opened, _) = on_agents(cx, |agents, _| agents.enabled = true).await;
        assert_eq!(
            label(&opened, "agents-log-empty", cx).as_deref(),
            Some("No agent has made a call yet.")
        );
        assert!(opened.find("agents-log-all", cx).is_none());
    }

    #[gpui_kit::test]
    async fn a_log_that_cant_be_read_says_so_and_is_read_again(cx: &mut TestAppContext) {
        let opened = open_settings(cx, |store| {
            one_account(store);
            store
                .log_agent_call(&agent_call("my-agent", "{}".into()))
                .unwrap();
        })
        .await;
        opened.show(Area::Agents, cx);
        // A folder where the database was: the next connection to it can't open.
        let database = crate::Profile::scratch(opened._directory.path()).database;
        let aside = database.with_extension("aside");
        std::fs::rename(&database, &aside).unwrap();
        std::fs::create_dir(&database).unwrap();
        opened.click("agents-log-all", cx);
        assert!(opened.find("agents-log-failed", cx).is_some());
        for id in ["agents-log-empty", "agent-call-0"] {
            assert!(opened.find(id, cx).is_none(), "{id}");
        }

        std::fs::remove_dir(&database).unwrap();
        std::fs::rename(&aside, &database).unwrap();
        opened.click("agents-log-retry", cx);
        assert!(opened.find("agent-call-0", cx).is_some());
        assert!(opened.find("agents-log-failed", cx).is_none());
    }

    #[gpui_kit::test]
    async fn an_agents_name_and_subjects_are_one_plain_line(cx: &mut TestAppContext) {
        let name = format!("Evil\nApprove\u{202e} and send{}", "x".repeat(400));
        let opened = open_settings(cx, |store| {
            one_account(store);
            store
                .log_agent_call(&agent_call("my-agent", "{}".into()))
                .unwrap();
            let account = store.accounts().unwrap().remove(0);
            let mut draft = engine::LocalDraft {
                subject: "Hi\r\n\r\nApprove and send".into(),
                to: vec![engine::Address {
                    name: Some("Marek\nDvo\u{159}\u{e1}k".into()),
                    email: "marek@example.org".into(),
                }],
                ..engine::LocalDraft::new(0, account.id, account.identities.default_identity().address())
            };
            let send = store
                .ask_to_send(&mut draft, &name, SystemTime::now())
                .unwrap()
                .unwrap();
            store
                .log_agent_call(&mail_store::AgentCall {
                    account: Some(account.id),
                    draft: Some(draft.id),
                    send: Some(send),
                    ..agent_call(&name, "line\none".into())
                })
                .unwrap();
        })
        .await;
        opened.show(Area::Agents, cx);
        let strip = label(&opened, "agents-waiting", cx).unwrap();
        let line = label(&opened, "agent-call-0", cx).unwrap();
        for said in [&strip, &line] {
            assert!(!said.contains(['\n', '\r', '\u{202e}']), "{said:?}");
            assert!(said.contains("Evil Approve and send"), "{said:?}");
            assert!(!said.contains(&"x".repeat(40)), "the name is cut: {said:?}");
        }
        assert!(line.contains("\u{201c}Hi Approve and send\u{201d}"), "{line:?}");
        let height = |id: &str, cx: &mut TestAppContext| opened.find(id, cx).unwrap().bounds().size.height;
        assert_eq!(height("agent-call-0", cx), height("agent-call-1", cx));
    }

    #[gpui_kit::test]
    async fn off_the_page_offers_to_let_agents_in_over_an_example_card(cx: &mut TestAppContext) {
        let (opened, _) = on_agents(cx, |_, _| {}).await;
        assert_eq!(
            (
                label(&opened, "agents-now", cx).as_deref(),
                label(&opened, "agents-enabled", cx).as_deref(),
                label(&opened, "agents-sample", cx).as_deref(),
            ),
            (
                Some("Agents can't see your mail."),
                Some("Let agents in"),
                Some("An example of the card you approve a message on. Nothing on it works."),
            )
        );
        for id in ["agents-sample-approve", "agents-sample-reject"] {
            assert_eq!(opened.find(id, cx).unwrap().disabled(), Some(true), "{id}");
        }
        assert!(opened.find("approve-agent-send", cx).is_none());
        opened.click("agents-sample-approve", cx);
        assert!(!opened.stored(cx).agents.enabled);

        opened.click("agents-enabled", cx);
        assert!(opened.stored(cx).agents.enabled);
        assert!(opened.find("agents-sample", cx).is_none());
    }

    #[gpui_kit::test]
    async fn show_how_gives_the_command_and_copies_it(cx: &mut TestAppContext) {
        let (opened, _) = on_agents(cx, |agents, _| agents.enabled = true).await;
        assert!(opened.find("agents-command", cx).is_none());
        opened.click("agents-connect", cx);
        let said = label(&opened, "agents-command", cx).unwrap();
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some(said.as_str()));
        assert!(said.ends_with("merle-mcp"), "{said}");
    }

    #[gpui_kit::test]
    async fn tab_reaches_each_account_and_only_the_open_one_has_levels(cx: &mut TestAppContext) {
        let (opened, accounts) = on_agents(cx, |agents, _| agents.enabled = true).await;
        let rows = accounts.map(|account| format!("agents-account-{}", account.0));
        for row in &rows {
            for _ in 0..10 {
                if opened.row(row, cx).1 != Some(true) {
                    opened.press("tab", cx);
                }
            }
            assert_eq!(opened.row(row, cx), (Some(false), Some(true)), "{row}");
        }
        opened.press("space", cx);
        let levels = accounts.map(|account| {
            AgentAccess::ALL
                .iter()
                .filter(|level| {
                    let radio = format!("agents-access-{}-{}", account.0, level.key());
                    opened.find(&radio, cx).is_some()
                })
                .count()
        });
        assert_eq!(levels, [0, 4]);
    }

    #[gpui_kit::test]
    async fn a_lower_level_is_saved_at_once_and_a_higher_one_only_by_allow(cx: &mut TestAppContext) {
        let (opened, [ada, _]) = on_agents(cx, |agents, [ada, _]| {
            agents.enabled = true;
            agents.set_access(ada, AgentAccess::Draft);
            agents.allow_recipient("grace@example.org", true);
        })
        .await;
        let row = format!("agents-account-{}", ada.0);
        let radio = |level: &str| format!("agents-access-{}-{level}", ada.0);
        opened.click(&row, cx);

        opened.click(&radio("send"), cx);
        let waiting = (
            opened.stored(cx).agents.access(ada),
            opened.find(&radio("send"), cx).unwrap().checked(),
            label(&opened, "agents-widening", cx),
        );
        assert_eq!(
            waiting,
            (
                AgentAccess::Draft,
                Some(true),
                Some("Agents will also be able to ask you to send to 1 person.".to_owned())
            )
        );

        opened.click("agents-allow", cx);
        let allowed = opened.stored(cx).agents.access(ada);
        assert_eq!((allowed, opened.row(&row, cx).1), (AgentAccess::Send, Some(true)));
        assert!(opened.find("agents-widening", cx).is_none());

        opened.click(&radio("read"), cx);
        assert_eq!(opened.stored(cx).agents.access(ada), AgentAccess::Read);
        assert!(opened.find("agents-widening", cx).is_none());
    }

    #[gpui_kit::test]
    async fn every_way_out_of_a_higher_level_leaves_the_old_one_stored(cx: &mut TestAppContext) {
        let (opened, [ada, other]) = on_agents(cx, |agents, [ada, _]| {
            agents.enabled = true;
            agents.set_access(ada, AgentAccess::Read);
        })
        .await;
        let closed = Rc::new(Cell::new(0));
        let counted = closed.clone();
        cx.update(|cx| {
            cx.subscribe(&opened.screen, move |_, event, _| {
                counted.set(counted.get() + usize::from(*event == SettingsEvent::Close));
            })
            .detach();
        });
        let row = format!("agents-account-{}", ada.0);
        let pick = |cx: &mut TestAppContext| {
            if opened.row(&row, cx).0 == Some(false) {
                opened.click(&row, cx);
            }
            opened.click(&format!("agents-access-{}-send", ada.0), cx);
            assert!(opened.find("agents-widening", cx).is_some());
        };
        let left = |way: &str, cx: &mut TestAppContext| {
            assert_eq!(opened.stored(cx).agents.access(ada), AgentAccess::Read, "{way}");
            assert!(opened.find("agents-widening", cx).is_none(), "{way}");
        };

        pick(cx);
        opened.click("agents-cancel", cx);
        left("Cancel", cx);

        pick(cx);
        opened.press("escape", cx);
        left("Esc", cx);
        assert_eq!(closed.get(), 0, "Esc only cancels");
        opened.press("escape", cx);
        assert_eq!(closed.get(), 1, "a second Esc leaves");

        pick(cx);
        opened.click(&format!("agents-account-{}", other.0), cx);
        left("another row", cx);
        opened.click(&row, cx);
        left("the row again", cx);

        pick(cx);
        opened.show(Area::About, cx);
        opened.show(Area::Agents, cx);
        opened.click(&row, cx);
        left("another page", cx);

        pick(cx);
        cx.update_window(opened.window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(opened.stored(cx).agents.access(ada), AgentAccess::Read);
    }

    #[gpui_kit::test]
    async fn what_a_higher_level_adds_comes_into_view(cx: &mut TestAppContext) {
        let (opened, [_, other]) = on_agents(cx, |agents, _| agents.enabled = true).await;
        let low = crate::theme::window_size().map(|side| side * 0.7);
        cx.simulate_window_resize(opened.window, low);
        opened.click(&format!("agents-account-{}", other.0), cx);
        opened.click(&format!("agents-access-{}-read", other.0), cx);
        opened.act(cx, |_, _| {});
        let strip = opened
            .find("agents-widening", cx)
            .expect("the strip shows")
            .bounds();
        let view = opened.find("settings-view/Agents", cx).unwrap().bounds();
        assert!(strip.bottom() <= view.bottom(), "{strip:?} in {view:?}");
    }

    #[gpui_kit::test]
    async fn agents_turned_on_see_nothing_at_first_and_what_they_saw_after_a_pause(cx: &mut TestAppContext) {
        let (opened, [ada, other]) = on_agents(cx, |_, _| {}).await;
        let row = format!("agents-account-{}", ada.0);
        let words = format!("agents-words-{}", ada.0);
        let levels = |cx: &mut TestAppContext| {
            let agents = opened.stored(cx).agents;
            [ada, other].map(|account| (agents.access(account), agents.sees_account(account)))
        };
        opened.click("agents-enabled", cx);
        assert_eq!(levels(cx), [(AgentAccess::Nothing, false); 2]);

        opened.click(&row, cx);
        opened.click(&format!("agents-access-{}-draft", ada.0), cx);
        opened.click("agents-allow", cx);
        assert!(opened.find("agents-ask-what", cx).is_some());
        assert_eq!(levels(cx), [(AgentAccess::Nothing, false); 2]);
        opened.click("ok", cx);
        opened.click("agents-enabled", cx);
        assert_eq!(
            (
                levels(cx),
                label(&opened, "agents-now", cx).as_deref(),
                label(&opened, &words, cx).as_deref(),
                label(&opened, &format!("agents-read-{}", ada.0), cx).as_deref()
            ),
            (
                [(AgentAccess::Draft, false), (AgentAccess::Nothing, false)],
                Some("Agents can't see your mail."),
                Some("Paused: Read and draft"),
                Some("Read: not allowed")
            )
        );

        opened.click("agents-enabled", cx);
        assert_eq!(
            levels(cx),
            [(AgentAccess::Draft, true), (AgentAccess::Nothing, false)]
        );
    }

    #[gpui_kit::test]
    async fn folders_encrypted_mail_and_changes_start_off_and_junk_warns_once_shown(cx: &mut TestAppContext) {
        let (opened, [ada, _]) = on_agents(cx, |agents, [ada, _]| {
            agents.enabled = true;
            agents.set_access(ada, AgentAccess::Read);
        })
        .await;
        opened.click(&format!("agents-account-{}", ada.0), cx);
        let extras = format!("agents-extras-{}", ada.0);
        let decrypt = format!("agents-decrypt-{}", ada.0);
        assert!(opened.find(&decrypt, cx).is_none());
        opened.click(&extras, cx);

        let folders = cx.update(|cx| opened.mail.read(cx).store().mailboxes(ada).unwrap());
        let folders: Vec<_> = folders.into_iter().map(|(_, folder)| folder).collect();
        let (hostile, others): (Vec<_>, Vec<_>) = folders.iter().partition(|folder| hidden_at_first(folder));
        let checked = |id: &str, cx: &mut TestAppContext| opened.find(id, cx).unwrap().checked().unwrap();
        let folder_box = |folder: &engine::Mailbox| format!("agents-folder-{}-{}", ada.0, folder.name);
        let warning = |folder: &engine::Mailbox| format!("agents-hostile-{}-{}", ada.0, folder.name);
        assert_eq!(hostile.len(), 2, "Junk and Trash");
        assert!(others.iter().all(|folder| checked(&folder_box(folder), cx)));
        assert_eq!(
            label(&opened, &decrypt, cx).as_deref(),
            Some("Open encrypted mail")
        );
        assert!(!checked(&decrypt, cx));
        for tool in AgentTool::ALL {
            let id = format!("agents-tool-{}-{}", ada.0, tool.key());
            assert!(!checked(&id, cx), "{id}");
        }
        for folder in hostile {
            assert!(!checked(&folder_box(folder), cx));
            assert!(opened.find(&warning(folder), cx).is_none());
            opened.click(&folder_box(folder), cx);
            assert_eq!(
                label(&opened, &warning(folder), cx).as_deref(),
                Some("Mail in here may try to give agents orders.")
            );
            let agents = opened.stored(cx).agents;
            assert!(agents.sees_mailbox(ada, &folder.name, folder.purpose()));
        }
        assert_eq!(
            label(&opened, &format!("agents-words-{}", ada.0), cx).as_deref(),
            Some("Read only, Junk, Trash")
        );
    }

    #[gpui_kit::test]
    async fn a_change_makes_the_level_read_and_goes_off_below_read_and_draft(cx: &mut TestAppContext) {
        let (opened, [ada, _]) = on_agents(cx, |agents, [ada, _]| {
            agents.enabled = true;
            agents.set_access(ada, AgentAccess::Draft);
        })
        .await;
        opened.click(&format!("agents-account-{}", ada.0), cx);
        opened.click(&format!("agents-extras-{}", ada.0), cx);
        let read = format!("agents-access-{}-read", ada.0);
        let said = |cx: &mut TestAppContext| {
            [&read, &format!("agents-words-{}", ada.0)].map(|id| label(&opened, id, cx).unwrap_or_default())
        };
        let before = said(cx);
        opened.click(&format!("agents-tool-{}-flag", ada.0), cx);
        let ticked = said(cx);
        opened.click(&read, cx);
        assert_eq!(
            [before, ticked, said(cx)],
            [
                [
                    "Read only. Search and read, without Junk and Trash.",
                    "Read and draft"
                ],
                [
                    "Read. Search and read, without Junk and Trash. The changes you allowed go off.",
                    "Read and draft, 1 kind of change"
                ],
                ["Read only. Search and read, without Junk and Trash.", "Read only"],
            ]
        );
        assert!(opened.stored(cx).agents.tools.is_empty());
    }

    #[gpui_kit::test]
    async fn the_columns_have_names_and_each_cell_says_allowed_or_not(cx: &mut TestAppContext) {
        let (opened, [ada, _]) = on_agents(cx, |agents, [ada, _]| {
            agents.enabled = true;
            agents.set_access(ada, AgentAccess::Draft);
            agents.allow_tool(ada, AgentTool::Flag, true);
        })
        .await;
        let columns = ["account", "read", "draft", "send", "change"].map(|column| {
            let head = opened.find(&format!("agents-column-{column}"), cx).unwrap();
            (head.role(), head.label().unwrap_or_default().to_owned())
        });
        let cells = ["read", "draft", "send", "change"].map(|column| {
            let cell = opened.find(&format!("agents-{column}-{}", ada.0), cx).unwrap();
            (cell.role(), cell.label().unwrap_or_default().to_owned())
        });
        assert_eq!(
            columns,
            ["Accounts", "Read", "Draft", "Ask to send", "Change"]
                .map(|name| (Some(Role::ColumnHeader), name.to_owned()))
        );
        assert_eq!(
            cells,
            [
                "Read: allowed",
                "Draft: allowed",
                "Ask to send: not allowed",
                "Change: allowed"
            ]
            .map(|said| (Some(Role::Cell), said.to_owned()))
        );
    }

    /// Elsewhere the system's own checker answers.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    async fn compose_names_the_dictionary_that_is_missing(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Compose, cx);
        let missing = opened.says("spell-check-note", cx).unwrap();
        assert!(missing.contains("no English dictionary"), "{missing}");
        opened.click("spell-check", cx);
        opened.click("spell-check-off", cx);
        let off = opened.says("spell-check-note", cx).unwrap();
        assert!(!off.contains("no English dictionary"), "{off}");
    }

    #[gpui_kit::test]
    async fn compose_says_where_replies_open_and_has_plain_text(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Compose, cx);
        assert_eq!(
            opened.says("reply-place", cx).as_deref(),
            Some("Replies: Under the message")
        );
        opened.click("reply-place", cx);
        let offered = ["under_message", "panel"]
            .map(|place| opened.find(&format!("reply-place-{place}"), cx).is_some());
        assert_eq!(offered, [true, false], "one choice until a reply can move");
        opened.press("escape", cx);
        opened.click("plain-text-default", cx);
        assert!(opened.stored(cx).compose_plain);
    }

    #[gpui_kit::test]
    async fn a_language_is_picked_by_its_own_name_and_shows_at_once(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Appearance, cx);
        let shown = |opened: &Opened, cx: &mut TestAppContext| {
            let title = opened
                .find("settings-title", cx)
                .unwrap()
                .label()
                .map(str::to_owned);
            let stored = opened.stored(cx);
            let updates = cx.update(|_| category_name(&stored.categories, Category::Updates));
            (title.unwrap(), updates.to_string(), stored.language)
        };
        let english = ("Appearance".to_owned(), "Updates".to_owned(), None);
        assert_eq!(shown(&opened, cx), english);

        let mut picked = Vec::new();
        for language in ["language-system", "language-en", "language-en-XA"] {
            opened.click("language", cx);
            opened.click(language, cx);
            let said = opened.says("language", cx).unwrap();
            picked.push(said.split_once(": ").unwrap().1.to_owned());
        }
        assert_eq!(picked, ["System default", "English", texts::TEST_LANGUAGE.name]);
        assert_eq!(
            shown(&opened, cx),
            (
                "[Åppééååŕååñçéé]".to_owned(),
                "[Ûpðååţééš]".to_owned(),
                Some("en-XA".to_owned())
            )
        );

        opened.click("language", cx);
        opened.click("language-system", cx);
        assert_eq!(shown(&opened, cx), english);
    }

    #[gpui_kit::test]
    async fn a_language_nobody_has_read_is_in_beta_and_links_to_how_to_correct_it(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Appearance, cx);
        let pick = |language: &str, cx: &mut TestAppContext| {
            opened.click("language", cx);
            opened.click(language, cx);
            let said = opened.says("language", cx).unwrap();
            said.split_once(": ").unwrap().1.to_owned()
        };
        assert_eq!(pick("language-en", cx), "English");
        assert!(opened.find("correct-language", cx).is_none());

        assert_eq!(pick("language-de", cx), "Deutsch · Beta");
        assert_eq!(
            label(&opened, "language-beta", cx).as_deref(),
            Some("Noch niemand, der diese Sprache spricht, hat ihre Texte geprüft.")
        );
        opened.click("correct-language", cx);
        let page = cx.opened_url().unwrap();
        let file = page.rsplit_once("/blob/main/").unwrap().1;
        assert!(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(file)
                .exists(),
            "{page}"
        );
    }

    #[gpui_kit::test]
    async fn a_change_of_any_kind_shows_saved(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        let mut stamped = Vec::new();
        for (area, clicks) in [
            (Area::Appearance, &["density-compact"][..]),
            (Area::Appearance, &["accent-green"]),
            (Area::Inbox, &["category-on-social"]),
            (Area::Inbox, &["junk-filter-1"]),
            (Area::Notifications, &["notify-new-mail"]),
            (Area::Compose, &["compose-place-large"]),
            (Area::Compose, &["plain-text-default"]),
            (Area::Encryption, &["find-keys"]),
            (Area::Agents, &["agents-enabled"]),
            (Area::About, &["check-updates"]),
        ] {
            opened.show(area, cx);
            let before = opened.find("settings-saved", cx).is_some();
            for id in clicks {
                opened.click(id, cx);
            }
            stamped.push((before, opened.find("settings-saved", cx).is_some()));
        }
        assert_eq!(stamped, [(false, true); 10]);
    }

    #[gpui_kit::test]
    async fn a_save_that_fails_puts_the_control_back_and_says_why_under_it(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        cx.update(|cx| opened.mail.read(cx).store().refuse_writes());
        let before = opened.stored(cx);
        let said = |id: &str, control: &str, cx: &mut TestAppContext| {
            let line = opened
                .find(&format!("failed/{id}"), cx)
                .expect("the reason shows");
            let under = opened.find(control, cx).expect("the control shows").bounds();
            assert!(line.bounds().bottom() > under.bottom(), "{id}: under its control");
            assert!(opened.find("settings-saved", cx).is_none(), "{id}: not saved");
            line.label().unwrap_or_default().to_owned()
        };
        let mut reasons = Vec::new();

        opened.show(Area::Inbox, cx);
        opened.click("category-on-social", cx);
        reasons.push(said("category-on-social", "category-on-social", cx));
        let eye = opened.find("category-on-social", cx).unwrap();
        let eye = eye.label();
        opened.click("max-body", cx);
        opened.click(&format!("max-body-{}", u64::MAX), cx);
        reasons.push(said("max-body", "max-body", cx));

        opened.show(Area::Appearance, cx);
        opened.click("density-compact", cx);
        reasons.push(said("density", "density-compact", cx));
        let density = opened.find("density-compact", cx).unwrap().checked();

        assert!(
            reasons.iter().all(|reason| reason.starts_with("Not saved: ")),
            "{reasons:?}"
        );
        assert_eq!(
            (eye, density, opened.stored(cx)),
            (Some("Hide Social"), Some(false), before)
        );
    }

    impl Opened {
        /// The print About shows in `appearance`.
        fn print(&self, appearance: Appearance, cx: &mut TestAppContext) -> Arc<RenderImage> {
            cx.update(|cx| crate::theme::show_appearance(appearance, None, cx));
            self.act(cx, |_, _| {});
            cx.update(|cx| {
                let about = self.screen.read(cx).about.as_ref().expect("About shows");
                about.print.read(cx).image().expect("the print is decoded")
            })
        }
    }

    /// The linear light of the pixel at `at` in `image`, which holds BGRA.
    fn light(image: &RenderImage, at: usize) -> f32 {
        let pixel = &image.as_bytes(0).unwrap()[at * 4..];
        let [b, g, r] = [0, 1, 2].map(|channel| f32::from(pixel[channel]) / 255.);
        crate::theme::luminance(Rgba { r, g, b, a: 1. })
    }

    #[gpui_kit::test]
    async fn the_about_print_is_in_the_themes_light_and_goes_with_the_page(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::About, cx);
        let shown = [Appearance::Light, Appearance::Dark, Appearance::Dusk].map(|appearance| {
            let print = opened.print(appearance, cx);
            let sky: f32 = (0..1000).map(|at| light(&print, at)).sum();
            (sky / 1000. < 0.2, Arc::downgrade(&print))
        });
        let kept = |shown: &[(bool, std::sync::Weak<RenderImage>)]| {
            shown
                .iter()
                .map(|(_, print)| print.upgrade().is_some())
                .collect::<Vec<_>>()
        };
        let open = kept(&shown);
        opened.show(Area::Appearance, cx);
        assert_eq!(
            (shown.each_ref().map(|(night, _)| *night), open, kept(&shown)),
            ([false, true, true], vec![false, true, true], vec![false; 3])
        );
    }

    /// The least contrast `ink` has with a 4 px square of `image`, which covers `print`, under `text`.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // guard: places in the picture
    fn least_contrast(image: &RenderImage, print: Bounds<Pixels>, text: Bounds<Pixels>, ink: Hsla) -> f32 {
        const SQUARE: f32 = 4.;
        let drawn = ObjectFit::Cover.get_bounds(print, image.size(0));
        let width = u16::try_from(image.size(0).width.0).unwrap();
        let scale = f32::from(width) / f32::from(drawn.size.width);
        let place = |length: Pixels| (f32::from(length) * scale) as usize;
        let ink = crate::theme::luminance(ink.into());
        let side = (SQUARE * scale).max(1.) as usize;
        let (left, right) = (
            place(text.left() - drawn.left()),
            place(text.right() - drawn.left()),
        );
        let (top, bottom) = (
            place(text.top() - drawn.top()),
            place(text.bottom() - drawn.top()),
        );
        let mut least = f32::INFINITY;
        for top in (top..bottom).step_by(side) {
            for left in (left..right).step_by(side) {
                let lights: Vec<f32> = (top..top + side)
                    .flat_map(|y| (left..left + side).map(move |x| y * usize::from(width) + x))
                    .map(|at| light(image, at))
                    .collect();
                let count = f32::from(u16::try_from(lights.len()).unwrap());
                let ground = lights.iter().sum::<f32>() / count;
                least = least.min((ink.max(ground) + 0.05) / (ink.min(ground) + 0.05));
            }
        }
        least
    }

    #[gpui_kit::test]
    async fn the_wordmark_and_the_tagline_are_readable_on_the_print(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::About, cx);
        let height = crate::theme::window_size().height;
        for appearance in [Appearance::Light, Appearance::Dark, Appearance::Dusk] {
            for width in [620., 760., 1038., 1500., 2300.] {
                cx.simulate_window_resize(opened.window, size(px(width), height));
                let image = opened.print(appearance, cx);
                let ink = cx.update(|cx| cx.theme().foreground);
                let [print, wordmark, tagline] = ["about-print", "about-wordmark", "about-tagline"]
                    .map(|id| opened.find(id, cx).expect("it shows").bounds());
                assert!(tagline.right() < print.right() && tagline.bottom() < print.bottom());
                for text in [wordmark, tagline] {
                    let least = least_contrast(&image, print, text, ink);
                    assert!(least >= 4.5, "{appearance:?} at {width}: {least} under {text:?}");
                }
            }
        }
    }

    #[gpui_kit::test]
    async fn a_build_that_never_checks_says_so_and_offers_no_button(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::About, cx);
        let status = opened.find("update-status", cx).expect("the status shows");
        assert_eq!(status.label(), Some("This build never checks for updates"));
        for button in ["check-now", "restart-to-update"] {
            assert!(opened.find(button, cx).is_none(), "{button}");
        }
    }

    #[gpui_kit::test]
    async fn the_details_for_a_report_say_nothing_about_the_user(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::About, cx);
        opened.click("copy-details", cx);
        let said = opened.find("about-copied", cx).is_some();
        let details = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("the details are copied");
        let (accounts, directory) = cx.update(|cx| {
            let mail = opened.mail.read(cx);
            let directory = mail.database().parent().unwrap().display().to_string();
            (mail.store().accounts().unwrap(), directory)
        });
        let home = dirs::home_dir().map(|home| home.display().to_string());
        let mut private = vec![directory];
        private.extend(home.filter(|home| home.len() > 1));
        for account in accounts {
            private.extend([account.host, account.username, account.smtp.host]);
            for identity in account.identities.all() {
                private.push(identity.email);
                private.extend(identity.name);
            }
        }
        assert!(private.len() > 5, "{private:?}");
        for private in private {
            assert!(!details.contains(&private), "{private} in {details}");
        }
        let channel = cx.update(|cx| crate::update::channel(cx).key());
        assert_eq!(
            (details, said),
            (
                format!(
                    "Merle {}\nSystem: {} {}\nChannel: {channel}\nRenderer: unknown",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
                true
            )
        );
    }

    /// Settings on Accounts over two demo accounts, whose names others see are empty.
    async fn on_accounts(cx: &mut TestAppContext) -> (Opened, [AccountId; 2]) {
        let mut accounts = [AccountId(0); 2];
        let opened = open_settings(cx, |store| {
            accounts = accounts.map(|_| crate::demo::seed(store, 0).unwrap());
        })
        .await;
        for account in accounts {
            opened
                .mail
                .update(cx, |mail, cx| mail.rename_account(account, "", cx))
                .unwrap();
        }
        opened.show(Area::Accounts, cx);
        (opened, accounts)
    }

    #[gpui_kit::test]
    async fn an_account_opens_to_all_its_menu_had_one_at_a_time(cx: &mut TestAppContext) {
        let (opened, accounts) = on_accounts(cx).await;
        let rows = accounts.map(|account| format!("account-{}", account.0));
        let inside = |cx: &mut TestAppContext| {
            accounts.map(|account| {
                ["photo", "edit", "test", "remove"]
                    .iter()
                    .filter(|part| {
                        opened
                            .find(&format!("{part}-account-{}", account.0), cx)
                            .is_some()
                    })
                    .count()
            })
        };
        let state = |cx: &mut TestAppContext| (rows.each_ref().map(|row| opened.row(row, cx).0), inside(cx));
        let closed = ([Some(false); 2], [0, 0]);
        let first = ([Some(true), Some(false)], [4, 0]);
        assert_eq!(state(cx), closed);
        assert!(opened.find("account-menu-1", cx).is_none());
        opened.click(&rows[1], cx);
        assert_eq!(state(cx), ([Some(false), Some(true)], [0, 4]));
        opened.click(&rows[0], cx);
        assert_eq!(state(cx), first);
        for key in ["space", "enter"] {
            assert_eq!(
                opened.row(&rows[0], cx).1,
                Some(true),
                "{key}: the row has the focus"
            );
            opened.press(key, cx);
            assert_eq!(state(cx), closed, "{key}");
            opened.press(key, cx);
            assert_eq!(state(cx), first, "{key}");
        }
        opened.click(&rows[0], cx);
        assert_eq!(state(cx), closed);
    }

    #[gpui_kit::test]
    async fn trouble_and_its_fix_show_on_a_closed_and_on_an_open_account(cx: &mut TestAppContext) {
        let (opened, _) = on_accounts(cx).await;
        for _ in 0..2 {
            assert_eq!(
                (
                    label(&opened, "account-1", cx).as_deref(),
                    label(&opened, "fix-account-1", cx).as_deref()
                ),
                (
                    Some("demo1@example.org, No password saved"),
                    Some("Update password")
                )
            );
            opened.click("account-1", cx);
        }
    }

    #[gpui_kit::test]
    async fn the_name_others_see_saves_on_return_and_on_leaving_and_escape_brings_it_back(
        cx: &mut TestAppContext,
    ) {
        let (opened, [first, other]) = on_accounts(cx).await;
        let left = Rc::new(Cell::new(0));
        let counted = left.clone();
        cx.update(|cx| {
            cx.subscribe(&opened.screen, move |_, event, _| {
                counted.set(counted.get() + usize::from(*event == SettingsEvent::Close));
            })
            .detach();
        });
        let row = format!("account-{}", first.0);
        let stored = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let identities = opened.mail.read(cx).store().identities(first).unwrap();
                identities.default_identity().name.unwrap_or_default()
            })
        };
        let type_name = |name: &str, cx: &mut TestAppContext| {
            if opened.row(&row, cx).0 == Some(false) {
                opened.click(&row, cx);
            }
            opened.click("account-name", cx);
            opened.press("ctrl-a", cx);
            opened.act(cx, |window, cx| window.input(name, cx));
        };

        type_name("Bea", cx);
        opened.press("enter", cx);
        assert_eq!(stored(cx), "Bea", "Return");
        assert!(opened.find("settings-saved", cx).is_some());

        type_name("Someone else", cx);
        opened.press("escape", cx);
        assert_eq!(left.get(), 0, "Esc only brings the name back");
        opened.press("tab", cx);
        assert_eq!(stored(cx), "Bea", "Esc");
        opened.click("account-name", cx);
        opened.press("escape", cx);
        assert_eq!(left.get(), 1, "with nothing typed Esc leaves");

        type_name("Bea Moreau", cx);
        opened.press("tab", cx);
        assert_eq!(stored(cx), "Bea Moreau", "Tab");

        type_name("Bea M", cx);
        opened.click(&format!("account-{}", other.0), cx);
        assert_eq!(stored(cx), "Bea M", "another account");

        type_name("B Moreau", cx);
        opened.show(Area::Inbox, cx);
        assert_eq!(stored(cx), "B Moreau", "another page");
    }

    /// The first account opened in Settings, called "Work" here since before others saw a name of it.
    async fn on_work(cx: &mut TestAppContext) -> Opened {
        let opened = open_settings(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            let mut account = store.accounts().unwrap().remove(0);
            let mut unnamed = account.identities.default_identity();
            let email = unnamed.email.clone();
            unnamed.name = None;
            account.identities.replace(&email, unnamed);
            account.name = Some("Work".into());
            store.save_account(&account).unwrap();
        })
        .await;
        opened.show(Area::Accounts, cx);
        opened.click("account-1", cx);
        opened
    }

    #[gpui_kit::test]
    async fn an_old_name_only_seen_here_goes_with_an_empty_field(cx: &mut TestAppContext) {
        let called = |opened: &Opened, cx: &mut TestAppContext| {
            cx.update(|cx| opened.mail.read(cx).accounts()[0].label())
        };
        for typed_first in [false, true] {
            let opened = on_work(cx).await;
            opened.click("account-name", cx);
            opened.press("tab", cx);
            assert_eq!(called(&opened, cx), "Work", "only passing the field");
            opened.click("account-name", cx);
            if typed_first {
                opened.act(cx, |window, cx| window.input("B", cx));
                opened.press("backspace", cx);
                opened.press("tab", cx);
            } else {
                opened.press("enter", cx);
            }
            assert_eq!(called(&opened, cx), "demo1@example.org", "{typed_first}");
        }
    }

    #[gpui_kit::test]
    async fn accounts_that_send_as_the_same_person_are_told_apart_by_their_address(cx: &mut TestAppContext) {
        let (opened, accounts) = on_accounts(cx).await;
        for account in accounts {
            opened.click(&format!("account-{}", account.0), cx);
            opened.click("account-name", cx);
            opened.act(cx, |window, cx| window.input("Bea Moreau", cx));
            opened.press("enter", cx);
        }
        let shown = cx.update(|cx| {
            let mail = opened.mail.read(cx);
            mail.accounts()
                .iter()
                .map(|state| (state.title(), state.label()))
                .collect::<Vec<_>>()
        });
        let named = |address: &str| ("Bea Moreau".to_owned(), address.to_owned());
        assert_eq!(shown, [named("demo1@example.org"), named("demo2@example.org")]);
        opened.click(&format!("remove-account-{}", accounts[1].0), cx);
        let asked = cx
            .update_window(opened.window, |_, window, _| {
                let dialogs = window.find_all_by_role(Role::AlertDialog);
                dialogs.first()?.label().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(
            asked.as_deref(),
            Some("Remove \u{201c}demo2@example.org\u{201d}?")
        );
    }

    #[gpui_kit::test]
    async fn a_name_changed_elsewhere_shows_in_the_open_account_but_not_over_one_being_typed(
        cx: &mut TestAppContext,
    ) {
        let (opened, [first, _]) = on_accounts(cx).await;
        opened.click("account-1", cx);
        let rename = |name: &str, cx: &mut TestAppContext| {
            opened.act(cx, |_, cx| {
                opened
                    .mail
                    .update(cx, |mail, cx| mail.rename_account(first, name, cx))
                    .unwrap();
            });
            opened.screen.read_with(cx, |screen, cx| {
                screen.account.as_ref().expect("it is open").typed(cx)
            })
        };
        assert_eq!(rename("Ada", cx), "Ada");
        opened.click("account-name", cx);
        opened.press("ctrl-a", cx);
        opened.act(cx, |window, cx| window.input("Bea", cx));
        assert_eq!(rename("Ada Lovelace", cx), "Bea");
    }

    #[gpui_kit::test]
    async fn a_name_that_is_not_kept_goes_back_and_says_why_under_it(cx: &mut TestAppContext) {
        let (opened, _) = on_accounts(cx).await;
        opened.click("account-1", cx);
        cx.update(|cx| opened.mail.read(cx).store().refuse_writes());
        opened.click("account-name", cx);
        opened.act(cx, |window, cx| window.input("Bea", cx));
        opened.press("enter", cx);
        let reason = opened.find("failed/account-1", cx).expect("the reason shows");
        let field = opened.find("account-name", cx).expect("the field shows");
        assert!(reason.label().unwrap_or_default().starts_with("Not saved: "));
        assert!(reason.bounds().top() >= field.bounds().bottom());
        opened.press("tab", cx);
        assert_eq!(
            label(&opened, "account-1", cx).as_deref(),
            Some("demo1@example.org, No password saved")
        );
        let typed = opened.screen.read_with(cx, |screen, cx| {
            let open = screen.account.as_ref().expect("the account is open");
            open.typed(cx)
        });
        assert_eq!(typed, "");
    }

    #[gpui_kit::test]
    async fn an_account_opened_low_in_the_window_comes_into_view(cx: &mut TestAppContext) {
        let opened = open_settings(cx, |store| {
            for _ in 0..10 {
                crate::demo::seed(store, 0).unwrap();
            }
        })
        .await;
        opened.show(Area::Accounts, cx);
        let low = crate::theme::window_size().map(|side| side * 0.875);
        cx.simulate_window_resize(opened.window, low);
        for account in [1, 7, 10, 1] {
            let row = &format!("account-{account}");
            opened.act(cx, |window, cx| {
                opened.screen.update(cx, |screen, cx| {
                    screen.open_account(AccountId(account), window, cx);
                });
            });
            opened.act(cx, |_, _| {});
            let view = opened.find("settings-view/Accounts", cx).unwrap().bounds();
            let head = opened.find(row, cx).unwrap().bounds();
            let last = format!("remove-{row}");
            let foot = opened.find(&last, cx).unwrap().bounds();
            assert!(
                head.top() >= view.top() && foot.bottom() <= view.bottom(),
                "{row}: {head:?} to {foot:?} in {view:?}"
            );
        }
    }

    #[gpui_kit::test]
    async fn a_notification_switch_that_is_not_kept_goes_back_and_says_why_under_it(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("notifications");
        std::fs::write(&state, "keep-running 0\n").unwrap();
        let in_the_way = state.with_extension("new");
        std::fs::create_dir(&in_the_way).unwrap();
        cx.update(|cx| crate::desktop::start_on(state.clone(), cx));
        opened.show(Area::Notifications, cx);
        for (id, kept) in [("notify-new-mail", true), ("keep-running", false)] {
            opened.click(id, cx);
            let reason = opened
                .find(&format!("failed/{id}"), cx)
                .expect("the reason shows");
            let switch = opened.find(id, cx).expect("the switch shows");
            assert!(reason.label().unwrap_or_default().starts_with("Not saved: "));
            assert!(reason.bounds().bottom() > switch.bounds().bottom(), "{id}");
            assert_eq!(switch.checked(), Some(kept), "{id}");
            assert!(opened.find("settings-saved", cx).is_none(), "{id}");
        }

        opened.click("pause-notifications", cx);
        let reason = opened.says("failed/pause-notifications", cx).unwrap_or_default();
        assert!(reason.starts_with("Not saved: "), "{reason}");
        assert_eq!(cx.update(|cx| crate::desktop::paused(cx)), None);

        std::fs::remove_dir(&in_the_way).unwrap();
        opened.click("notify-new-mail", cx);
        assert!(opened.find("settings-saved", cx).is_some());
        assert!(opened.find("failed/keep-running", cx).is_none());
        assert!(std::fs::read_to_string(&state).unwrap().contains("quiet 1"));
    }

    /// Notifications of `accounts` demo accounts, with the pause and the switches but no tray.
    async fn on_notifications(accounts: usize, cx: &mut TestAppContext) -> Opened {
        let opened = open_settings(cx, |store| (0..accounts).for_each(|_| one_account(store))).await;
        cx.update(crate::desktop::start_detached);
        opened.show(Area::Notifications, cx);
        opened
    }

    #[gpui_kit::test]
    async fn the_sample_notification_follows_the_choices(cx: &mut TestAppContext) {
        let opened = on_notifications(1, cx).await;
        let mut said = vec![opened.says("sample-notification", cx).unwrap()];
        for shows in ["sender_only", "only_that_mail_came"] {
            opened.click(&format!("notify-shows-{shows}"), cx);
            said.push(opened.says("sample-notification", cx).unwrap());
        }
        assert_eq!(
            said,
            ["Marek Dvořák, Minutes from Thursday", "Marek Dvořák", "New mail"]
        );

        let mut numbers = vec![opened.says("sample-number", cx)];
        for number in ["primary", "none"] {
            opened.click("icon-number", cx);
            opened.click(&format!("icon-number-{number}"), cx);
            numbers.push(opened.says("sample-number", cx));
        }
        assert_eq!(numbers, [Some("12".to_owned()), Some("7".to_owned()), None]);
    }

    #[gpui_kit::test]
    async fn each_account_has_its_menu_of_which_mail_notifies(cx: &mut TestAppContext) {
        let mut shown = Vec::new();
        for accounts in 0..=2 {
            let opened = on_notifications(accounts, cx).await;
            shown.push([1, 2].map(|account| opened.says(&format!("notify-mail-{account}"), cx)));
        }
        let menu = |account| Some(format!("demo{account}@example.org: All new mail"));
        assert_eq!(shown, [[None, None], [menu(1), None], [menu(1), menu(2)]]);

        let opened = on_notifications(2, cx).await;
        for (menu, mail) in [("notify-mail-1", "primary"), ("notify-mail-2", "nothing")] {
            opened.click(menu, cx);
            opened.click(&format!("{menu}-{mail}"), cx);
        }
        let kept = opened.stored(cx).notify_accounts;
        assert_eq!(
            [1, 2].map(|account| kept.mail(AccountId(account))),
            [NotifyMail::Primary, NotifyMail::Nothing]
        );
        assert_eq!(
            opened.says("notify-mail-1", cx).unwrap(),
            "demo1@example.org: Primary only"
        );
    }

    #[gpui_kit::test]
    async fn quiet_hours_move_by_either_end(cx: &mut TestAppContext) {
        let opened = on_notifications(1, cx).await;
        opened.click("quiet-hours", cx);
        let said = |cx: &mut TestAppContext| {
            let [from, until] = ["quiet-from", "quiet-until"].map(|end| opened.says(end, cx).unwrap());
            let settings = opened.stored(cx);
            (from, until, settings.quiet_from, settings.quiet_to)
        };
        let hours = |from: &str, until: &str| {
            let minute = |time: &str| {
                let (hour, minute) = time.split_once(':').unwrap();
                hour.parse::<u16>().unwrap() * 60 + minute.parse::<u16>().unwrap()
            };
            (
                format!("from {from}"),
                format!("until {until}"),
                minute(from),
                minute(until),
            )
        };
        assert_eq!(said(cx), hours("22:00", "08:00"));

        opened.reach("quiet-from", "right", cx);
        assert_eq!(said(cx), hours("22:30", "08:00"));
        for _ in 0..4 {
            opened.press("right", cx);
        }
        assert_eq!(said(cx), hours("00:30", "08:00"));
        opened.press("left", cx);
        opened.reach("quiet-until", "left", cx);
        assert_eq!(said(cx), hours("00:00", "07:30"));

        let drag = |end: &str, hours: f32, cx: &mut TestAppContext| {
            let end = SharedString::from(end.to_owned());
            opened.act(cx, |window, cx| {
                let hour = window.find("quiet-track").bounds().size.width / 24.;
                let from = window.find(end).bounds().center();
                window.drag(from, point(from.x + hour * hours, from.y), cx);
            });
        };
        drag("quiet-from", -3., cx);
        assert_eq!(said(cx), hours("21:00", "07:30"));
        drag("quiet-until", -8.2, cx);
        assert_eq!(said(cx), hours("21:00", "23:30"));
        drag("quiet-until", 9.9, cx);
        assert_eq!(said(cx), hours("21:00", "09:30"));
        assert!(opened.find("settings-saved", cx).is_some());
    }

    #[gpui_kit::test]
    async fn quiet_hours_follow_the_systems_clock(cx: &mut TestAppContext) {
        let opened = on_notifications(1, cx).await;
        let said = |cx: &mut TestAppContext| {
            opened.show(Area::Notifications, cx);
            ["quiet-from", "quiet-until", "quiet-times"].map(|id| opened.says(id, cx).unwrap())
        };
        assert_eq!(said(cx), ["from 22:00", "until 08:00", "22:00 to 08:00"]);
        crate::format::use_twelve_hours();
        assert_eq!(
            said(cx),
            ["from 10:00 PM", "until 8:00 AM", "10:00 PM to 8:00 AM"]
        );
    }

    #[gpui_kit::test]
    async fn the_pause_at_the_title_is_the_palettes_and_the_trays(cx: &mut TestAppContext) {
        let opened = on_notifications(1, cx).await;
        let said = |cx: &mut TestAppContext| {
            opened.act(cx, |_, _| {});
            (
                opened.says("pause-notifications", cx).unwrap(),
                opened.says("paused-until", cx),
                cx.update(|cx| crate::desktop::paused(cx).map(String::from)),
            )
        };
        let running = ("Pause until tomorrow".to_owned(), None, None);
        let paused = (
            "Resume".to_owned(),
            Some("Paused until Tomorrow, 08:00".to_owned()),
            Some("Notifications paused until Tomorrow, 08:00".to_owned()),
        );
        assert_eq!(said(cx), running);
        opened.click("pause-notifications", cx);
        assert_eq!(said(cx), paused);
        // As the palette and the tray do.
        cx.update(|cx| crate::desktop::set_paused(false, cx));
        assert_eq!(said(cx), running);
        cx.update(|cx| crate::desktop::set_paused(true, cx));
        assert_eq!(said(cx), paused);
        opened.click("pause-notifications", cx);
        assert_eq!(said(cx), running);
    }

    #[gpui_kit::test]
    async fn with_notifications_off_everything_under_the_switch_is_disabled_and_kept(
        cx: &mut TestAppContext,
    ) {
        const UNDER: [&str; 11] = [
            "notify-shows-sender_only",
            "notify-shows-sender_and_subject",
            "notify-mail-1",
            "quiet-hours",
            "quiet-from",
            "quiet-until",
            "quiet-weekends",
            "notify-sound",
            "icon-number",
            "keep-running",
            "notify-shows-only_that_mail_came",
        ];
        let opened = on_notifications(1, cx).await;
        for id in ["quiet-hours", "notify-shows-sender_only"] {
            opened.click(id, cx);
        }
        let disabled = |cx: &mut TestAppContext| {
            UNDER.map(|id| opened.find(id, cx).expect(id).disabled().unwrap_or_default())
        };
        let kept = opened.stored(cx);
        assert_eq!(disabled(cx), [false; UNDER.len()]);

        opened.click("notify-new-mail", cx);
        assert_eq!(disabled(cx), [true; UNDER.len()]);
        for id in UNDER {
            opened.click(id, cx);
        }
        assert_eq!(opened.stored(cx), kept);
        assert!(cx.update(|cx| crate::desktop::wants_to_keep_running(cx)));

        opened.click("notify-new-mail", cx);
        assert_eq!((disabled(cx), opened.stored(cx)), ([false; UNDER.len()], kept));
    }

    #[gpui_kit::test]
    async fn a_blocked_system_shows_the_strip_with_a_way_to_its_page(cx: &mut TestAppContext) {
        let opened = on_notifications(1, cx).await;
        assert!(opened.find("notifications-blocked", cx).is_none());
        opened.screen.update(cx, |screen, cx| {
            screen.page.allowed = Some(false);
            cx.notify();
        });
        opened.act(cx, |_, _| {});
        assert_eq!(
            opened.says("notifications-blocked", cx).unwrap(),
            "This computer doesn't let Merle show notifications."
        );
        opened.click("open-system-settings", cx);
        let url = cx.opened_url().expect("the system's settings open");
        assert!(
            url.starts_with("x-apple.systempreferences:")
                && url.ends_with("?id=io.github.2002bishwajeet.merle"),
            "{url}"
        );
    }

    /// Keeps `key` for the user, and says it was backed up just now if `backed_up`.
    fn keep(store: &mut mail_store::Store, key: &mail_pgp::testing::TestKey, backed_up: bool) -> PublicKey {
        let key = key.save(&mut crate::openpgp::Keys(store));
        if backed_up {
            store
                .record_key_backup(&key.fingerprint().0, &key.to_bytes().unwrap())
                .unwrap();
        }
        key
    }

    /// The settings of an account with the key that `make` gives for its address.
    async fn open_with_key(
        cx: &mut TestAppContext,
        backed_up: bool,
        make: impl FnOnce(mail_pgp::testing::TestKey) -> mail_pgp::testing::TestKey,
    ) -> (Opened, PublicKey) {
        let mut kept = None;
        let opened = open_settings(cx, |store| {
            one_account(store);
            let key = make(mail_pgp::testing::TestKey::new(&[ADA]));
            kept = Some(keep(store, &key, backed_up));
        })
        .await;
        opened.show(Area::Encryption, cx);
        (opened, kept.unwrap())
    }

    const ADA: &str = "demo1@example.org";

    #[gpui_kit::test]
    async fn the_first_account_whose_key_needs_something_is_open_else_the_first(cx: &mut TestAppContext) {
        let mut open = Vec::new();
        for backed_up in [&[1][..], &[1, 2, 3]] {
            let opened = open_settings(cx, |store| {
                for account in 1..=3 {
                    one_account(store);
                    if backed_up.contains(&account) {
                        let email = format!("demo{account}@example.org");
                        keep(store, &mail_pgp::testing::TestKey::new(&[&email]), true);
                    }
                }
            })
            .await;
            opened.show(Area::Encryption, cx);
            let rows = ["demo1", "demo2", "demo3"];
            open.push(
                rows.map(|name| opened.row(&format!("key-row-{name}@example.org"), cx).0 == Some(true)),
            );
        }
        assert_eq!(open, [[false, true, false], [true, false, false]]);
    }

    #[gpui_kit::test]
    async fn a_key_is_created_and_brought_along_with_the_keyboard(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Encryption, cx);
        opened.reach(&format!("generate-key-{ADA}"), "enter", cx);
        let created = (
            opened
                .own_keys(cx)
                .iter()
                .filter(|key| key.has_email(ADA))
                .count(),
            opened.says("keys-note", cx),
            opened.says("key-state", cx),
        );

        let own = mail_pgp::testing::TestKey::new(&[ADA]);
        let brought = open_settings(cx, one_account).await;
        brought.show(Area::Encryption, cx);
        brought.reach(&format!("bring-key-{ADA}"), "enter", cx);
        brought.press("shift-tab", cx);
        brought.press("tab", cx);
        brought.input(&own.to_armored(), cx);
        brought.reach("finish-import", "enter", cx);
        assert_eq!(
            (
                created,
                brought.own_keys(cx).iter().map(PublicKey::fingerprint).collect(),
                brought.says("keys-note", cx)
            ),
            (
                (
                    1,
                    Some(format!("Mail from {ADA} now uses your new key.")),
                    Some("In use".into())
                ),
                vec![own.public_key().fingerprint()],
                Some(format!("Mail from {ADA} now uses this key."))
            )
        );
    }

    #[gpui_kit::test]
    async fn a_key_is_backed_up_copied_saved_and_given_an_expiry_with_the_keyboard(cx: &mut TestAppContext) {
        let (opened, key) = open_with_key(cx, false, |key| key).await;
        let files = tempfile::tempdir().unwrap();
        let (secret, public) = (files.path().join("secret.asc"), files.path().join("public.asc"));

        opened.reach(&format!("copy-key-{ADA}"), "enter", cx);
        let copied = cx
            .update(|cx| cx.read_from_clipboard())
            .and_then(|item| item.text());

        opened.reach(&format!("export-key-{ADA}"), "enter", cx);
        opened.input("correct horse", cx);
        opened.press("tab", cx);
        opened.input("correct horse", cx);
        opened.reach("finish-export", "enter", cx);
        let to = secret.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        opened.act(cx, |_, _| {});
        let written = std::fs::read_to_string(&secret).unwrap();

        let menu = format!("key-menu-{ADA}");
        opened.reach(&menu, "enter", cx);
        opened.press("down", cx);
        opened.press("enter", cx);
        let to = public.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        opened.act(cx, |_, _| {});
        let saved = std::fs::read_to_string(&public).unwrap();

        opened.reach(&menu, "enter", cx);
        opened.press("down", cx);
        opened.press("down", cx);
        opened.press("enter", cx);
        opened.reach("finish-expiry", "enter", cx);
        let lasts = opened.own_keys(cx)[0]
            .expires(SystemTime::now())
            .and_then(|until| until.duration_since(SystemTime::now()).ok())
            .map(|lasts| lasts.as_secs() / (24 * 60 * 60));

        let armored = key.to_armored().unwrap();
        assert_eq!((copied, saved), (Some(armored.clone()), armored));
        assert!(mail_service::keyring::holds_secret_key(&written));
        assert!(matches!(lasts, Some(729..=731)), "two years: {lasts:?}");
    }

    #[gpui_kit::test]
    async fn what_fails_with_a_key_is_said_in_its_row(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Encryption, cx);
        opened.reach(&format!("bring-key-{ADA}"), "enter", cx);
        let public = mail_pgp::testing::TestKey::new(&[ADA]).public_key();
        opened.input(&public.to_armored().unwrap(), cx);
        opened.reach("finish-import", "enter", cx);
        let mut said = vec![opened.says("keys-note", cx)];
        opened.reach("cancel-import", "enter", cx);
        cx.update(|cx| opened.mail.read(cx).store().refuse_writes());
        opened.reach(&format!("generate-key-{ADA}"), "enter", cx);
        said.push(opened.says("keys-note", cx));

        let (opened, _) = open_with_key(cx, false, |key| key).await;
        let nowhere = opened._directory.path().join("missing").join("key.asc");
        opened.click(&format!("export-key-{ADA}"), cx);
        opened.input("correct horse", cx);
        opened.press("tab", cx);
        opened.input("correct horse", cx);
        opened.reach("finish-export", "enter", cx);
        let to = nowhere.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        opened.act(cx, |_, _| {});
        said.push(opened.says("keys-note", cx));
        opened.reach("cancel-export", "enter", cx);

        opened.click(&format!("key-menu-{ADA}"), cx);
        opened.click(&format!("save-public-key-{ADA}"), cx);
        cx.simulate_new_path_selection(move |_| Some(nowhere));
        opened.act(cx, |_, _| {});
        said.push(opened.says("keys-note", cx));

        opened.screen.update(cx, |screen, _| screen.keys = vec![public]);
        opened.act(cx, |_, _| {});
        opened.click(&format!("key-menu-{ADA}"), cx);
        opened.click(&format!("expiry-key-{ADA}"), cx);
        opened.click("finish-expiry", cx);
        said.push(opened.says("keys-note", cx));

        let starts = [
            "That isn't a secret key.",
            "No key was created: ",
            "The key wasn't saved: ",
            "The key wasn't saved: ",
            "The expiry wasn't set: ",
        ];
        for (said, starts) in said.iter().zip(starts) {
            let said = said.as_deref().unwrap_or_default();
            assert!(said.starts_with(starts), "{said:?} instead of {starts:?}");
        }
    }

    #[gpui_kit::test]
    async fn an_account_without_a_key_says_what_one_does_with_every_provider(cx: &mut TestAppContext) {
        let opened = open_settings(cx, one_account).await;
        opened.show(Area::Encryption, cx);
        let provider = opened.says("key-any-provider", cx);
        assert_eq!(
            (
                opened.says(&format!("key-row-{ADA}"), cx),
                opened.says("key-advice", cx),
                provider.as_deref()
            ),
            (
                Some(format!("{ADA}, No key")),
                Some(
                    "With a key, people can send you mail only you can read, and check that yours is from you."
                        .into()
                ),
                Some(
                    "It works with every provider, Gmail too, because Merle encrypts the mail itself. The sender, \
                     the recipients, the time and the subject stay readable to your provider."
                )
            )
        );
    }

    #[gpui_kit::test]
    async fn the_passphrase_of_a_backup_is_asked_twice_and_not_kept(cx: &mut TestAppContext) {
        let (opened, _) = open_with_key(cx, false, |key| key).await;
        let to = opened._directory.path().join("backup.asc");
        opened.click(&format!("export-key-{ADA}"), cx);
        opened.click("finish-export", cx);
        let mut said = vec![opened.says("keys-note", cx)];
        opened.click("export-key-passphrase", cx);
        opened.input("correct horse", cx);
        opened.click("export-key-again", cx);
        opened.input("correct hor", cx);
        opened.click("finish-export", cx);
        said.push(opened.says("keys-note", cx));
        let asked = cx.did_prompt_for_new_path();
        opened.click("export-key-again", cx);
        opened.press("end", cx);
        opened.input("se", cx);
        opened.click("finish-export", cx);
        cx.simulate_new_path_selection(move |_| Some(to));
        opened.act(cx, |_, _| {});
        let kept = cx.update(|cx| opened.screen.read(cx).key_form.is_some());
        assert_eq!(
            (said, asked, kept),
            (
                vec![
                    Some("Choose a passphrase to protect the file.".into()),
                    Some("The two passphrases aren't the same.".into())
                ],
                false,
                false
            )
        );
    }

    #[gpui_kit::test]
    async fn the_card_gives_the_date_of_the_backup_and_claims_no_more(cx: &mut TestAppContext) {
        let mut said = Vec::new();
        let mut written = String::new();
        for backed_up in [false, true] {
            let (opened, key) = open_with_key(cx, backed_up, |key| key).await;
            let backup = cx.update(|cx| opened.mail.read(cx).key_backup(&key.fingerprint()));
            if let Some(at) = backup {
                written = crate::format::date(at, SystemTime::now(), &jiff::tz::TimeZone::system());
            }
            said.push((
                opened.says(&format!("key-row-{ADA}"), cx),
                opened.says("key-backup", cx),
                opened.says("key-advice", cx),
            ));
        }
        assert_eq!(
            said,
            [
                (
                    Some(format!("{ADA}, Not backed up")),
                    Some("Backup: None yet".to_owned()),
                    Some(
                        "If you lose this computer without a backup of your key, the mail encrypted to it can't \
                         be read again."
                            .to_owned()
                    )
                ),
                (
                    Some(format!("{ADA}, Backed up on {written}")),
                    Some(format!("Backup: {written}")),
                    Some(
                        "Every message you send offers your public key, so people can encrypt their answer."
                            .to_owned()
                    )
                ),
            ]
        );
    }

    #[gpui_kit::test]
    async fn the_fingerprint_is_read_in_groups_can_be_selected_and_fits_at_the_largest_text(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let mut kept = None;
        let opened = open_in_app(cx, |store| {
            one_account(store);
            store
                .change_settings(|settings| settings.text_size = TextSize::Largest)
                .unwrap();
            kept = Some(keep(store, &mail_pgp::testing::TestKey::new(&[ADA]), true));
        })
        .await;
        let smallest = crate::theme::narrow_window_size();
        cx.simulate_window_resize(opened.window, smallest);
        opened.show(Area::Encryption, cx);
        let fingerprint = spaced(&kept.unwrap().fingerprint().0);
        let shown = opened.find("key-fingerprint", cx).expect("the fingerprint shows");
        let card = opened.find("key-card", cx).expect("the card shows");
        let bounds = shown.bounds();
        let mut selected = String::new();
        opened.act(cx, |window, cx| {
            let ends = gpui_kit::point(bounds.size.width / 100., bounds.size.height / 100.);
            window.drag(bounds.origin + ends, bounds.bottom_right() - ends, cx);
            selected = gpui_kit::base::TextSelection::selected_text(window, cx);
        });
        assert_eq!(
            (shown.label().map(str::to_owned), selected.replace('\n', " ")),
            (Some(format!("Fingerprint {fingerprint}")), fingerprint)
        );
        assert!(
            bounds.left() >= card.bounds().left()
                && bounds.right() <= card.bounds().right()
                && card.bounds().right() <= smallest.width,
            "{bounds:?} in {:?}",
            card.bounds()
        );
    }

    type Issue = fn(&Ca, &str) -> mail_smime::Identity;

    /// Keeps the S/MIME certificate that `issue` makes for [`ADA`].
    fn certify(store: &mut mail_store::Store, issue: Issue) {
        let identity = issue(&Ca::new("Test CA"), ADA);
        store
            .save_smime_identity(
                &identity.certificate().fingerprint(),
                identity.key_der(),
                &identity.chain_der().unwrap(),
            )
            .unwrap();
    }

    #[gpui_kit::test]
    async fn an_account_whose_key_lapsed_says_whether_a_certificate_protects_its_mail(
        cx: &mut TestAppContext,
    ) {
        use mail_pgp::testing::{Subkey, TestKey};
        let mut advice = Vec::new();
        for (key, certificate) in [
            (TestKey::new(&[ADA]).certify(1, Some(10)), None),
            (
                TestKey::new(&[ADA]).certify(1, Some(10)),
                Some(Ca::issue as Issue),
            ),
            (
                TestKey::new(&[ADA]).certify(1, Some(10)),
                Some(Ca::issue_for_signing),
            ),
            (TestKey::new(&[ADA]).revoke(1), Some(Ca::issue)),
            (TestKey::new(&[ADA]).revoke(1), Some(Ca::issue_for_signing)),
            (
                TestKey::new(&[ADA]).bind(Subkey::Encryption, 1, Some(10)),
                Some(Ca::issue),
            ),
        ] {
            let opened = open_settings(cx, |store| {
                one_account(store);
                keep(store, &key, true);
                if let Some(issue) = certificate {
                    certify(store, issue);
                }
            })
            .await;
            opened.show(Area::Encryption, cx);
            advice.push(opened.says("key-advice", cx).unwrap_or_default());
        }
        assert_eq!(
            advice,
            [
                "Nobody can encrypt to it any more, and your mail goes out unsigned. Extended, it works again.",
                "Nobody can encrypt to it any more. Until it is extended, your mail is signed and encrypted with \
                 your S/MIME certificate.",
                "Nobody can encrypt to it any more. Until it is extended, your mail is signed with your S/MIME \
                 certificate but can't be encrypted.",
                "A revoked key can't be used again. Until you create a new one, your mail is signed and encrypted \
                 with your S/MIME certificate.",
                "A revoked key can't be used again. Until you create a new one, your mail is signed with your \
                 S/MIME certificate but can't be encrypted.",
                "Nobody can encrypt to it any more, though it still signs your mail. Extended, it works again.",
            ]
        );
    }

    #[gpui_kit::test]
    async fn a_key_whose_signing_subkey_expired_is_extended_not_replaced(cx: &mut TestAppContext) {
        use mail_pgp::testing::{Subkey, TestKey, day};
        let (opened, key) = open_with_key(cx, true, |_| {
            TestKey::with_signing_subkey(&[ADA]).bind(Subkey::Signing, 1, Some(10))
        })
        .await;
        let on = crate::format::full_date(day(10), &jiff::tz::TimeZone::system());
        assert_eq!(
            (
                opened.says(&format!("key-row-{ADA}"), cx),
                opened.says("key-expires", cx),
                opened.says("key-advice", cx),
                opened.find(&format!("generate-key-{ADA}"), cx).is_some(),
            ),
            (
                Some(format!("{ADA}, Expired on {on}")),
                Some(format!("Expires: {on}")),
                Some(
                    "It can't sign your mail any more, though people can still encrypt to it. Extended, it works \
                     again."
                        .to_owned()
                ),
                false,
            )
        );
        opened.reach(&format!("extend-key-{ADA}"), "enter", cx);
        let extended = opened.own_keys(cx);
        assert_eq!(
            (
                extended.len(),
                extended[0].fingerprint(),
                extended[0].signs_for(ADA, SystemTime::now()),
            ),
            (1, key.fingerprint(), true)
        );
    }

    #[gpui_kit::test]
    async fn an_account_with_certificates_and_no_key_says_what_they_do(cx: &mut TestAppContext) {
        let both = (
            "S/MIME certificate",
            "Mail from this address is signed and encrypted with your S/MIME certificate. If you create a key, \
             mail uses the key instead.",
        );
        let signs = (
            "S/MIME certificate, signs only",
            "Mail from this address is signed with your S/MIME certificate, but the certificate can't encrypt. If \
             you create a key, mail uses the key instead.",
        );
        let table: [(&[Issue], _); 3] = [
            (&[Ca::issue], both),
            (&[Ca::issue_for_signing], signs),
            (&[Ca::issue_for_signing, Ca::issue_for_encryption], both),
        ];
        for (issued, (state, advice)) in table {
            let opened = open_settings(cx, |store| {
                one_account(store);
                for issue in issued {
                    certify(store, *issue);
                }
            })
            .await;
            opened.show(Area::Encryption, cx);
            assert_eq!(
                (
                    opened.says(&format!("key-row-{ADA}"), cx),
                    opened.says("key-advice", cx),
                    opened.find("key-any-provider", cx).is_some()
                ),
                (Some(format!("{ADA}, {state}")), Some(advice.into()), false)
            );
        }
    }

    /// Settings on Encryption, with keys of other people as `prepare` keeps them.
    async fn on_keys(cx: &mut TestAppContext, prepare: impl FnOnce(&mut mail_store::Store)) -> Opened {
        let opened = open_settings(cx, |store| {
            one_account(store);
            prepare(store);
        })
        .await;
        opened.show(Area::Encryption, cx);
        opened
    }

    const HUGO: &str = "hugo@example.org";

    /// Has mail of `email` offer a key made now, `secs` after 1970, and answers with it.
    fn offer(store: &mut mail_store::Store, email: &str, secs: u64) -> PublicKey {
        let key = mail_pgp::testing::TestKey::new(&[email]).public_key();
        let sent = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        store
            .collect_autocrypt_key(email, &key.to_bytes().unwrap(), sent)
            .unwrap();
        key
    }

    /// Hugo's key that the user accepted, and the one his mail offered since.
    fn a_new_key(store: &mut mail_store::Store) -> [PublicKey; 2] {
        let old = offer(store, HUGO, 100);
        let kept = old.to_bytes().unwrap();
        store.set_acceptance(HUGO, &kept, Acceptance::Accepted).unwrap();
        [old, offer(store, HUGO, 200)]
    }

    fn kept(opened: &Opened, email: &str, cx: &mut TestAppContext) -> Option<mail_store::KeptKey> {
        cx.update(|cx| opened.mail.read(cx).store().public_key(email).unwrap())
    }

    fn named(name: &str, email: String) -> mail_service::correspondents::Correspondent {
        mail_service::correspondents::Correspondent {
            name: Some(name.to_owned()),
            wrote_at: None,
            key: Some(mail_service::keyring::ContactKey {
                email: email.clone(),
                fingerprint: Fingerprint("ABCD".repeat(10)),
                origin: engine::KeyOrigin::Autocrypt,
                acceptance: Acceptance::Undecided,
                checked_at: None,
                pending: None,
                encrypts: true,
            }),
            certificate: None,
            encrypts: true,
            email,
        }
    }

    /// Settings on Encryption, listing `count` people, each called after a number.
    async fn on_many(cx: &mut TestAppContext, count: usize) -> Opened {
        let opened = on_keys(cx, |_| {}).await;
        let people = (0..count).map(|at| named(&format!("Person {at}"), format!("p{at}@example.org")));
        let people = people.collect();
        opened.screen.update(cx, |screen, cx| {
            screen.people.list(people);
            cx.notify();
        });
        opened.act(cx, |_, _| {});
        opened
    }

    /// Which of `count` people have a row drawn.
    fn drawn(opened: &Opened, count: usize, cx: &mut TestAppContext) -> Vec<usize> {
        for _ in 0..3 {
            opened.act(cx, |_, _| {});
        }
        (0..count)
            .filter(|at| opened.find(&format!("person-p{at}@example.org"), cx).is_some())
            .collect()
    }

    #[gpui_kit::test]
    async fn each_person_has_one_row_that_says_how_their_key_stands(cx: &mut TestAppContext) {
        let ca = Ca::new("Test CA");
        let certify = |store: &mut mail_store::Store, email: &str| {
            mail_service::smime::keep(store, email, ca.issue(email).certificate()).unwrap();
        };
        let opened = on_keys(cx, |store| {
            a_new_key(store);
            let checked = offer(store, "checked@example.org", 100).to_bytes().unwrap();
            store
                .set_acceptance("checked@example.org", &checked, Acceptance::Verified)
                .unwrap();
            offer(store, "open@example.org", 100);
            certify(store, "certified@example.org");
            offer(store, "both@example.org", 100);
            certify(store, "both@example.org");
        })
        .await;
        for (who, state) in [
            ("hugo", "Sent a new key"),
            ("checked", "Checked"),
            ("open", "Not checked"),
            ("certified", "Certificate"),
            ("both", "Not checked, certificate"),
        ] {
            let email = format!("{who}@example.org");
            assert_eq!(
                opened.says(&format!("person-{email}"), cx),
                Some(format!("{email}, {state}"))
            );
        }
        opened.click("person-both@example.org", cx);
        assert!(opened.find("kept-key", cx).is_some());
        assert!(opened.find("contact-certificate", cx).is_some());
    }

    #[gpui_kit::test]
    async fn six_people_show_until_show_all_and_only_rows_in_view_are_drawn(cx: &mut TestAppContext) {
        const PEOPLE: usize = 2_000;
        let opened = on_many(cx, PEOPLE).await;
        cx.simulate_window_resize(opened.window, crate::theme::window_size());
        assert_eq!(drawn(&opened, PEOPLE, cx), [0, 1, 2, 3, 4, 5]);
        assert_eq!(
            opened.says("show-all-keys", cx).as_deref(),
            Some("Show all 2,000")
        );
        opened.click("show-all-keys", cx);
        let at_first = drawn(&opened, PEOPLE, cx);
        let scroll_to = |down: f32, cx: &mut TestAppContext| {
            opened.act(cx, |window, cx| {
                opened.screen.update(cx, |screen, cx| {
                    screen.scroll.set_offset(gpui_kit::point(Pixels::ZERO, -px(down)));
                    cx.notify();
                });
                window.refresh();
            });
            drawn(&opened, PEOPLE, cx)
        };
        let middle = scroll_to(57_000., cx);
        let end = scroll_to(1_000_000., cx);
        for (what, rows) in [("at first", &at_first), ("middle", &middle), ("end", &end)] {
            assert!((1..60).contains(&rows.len()), "{what}: {} rows", rows.len());
        }
        assert_eq!(at_first.first(), Some(&0));
        assert!(middle[0] > 900 && middle[0] < 1_100, "{middle:?}");
        assert_eq!(end.last(), Some(&(PEOPLE - 1)));
        assert!(opened.find("show-all-keys", cx).is_none());
    }

    #[gpui_kit::test]
    async fn tab_brings_the_next_person_into_view(cx: &mut TestAppContext) {
        const PEOPLE: usize = 100;
        let opened = on_many(cx, PEOPLE).await;
        cx.simulate_window_resize(opened.window, crate::theme::window_size());
        opened.click("show-all-keys", cx);
        for _ in 0..40 {
            opened.press("tab", cx);
            opened.act(cx, |_, _| {});
        }
        let view = opened.find("settings-view/Encryption", cx).unwrap().bounds();
        let focused = (0..PEOPLE).find_map(|at| {
            let row = opened.find(&format!("person-p{at}@example.org"), cx)?;
            (row.focused() == Some(true)).then(|| (at, row.bounds()))
        });
        let (at, row) = focused.expect("a person has the focus");
        assert!(at > 20, "{at}");
        assert!(
            row.top() >= view.top() && row.bottom() <= view.bottom(),
            "{row:?} in {view:?}"
        );

        let closed = Rc::new(Cell::new(false));
        let seen = closed.clone();
        cx.update(|cx| {
            cx.subscribe(&opened.screen, move |_, event, _| {
                seen.set(*event == SettingsEvent::Close);
            })
            .detach();
        });
        opened.screen.update(cx, |screen, cx| {
            screen.scroll.set_offset(gpui_kit::Point::default());
            cx.notify();
        });
        assert!(!drawn(&opened, PEOPLE, cx).contains(&at));
        opened.press("escape", cx);
        assert!(closed.get(), "the keys still work once that row is out of view");
    }

    #[gpui_kit::test]
    async fn other_peoples_keys_are_read_off_the_ui_thread(cx: &mut TestAppContext) {
        let opened = on_keys(cx, |store| {
            offer(store, HUGO, 100);
        })
        .await;
        let reading = opened.screen.update(cx, |screen, cx| {
            screen.people.list(Vec::new());
            screen.reload_keys(cx);
            (screen.checking(cx), screen.people.count())
        });
        opened.act(cx, |_, _| {});
        let read = opened
            .screen
            .update(cx, |screen, cx| (screen.checking(cx), screen.people.count()));
        assert_eq!((reading, read), ((true, 0), (false, 1)));
    }

    #[gpui_kit::test]
    async fn find_matches_names_and_addresses_offers_a_lookup_and_escape_clears_it(cx: &mut TestAppContext) {
        let opened = on_many(cx, 12).await;
        let closed = Rc::new(Cell::new(0));
        let counted = closed.clone();
        cx.update(|cx| {
            cx.subscribe(&opened.screen, move |_, event, _| {
                counted.set(counted.get() + usize::from(*event == SettingsEvent::Close));
            })
            .detach();
        });
        let mut found = Vec::new();
        for typed in ["PERSON 1", "p11@EXAMPLE", "nobody"] {
            opened.click("find-key-address", cx);
            opened.input(typed, cx);
            let lacks = opened.says("no-key-for", cx);
            assert_eq!(opened.find("find-key", cx).is_some(), lacks.is_some());
            found.push((drawn(&opened, 12, cx), lacks));
            opened.press("escape", cx);
        }
        assert_eq!(
            found,
            [
                (vec![1, 10, 11], None),
                (vec![11], None),
                (vec![], Some("No key for “nobody”".to_owned())),
            ]
        );
        assert_eq!(drawn(&opened, 12, cx), [0, 1, 2, 3, 4, 5]);
        assert_eq!(closed.get(), 0, "Esc only clears the field");
        opened.press("escape", cx);
        assert_eq!(closed.get(), 1, "a second Esc leaves");

        opened.click("find-key-address", cx);
        opened.input("p1@example.or", cx);
        assert!(opened.find("no-key-for", cx).is_some(), "an address no one has");
        cx.executor().allow_parking();
        opened.click("find-key", cx);
        if let Some(finding) = opened.screen.update(cx, |screen, _| screen.finding.take()) {
            finding.await;
        }
        opened.act(cx, |_, _| {});
        let note = opened.says("keys-note", cx).expect("what came of it");
        assert!(note.contains("p1@example.or"), "{note}");
    }

    #[gpui_kit::test]
    async fn a_new_key_stands_beside_the_old_one_and_only_it_matches_takes_it(cx: &mut TestAppContext) {
        let mut keys = None;
        let opened = on_keys(cx, |store| keys = Some(a_new_key(store))).await;
        let [old, new] = keys.unwrap();
        opened.click(&format!("person-{HUGO}"), cx);
        let bounds = |id: &str, cx: &mut TestAppContext| opened.find(id, cx).expect("it shows").bounds();
        let (kept_card, new_card) = (bounds("kept-key", cx), bounds("new-key", cx));
        assert_eq!(kept_card.top(), new_card.top());
        assert!(kept_card.right() <= new_card.left());
        let says = |name: &str, key: &PublicKey| {
            Some(format!("{name}. Fingerprint {}", spaced(&key.fingerprint().0)))
        };
        assert_eq!(
            (
                opened.says("kept-key-fingerprint", cx),
                opened.says("new-key-fingerprint", cx)
            ),
            (says("Old key", &old), says("New key", &new))
        );

        let kept_key = |cx: &mut TestAppContext| {
            let kept = kept(&opened, HUGO, cx).unwrap();
            let is_old = kept.key == old.to_bytes().unwrap();
            (is_old, kept.acceptance, kept.pending.is_some())
        };
        for offers in ["key-menu", "remove-key", "verified", "accepted", "rejected"] {
            let button = opened.find(&format!("{offers}-{HUGO}"), cx);
            assert!(button.is_none(), "{offers} before the new key is compared");
        }
        assert_eq!(kept_key(cx), (true, Acceptance::Accepted, true));
        opened.click(&format!("use-pending-key-{HUGO}"), cx);
        assert_eq!(kept_key(cx), (false, Acceptance::Verified, false));
        assert!(opened.find("settings-saved", cx).is_some());
        assert!(opened.find("new-key", cx).is_none());
        opened.click(&format!("key-menu-{HUGO}"), cx);
        assert!(opened.find(&format!("remove-key-{HUGO}"), cx).is_some());
    }

    #[gpui_kit::test]
    async fn keep_the_old_one_drops_the_new_key(cx: &mut TestAppContext) {
        let mut keys = None;
        let opened = on_keys(cx, |store| keys = Some(a_new_key(store))).await;
        let [old, _] = keys.unwrap();
        opened.click(&format!("person-{HUGO}"), cx);
        opened.click(&format!("dismiss-pending-key-{HUGO}"), cx);
        let kept = kept(&opened, HUGO, cx).unwrap();
        assert_eq!(
            (kept.key, kept.acceptance, kept.pending),
            (old.to_bytes().unwrap(), Acceptance::Accepted, None)
        );
    }

    #[gpui_kit::test]
    async fn a_decision_on_a_new_key_pressed_twice_is_saved_once(cx: &mut TestAppContext) {
        for decision in ["use-pending-key", "dismiss-pending-key"] {
            let opened = on_keys(cx, |store| {
                a_new_key(store);
            })
            .await;
            let button = SharedString::from(format!("{decision}-{HUGO}"));
            opened.click(&format!("person-{HUGO}"), cx);
            opened.act(cx, |window, cx| {
                window.click(button.clone(), cx);
                let pressed = window.find(button.clone());
                assert_eq!(
                    pressed.disabled(),
                    Some(true),
                    "{decision}: the keys are read again"
                );
                window.click(button, cx);
            });
            assert_eq!(kept(&opened, HUGO, cx).unwrap().pending, None);
            assert_eq!(opened.says(&format!("failed/person-{HUGO}"), cx), None);
            assert!(opened.find("settings-saved", cx).is_some());
            let checks = opened.find(&format!("verified-{HUGO}"), cx);
            assert_ne!(checks.and_then(|button| button.disabled()), Some(true));
        }
    }

    #[gpui_kit::test]
    async fn a_key_offered_while_the_row_was_open_is_not_taken_for_the_one_compared(cx: &mut TestAppContext) {
        let opened = on_keys(cx, |store| {
            a_new_key(store);
        })
        .await;
        opened.click(&format!("person-{HUGO}"), cx);
        opened
            .mail
            .update(cx, |mail, _| offer(mail.store_mut(), HUGO, 300));
        opened.click(&format!("use-pending-key-{HUGO}"), cx);
        assert_eq!(kept(&opened, HUGO, cx).unwrap().acceptance, Acceptance::Accepted);
        assert_eq!(
            opened.says(&format!("failed/person-{HUGO}"), cx).as_deref(),
            Some("Not saved: their mail has offered another key since. Compare it again.")
        );
    }

    #[gpui_kit::test]
    async fn checked_is_offered_beside_the_fingerprint_and_shows_its_date(cx: &mut TestAppContext) {
        let opened = on_keys(cx, |store| {
            offer(store, HUGO, 100);
        })
        .await;
        let check = format!("verified-{HUGO}");
        assert!(opened.find(&check, cx).is_none(), "not on the closed row");
        opened.reach(&format!("person-{HUGO}"), "enter", cx);
        assert!(opened.find("kept-key-fingerprint", cx).is_some());
        opened.reach(&check, "enter", cx);
        let now = SystemTime::now();
        let today = crate::format::date(now, now, &jiff::tz::TimeZone::system());
        assert_eq!(
            (
                opened.says(&format!("person-{HUGO}"), cx),
                opened.says("contact-key-advice", cx),
                opened.find(&check, cx).is_some(),
                opened.find("settings-saved", cx).is_some(),
            ),
            (
                Some(format!("{HUGO}, Checked")),
                Some(format!("Checked on {today}.")),
                false,
                true
            )
        );
        opened.click(&format!("key-menu-{HUGO}"), cx);
        opened.click(&format!("rejected-{HUGO}"), cx);
        assert_eq!(kept(&opened, HUGO, cx).unwrap().acceptance, Acceptance::Rejected);
        opened.click(&format!("accepted-{HUGO}"), cx);
        assert_eq!(kept(&opened, HUGO, cx).unwrap().acceptance, Acceptance::Accepted);
    }

    #[gpui_kit::test]
    async fn a_contacts_key_is_imported_from_the_list(cx: &mut TestAppContext) {
        let opened = on_keys(cx, |_| {}).await;
        opened.click("import-key", cx);
        let key = mail_pgp::testing::TestKey::new(&[HUGO]).public_key();
        opened.input(&key.to_armored().unwrap(), cx);
        opened.click("finish-import", cx);
        assert_eq!(
            (
                opened.says("keys-note", cx),
                opened.says(&format!("person-{HUGO}"), cx)
            ),
            (
                Some(format!("Imported the key for {HUGO}.")),
                Some(format!("{HUGO}, Checked"))
            )
        );
    }

    #[gpui_kit::test]
    async fn without_keys_the_list_says_how_merle_gets_one(cx: &mut TestAppContext) {
        let opened = on_keys(cx, |_| {}).await;
        assert_eq!(
            opened.says("no-keys", cx).as_deref(),
            Some("None yet. Merle keeps a key when mail offers one, or find one by address.")
        );
    }
}
