//! Settings (#26, #263): one view per area, shown in the sheet while the sidebar lists the
//! areas. Each section is a label column beside a panel of controls (docs/DESIGN.md, "Settings").
//! Every control saves itself and says so. This file has the screen, the areas and saving; each
//! area has a file of its own, and `controls` what they share.

mod about;
mod accounts;
mod agents;
mod appearance;
mod compose;
mod contacts;
mod controls;
mod encryption;
mod identities;
mod inbox;
mod notifications;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use engine::{AccountId, Appearance, Category, Density, Settings, UpdateChannel};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window, actions, div,
    prelude::FluentBuilder as _,
};
use mail_pgp::PublicKey;
use mail_smime::Certificate;

use crate::account_trouble::Fix;
use crate::mail::Mail;
use crate::openpgp::ContactKey;
use crate::theme::{self, StyledText as _, TextRole};

pub(crate) use accounts::item;
pub(crate) use controls::{fingerprint, segment};

actions!(settings, [CloseSettings]);

pub(crate) const KEY_CONTEXT: &str = "Settings";
/// How long the "Saved" stamp stays after a control saves.
const SAVED_FOR: Duration = Duration::from_secs(2);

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
    theme::apply(settings, cx);
    cx.refresh_windows();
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    Close,
    AddAccount,
    EditAccount(AccountId),
    /// Do what ends the account's trouble.
    FixAccount(AccountId, Fix),
    AccountRemoved,
}

/// A settings area: one view each, listed in the sidebar while Settings is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Area {
    #[default]
    Accounts,
    Appearance,
    Notifications,
    Compose,
    Encryption,
    Agents,
    About,
}

impl Area {
    pub const ALL: [Self; 7] = [
        Self::Accounts,
        Self::Appearance,
        Self::Notifications,
        Self::Compose,
        Self::Encryption,
        Self::Agents,
        Self::About,
    ];

    /// The area's name, in the sidebar and as its view's title.
    pub fn label(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::Appearance => "Appearance",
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
    /// Clears the "Saved" stamp a while after the last control saved.
    saved: Option<Task<()>>,
    checks: HashMap<AccountId, Check>,
    /// The focus of each account's `⋯` button.
    menus: HashMap<AccountId, FocusHandle>,
    renaming: Option<accounts::Renaming>,
    identity: Option<identities::IdentityForm>,
    keys: Vec<PublicKey>,
    /// The user's own S/MIME certificates.
    certificates: Vec<Certificate>,
    /// Correspondents' S/MIME certificates, by address.
    contact_certificates: Rc<[(String, Certificate)]>,
    pkcs12: Option<encryption::Pkcs12Import>,
    contact_keys: Rc<[ContactKey]>,
    /// Contacts' keys and S/MIME certificates being read off the UI thread.
    loading_contacts: Option<Task<()>>,
    /// What the last key action did, and whether it failed.
    keys_note: Option<(SharedString, bool)>,
    import: Option<encryption::Import>,
    export: Option<encryption::Export>,
    /// The address whose key Find key looks up online.
    find: Entity<InputState>,
    finding: Option<Task<()>>,
    /// The address to add to the agents' recipient allowlist.
    allow: Entity<InputState>,
    category_names: Vec<(Category, Entity<InputState>)>,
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
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("name@example.org"));
        let allow = cx.new(|cx| InputState::new(window, cx).placeholder("name@example.org"));
        let categories = mail.read(cx).settings().categories.clone();
        let mut category_names = Vec::new();
        for &category in Category::ALL {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(category.label())
                    .default_value(categories.name(category).to_owned())
            });
            cx.subscribe(&input, move |this: &mut Self, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    let name = input.read(cx).value().to_string();
                    this.save(|settings| settings.categories.rename(category, &name), cx);
                }
            })
            .detach();
            category_names.push((category, input));
        }
        let mut screen = Self {
            mail,
            focus,
            area: Area::default(),
            saved: None,
            checks: HashMap::new(),
            menus: HashMap::new(),
            renaming: None,
            identity: None,
            keys: Vec::new(),
            certificates: Vec::new(),
            contact_certificates: Rc::from([]),
            pkcs12: None,
            contact_keys: Rc::from([]),
            loading_contacts: None,
            keys_note: None,
            import: None,
            export: None,
            find,
            finding: None,
            allow,
            category_names,
        };
        screen.reload_keys(cx);
        screen
    }

    pub fn area(&self) -> Area {
        self.area
    }

    /// Shows `area`'s view, with the focus in it so Esc returns to the mail.
    pub fn show(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) {
        self.area = area;
        self.saved = None;
        self.renaming = None;
        self.identity = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Applies `change` to the settings, keeps it in the store and stamps the view "Saved".
    pub(crate) fn save(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        match self.mail.update(cx, |mail, cx| mail.change_settings(change, cx)) {
            Ok(()) => self.stamp(cx),
            Err(error) => log::warn!("can't save the settings: {error}"),
        }
    }

    /// Shows the quiet "Saved" stamp for a while.
    pub(crate) fn stamp(&mut self, cx: &mut Context<Self>) {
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

    /// Whether a connection test, a key or certificate import or export, a key lookup, or reading
    /// contacts' keys and certificates is under way.
    pub fn checking(&self) -> bool {
        self.checks.values().any(|check| matches!(check, Check::Running))
            || self
                .import
                .as_ref()
                .is_some_and(|import| import.importing.is_some())
            || self
                .export
                .as_ref()
                .is_some_and(|export| export.exporting.is_some())
            || self.loading_contacts.is_some()
            || self
                .pkcs12
                .as_ref()
                .is_some_and(|import| import.importing.is_some())
            || self.finding.is_some()
    }

    fn reload_keys(&mut self, cx: &mut Context<Self>) {
        match self.mail.update(cx, |mail, _| mail.public_keys()) {
            Ok(keys) => self.keys = keys,
            Err(error) => self.keys_note = Some((error.into(), true)),
        }
        let mail = self.mail.read(cx);
        let (keys, certificates) = (mail.contact_keys(cx), mail.smime_certificates(cx));
        self.loading_contacts = Some(cx.spawn(async move |this, cx| {
            let (keys, certificates) = (keys.await, certificates.await);
            this.update(cx, |this, cx| {
                match keys {
                    Ok(contact_keys) => this.contact_keys = contact_keys.into(),
                    Err(error) => this.keys_note = Some((error.into(), true)),
                }
                match certificates {
                    Ok(certificates) => {
                        this.certificates = certificates.own;
                        this.contact_certificates = certificates.contacts.into();
                    }
                    Err(error) => this.keys_note = Some((error.into(), true)),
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
                this.checks.insert(account, check);
                cx.notify();
            })
            .ok();
        })
        .detach();
        self.checks.insert(account, Check::Running);
        cx.notify();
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
                .title(format!("Remove \u{201c}{label}\u{201d}?"))
                .description("Its mail is deleted from this computer and its password from the keychain. The mail on the server stays.")
                .ok_text("Remove")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| this.remove(account, cx)).ok();
                    true
                })
        });
    }

    fn remove(&mut self, account: AccountId, cx: &mut Context<Self>) {
        self.checks.remove(&account);
        self.mail
            .update(cx, |mail, cx| mail.remove_account(account, cx))
            .detach();
        cx.emit(SettingsEvent::AccountRemoved);
        cx.notify();
    }
}

impl Render for SettingsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accounts = (self.area == Area::Accounts).then(|| self.accounts(window, cx));
        let sections = match self.area {
            Area::Accounts => Vec::new(),
            Area::Appearance => self.appearance(cx),
            Area::Notifications => self.notifications(cx),
            Area::Compose => self.compose(cx),
            Area::Encryption => self.encryption(cx),
            Area::Agents => self.agents(cx),
            Area::About => self.about(cx),
        };
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let title = self.area.label();
        let last = sections.len().saturating_sub(1);
        v_flex()
            .id(SharedString::from(format!("settings-view/{title}")))
            .test_support()
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|_, _: &CloseSettings, _, cx| cx.emit(SettingsEvent::Close)))
            .size_full()
            .overflow_y_scroll()
            .map(|view| match self.area {
                Area::Accounts => {
                    let (side, top) = theme::accounts::settings_inset();
                    view.px(side).pt(top).pb(side)
                }
                _ => view.p(space.xl),
            })
            .text_color(theme.foreground)
            .child(
                v_flex()
                    .w_full()
                    .map(|content| match self.area {
                        Area::Accounts => content.max_w(theme::accounts::settings_width()),
                        _ => content
                            .max_w(theme::settings_label_width() + space.xl + theme::settings_panel_width()),
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .pb(if accounts.is_some() { space.sm } else { space.xl })
                            .child(
                                div()
                                    .id("settings-title")
                                    .test_support()
                                    .aria_label(title)
                                    .text_role(TextRole::ViewTitle)
                                    .child(title),
                            )
                            .when(self.saved.is_some(), |header| {
                                header.child(
                                    div()
                                        .id("settings-saved")
                                        .test_support()
                                        .aria_label("Saved")
                                        .text_role(TextRole::Chrome)
                                        .text_color(theme.success)
                                        .child("Saved"),
                                )
                            }),
                    )
                    .children(accounts)
                    .children(sections.into_iter().enumerate().map(|(index, section)| {
                        div()
                            .w_full()
                            .when(index > 0, |row| {
                                row.border_t_1().border_color(theme.border).pt(space.xxl)
                            })
                            .when(index < last, |row| row.pb(space.xxl))
                            .child(section)
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, WindowOptions};

    use engine::Acceptance;

    use super::controls::spaced;
    use super::encryption::key_note;
    use super::*;

    #[gpui_kit::test]
    async fn deciding_on_a_contacts_key_shows_saved(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| SettingsScreen::new(mail, window, cx))
            })
        });
        let (_, screen) = opening.await.expect("open the settings window");
        let saved_after =
            |cx: &mut TestAppContext, decide: &dyn Fn(&mut SettingsScreen, &mut Context<SettingsScreen>)| {
                cx.executor().advance_clock(SAVED_FOR * 2);
                cx.run_until_parked();
                let before = cx.update(|cx| screen.read(cx).saved.is_some());
                screen.update(cx, |screen, cx| decide(screen, cx));
                (before, cx.update(|cx| screen.read(cx).saved.is_some()))
            };
        let accepted = saved_after(cx, &|screen, cx| {
            screen.set_acceptance("bob@example.org", Acceptance::Accepted, cx);
        });
        let used = saved_after(cx, &|screen, cx| {
            screen.decide_pending_key("bob@example.org", true, cx);
        });
        let kept = saved_after(cx, &|screen, cx| {
            screen.decide_pending_key("bob@example.org", false, cx);
        });
        assert_eq!(
            (accepted, used, kept),
            ((false, true), (false, true), (false, true))
        );
    }

    #[test]
    fn a_fingerprint_reads_in_groups_of_four() {
        assert_eq!(spaced("ABCD1234EF"), "ABCD 1234 EF");
    }

    #[gpui_kit::test]
    async fn junk_filtering_and_trusting_the_server_are_set_per_account(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let accounts = [(); 2].map(|()| crate::demo::seed(&mut store, 0).unwrap());
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            let mail = mail.clone();
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| SettingsScreen::new(mail, window, cx))
            })
        });
        let (window, _) = opening.await.expect("open the settings window");
        let mut tall = crate::theme::window_size();
        tall.height *= 4.;
        cx.simulate_window_resize(window, tall);
        let second = accounts[1].0;
        for toggle in ["junk-filter", "junk-trust"] {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click(SharedString::from(format!("{toggle}-{second}")), cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        let kept = cx.update(|cx| mail.read(cx).store().settings().unwrap().junk);
        assert_eq!(
            accounts.map(|account| (kept.filters(account), kept.trusts_server(account))),
            [(true, false), (false, true)]
        );
    }

    #[gpui_kit::test]
    async fn categories_are_renamed_and_turned_off_in_settings(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed(&mut store, 0).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let opening = cx.update(|cx| {
            let mail = mail.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| SettingsScreen::new(mail, window, cx))
            })
        });
        let (window, _) = opening.await.expect("open the settings window");
        let mut tall = crate::theme::window_size();
        tall.height *= 4.;
        cx.simulate_window_resize(window, tall);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("category-on-social", cx);
            window.click("category-name-forums", cx);
            window.render_frame(cx);
            window.input(" and lists", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let kept = cx.update(|cx| mail.read(cx).store().settings().unwrap().categories);
        assert_eq!(
            (
                kept.off.clone(),
                kept.name(Category::Forums),
                kept.name(Category::Social)
            ),
            (vec![Category::Social], "Forums and lists", "Social")
        );
    }

    #[gpui_kit::test]
    async fn the_junk_settings_say_pop3_accounts_are_not_filtered(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let mut said = Vec::new();
        for pop3 in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let profile = crate::Profile::scratch(directory.path());
            let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
            crate::demo::seed(&mut store, 0).unwrap();
            if pop3 {
                let mut account = store.accounts().unwrap().remove(0);
                account.protocol = engine::Protocol::Pop3 {
                    delete_after_days: None,
                };
                store.save_account(&account).unwrap();
            }
            drop(store);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            let opening = cx.update(|cx| {
                gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| SettingsScreen::new(mail, window, cx))
                })
            });
            let (window, _) = opening.await.expect("open the settings window");
            let mut tall = crate::theme::window_size();
            tall.height *= 4.;
            cx.simulate_window_resize(window, tall);
            let found = cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("junk-pop3").is_some()
            });
            said.push(found.unwrap());
        }
        assert_eq!(said, [false, true]);
    }

    #[test]
    fn a_key_says_what_it_cannot_do_for_new_mail() {
        use mail_pgp::testing::{Subkey, TestKey};
        let key = || TestKey::with_signing_subkey(&["ann@example.org"]);
        assert_eq!(
            [
                key(),
                key().bind(Subkey::Encryption, 1, Some(10)),
                key().bind(Subkey::Signing, 1, Some(10)),
                key().certify(1, Some(10)),
            ]
            .map(|key| key_note(&key.public_key())),
            [
                None,
                Some("Can sign new mail but not encrypt it."),
                Some("Can encrypt new mail but not sign it."),
                Some("Can't be used for new mail. Kept to open old mail."),
            ]
        );
    }
}
