//! Settings (#26, #263): one view per area, shown in the sheet while the sidebar lists the
//! areas. Each section is a label column beside a panel of controls (docs/DESIGN.md, "Settings").
//! Every control saves itself and says so; account edits go through a dialog with one Save. The
//! notification switches are the tray menu's, kept with the notification queue (#22).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use engine::{
    Accent, Acceptance, AccountId, Address, AgentTool, Appearance, Category, DEFAULT_MAX_BODY, Density,
    LEARN_FROM, Protocol, Settings, UpdateChannel, is_valid_email,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Global, InteractiveElement as _, IntoElement, KeyBinding, ListSizingBehavior,
    ParentElement as _, PathPromptOptions, Render, RenderOnce, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, TestSupportExt as _, WeakEntity, Window, actions, div, prelude::FluentBuilder as _,
    uniform_list,
};
use mail_pgp::{Fingerprint, PublicKey, own_encryption_key, own_signing_key};
use mail_smime::Certificate;

use crate::agents;
use crate::attachments::download_dir;
use crate::components::Avatar;
use crate::desktop;
use crate::mail::{AccountState, Mail};
use crate::openpgp::{ContactKey, origin_label, usable};
use crate::theme::{self, StyledText as _, TextRole};
use crate::update;

actions!(settings, [CloseSettings]);

pub(crate) const KEY_CONTEXT: &str = "Settings";
const MIB: u64 = 1024 * 1024;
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

pub(crate) fn checks_updates(cx: &App) -> bool {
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

struct Import {
    key: Entity<TextareaState>,
    passphrase: Entity<InputState>,
    importing: Option<Task<()>>,
}

/// A secret key being exported to a file, protected with a passphrase.
struct Export {
    fingerprint: Fingerprint,
    email: String,
    passphrase: Entity<InputState>,
    exporting: Option<Task<()>>,
}

/// A PKCS#12 file being imported, with its password.
struct Pkcs12Import {
    path: PathBuf,
    password: Entity<InputState>,
    importing: Option<Task<()>>,
}

pub struct SettingsScreen {
    mail: Entity<Mail>,
    focus: FocusHandle,
    area: Area,
    /// Clears the "Saved" stamp a while after the last control saved.
    saved: Option<Task<()>>,
    checks: HashMap<AccountId, Check>,
    keys: Vec<PublicKey>,
    /// The user's own S/MIME certificates.
    certificates: Vec<Certificate>,
    /// Correspondents' S/MIME certificates, by address.
    contact_certificates: Rc<[(String, Certificate)]>,
    pkcs12: Option<Pkcs12Import>,
    contact_keys: Rc<[ContactKey]>,
    /// Contacts' keys and S/MIME certificates being read off the UI thread.
    loading_contacts: Option<Task<()>>,
    /// What the last key action did, and whether it failed.
    keys_note: Option<(SharedString, bool)>,
    import: Option<Import>,
    export: Option<Export>,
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
                .description("Its mail is deleted from this computer and its password from the keyring. Mail on the server stays.")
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

    /// Asks what to call `account` in a dialog, with `name` filled in, and renames it.
    fn ask_name(
        &mut self,
        account: AccountId,
        (name, email): (SharedString, SharedString),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name).placeholder(email));
        let (this, field) = (cx.entity().downgrade(), input.clone());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, input) = (this.clone(), field.clone());
            alert
                .title("Rename account")
                .description(Input::new(&field).aria_label("Account name"))
                .ok_text("Save")
                .cancel_text("Cancel")
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let name = input.read(cx).value().to_string();
                    let renamed = this.update(cx, |this, cx| {
                        this.mail
                            .update(cx, |mail, cx| mail.rename_account(account, &name, cx))
                    });
                    if let Ok(Err(problem)) = renamed {
                        window.push_notification(problem, cx);
                    }
                    true
                })
        });
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn remove(&mut self, account: AccountId, cx: &mut Context<Self>) {
        self.checks.remove(&account);
        self.mail
            .update(cx, |mail, cx| mail.remove_account(account, cx))
            .detach();
        cx.notify();
    }

    fn generate(&mut self, owner: &Address, cx: &mut Context<Self>) {
        self.keys_note = Some(match self.mail.update(cx, |mail, _| mail.generate_key(owner)) {
            Ok(_) => (format!("Generated a key for {}.", owner.email).into(), false),
            Err(error) => (error.into(), true),
        });
        self.reload_keys(cx);
        cx.notify();
    }

    fn copy(&mut self, armored: Result<String, String>, cx: &mut Context<Self>) {
        self.keys_note = Some(match armored {
            Ok(armored) => {
                cx.write_to_clipboard(ClipboardItem::new_string(armored));
                ("Copied the public key.".into(), false)
            }
            Err(error) => (error.into(), true),
        });
        cx.notify();
    }

    /// Adds the address typed in to the agents' recipient allowlist.
    fn allow_recipient(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.allow.read(cx).value().trim().to_owned();
        if !is_valid_email(&email) {
            return;
        }
        self.save(|settings| settings.agents.allow_recipient(&email, true), cx);
        self.allow.update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Looks up online the key of the address typed in Find key.
    fn find_key(&mut self, cx: &mut Context<Self>) {
        if self.finding.is_some() {
            return;
        }
        let email = self.find.read(cx).value().trim().to_owned();
        if !is_valid_email(&email) {
            self.keys_note = Some(("Type the email address to find a key for.".into(), true));
            cx.notify();
            return;
        }
        let finding = self.mail.read(cx).find_key(email, cx);
        self.finding = Some(cx.spawn(async move |this, cx| {
            let found = finding.await;
            this.update(cx, |this, cx| {
                this.keys_note = Some(match found {
                    Ok(note) => (note.into(), false),
                    Err(error) => (error.into(), true),
                });
                this.finding = None;
                this.reload_keys(cx);
                cx.notify();
            })
            .ok();
        }));
        self.keys_note = None;
        cx.notify();
    }

    fn set_acceptance(&mut self, email: &str, acceptance: Acceptance, cx: &mut Context<Self>) {
        let decided = self
            .mail
            .update(cx, |mail, _| mail.set_acceptance(email, acceptance));
        self.decided_key(decided, cx);
    }

    fn decide_pending_key(&mut self, email: &str, use_it: bool, cx: &mut Context<Self>) {
        let decided = self
            .mail
            .update(cx, |mail, _| mail.decide_pending_key(email, use_it));
        self.decided_key(decided, cx);
    }

    /// Stamps a decision on a contact's key "Saved", or says why it wasn't.
    fn decided_key(&mut self, decided: Result<(), String>, cx: &mut Context<Self>) {
        match decided {
            Ok(()) => self.stamp(cx),
            Err(error) => self.keys_note = Some((error.into(), true)),
        }
        self.reload_keys(cx);
        cx.notify();
    }

    fn copy_contact_key(&mut self, email: &str, cx: &mut Context<Self>) {
        let armored = self.mail.read(cx).armored_contact_key(email);
        self.copy(armored, cx);
    }

    fn start_export(&mut self, key: &PublicKey, window: &mut Window, cx: &mut Context<Self>) {
        let passphrase = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Protects the exported key")
        });
        passphrase.update(cx, |passphrase, cx| passphrase.focus(window, cx));
        self.export = Some(Export {
            fingerprint: key.fingerprint(),
            email: key.emails().first().cloned().unwrap_or_default(),
            passphrase,
            exporting: None,
        });
        self.keys_note = None;
        cx.notify();
    }

    /// Asks where to save the secret key being exported, then writes it there protected with the
    /// passphrase typed.
    fn finish_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(export) = self.export.as_mut().filter(|export| export.exporting.is_none()) else {
            return;
        };
        let passphrase = export.passphrase.read(cx).value().to_string();
        if passphrase.is_empty() {
            self.keys_note = Some(("Choose a passphrase to protect the exported key.".into(), true));
            cx.notify();
            return;
        }
        let name = format!("{}-secret-key.asc", export.email);
        let chosen = cx.prompt_for_new_path(&download_dir(), Some(&name));
        let fingerprint = export.fingerprint.clone();
        export.exporting = Some(cx.spawn_in(window, async move |this, cx| {
            let saved = match chosen.await {
                Ok(Ok(Some(to))) => {
                    let exporting = this.update(cx, |this, cx| {
                        this.mail
                            .read(cx)
                            .export_secret_key(fingerprint, passphrase, to.clone(), cx)
                    });
                    let Ok(exporting) = exporting else {
                        return;
                    };
                    Some(
                        exporting
                            .await
                            .map(|()| format!("Saved the secret key to {}.", to.display()))
                            .map_err(|error| format!("The key wasn't saved: {error}")),
                    )
                }
                _ => None,
            };
            this.update_in(cx, |this, window, cx| {
                match saved {
                    Some(Ok(note)) => {
                        this.keys_note = Some((note.into(), false));
                        this.export = None;
                        this.focus.focus(window, cx);
                    }
                    Some(Err(error)) => this.keys_note = Some((error.into(), true)),
                    None => {}
                }
                if let Some(export) = &mut this.export {
                    export.exporting = None;
                }
                cx.notify();
            })
            .ok();
        }));
        self.keys_note = None;
        cx.notify();
    }

    fn start_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("-----BEGIN PGP PUBLIC KEY BLOCK----- or PRIVATE KEY BLOCK-----")
        });
        let passphrase = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Secret keys only; empty if it has none")
        });
        key.update(cx, |key, cx| key.focus(window, cx));
        self.import = Some(Import {
            key,
            passphrase,
            importing: None,
        });
        self.keys_note = None;
        cx.notify();
    }

    fn finish_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(import) = self.import.as_mut().filter(|import| import.importing.is_none()) else {
            return;
        };
        let armored = import.key.read(cx).value().to_string();
        let passphrase = import.passphrase.read(cx).value().to_string();
        let importing = self.mail.read(cx).import_key(armored, passphrase, cx);
        import.importing = Some(cx.spawn_in(window, async move |this, cx| {
            let imported = importing.await;
            this.update_in(cx, |this, window, cx| {
                match imported {
                    Ok(note) => {
                        this.keys_note = Some((note.into(), false));
                        this.import = None;
                        this.focus.focus(window, cx);
                    }
                    Err(error) => {
                        this.keys_note = Some((error.into(), true));
                        if let Some(import) = &mut this.import {
                            import.importing = None;
                        }
                    }
                }
                this.reload_keys(cx);
                cx.notify();
            })
            .ok();
        }));
        self.keys_note = None;
        cx.notify();
    }

    fn choose_pkcs12(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked
                .await
                .map(|picked| picked.map(|paths| paths?.into_iter().next()))
            else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let password = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("Empty if it has none")
                });
                password.update(cx, |password, cx| password.focus(window, cx));
                this.pkcs12 = Some(Pkcs12Import {
                    path,
                    password,
                    importing: None,
                });
                this.keys_note = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn finish_pkcs12(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(import) = self.pkcs12.as_mut().filter(|import| import.importing.is_none()) else {
            return;
        };
        let password = import.password.read(cx).value().to_string();
        let importing = self
            .mail
            .read(cx)
            .import_pkcs12(import.path.clone(), password, cx);
        import.importing = Some(cx.spawn_in(window, async move |this, cx| {
            let imported = importing.await;
            this.update_in(cx, |this, window, cx| {
                match imported {
                    Ok(note) => {
                        this.keys_note = Some((note.into(), false));
                        this.pkcs12 = None;
                        this.focus.focus(window, cx);
                    }
                    Err(error) => {
                        this.keys_note = Some((error.into(), true));
                        if let Some(import) = &mut this.pkcs12 {
                            import.importing = None;
                        }
                    }
                }
                this.reload_keys(cx);
                cx.notify();
            })
            .ok();
        }));
        self.keys_note = None;
        cx.notify();
    }

    /// Asks before removing one of the user's own certificates: its private key goes with it.
    fn confirm_remove_certificate(&mut self, removed: Removed, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, removed) = (this.clone(), removed.clone());
            alert
                .title("Remove this certificate?")
                .description("Its private key is deleted from this computer. Without another copy, mail encrypted to it can't be read again.")
                .ok_text("Remove")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| this.remove_certificate(&removed, cx)).ok();
                    true
                })
        });
    }

    fn remove_certificate(&mut self, removed: &Removed, cx: &mut Context<Self>) {
        let done = self.mail.update(cx, |mail, _| match removed {
            Removed::Own(fingerprint) => mail.remove_smime_identity(fingerprint),
            Removed::Contact(email) => mail.remove_smime_certificate(email),
        });
        self.keys_note = Some(match done {
            Ok(()) => ("Removed the certificate.".into(), false),
            Err(error) => (error.into(), true),
        });
        self.reload_keys(cx);
        cx.notify();
    }

    fn accounts(&self, cx: &Context<Self>) -> Vec<Section> {
        let rows: Vec<AnyElement> = self
            .mail
            .read(cx)
            .accounts()
            .iter()
            .map(|state| self.account_row(state, cx))
            .collect();
        let accounts = Section::new("Accounts")
            .description("The accounts Merle syncs. Passwords stay in the system keyring.")
            .children(rows)
            .child(
                h_flex().child(
                    Button::new("settings-add-account")
                        .outline()
                        .icon(Icon::new(IconName::Plus))
                        .label("Add account")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::AddAccount))),
                ),
            );
        let sizes = [
            (10 * MIB, "10 MB"),
            (DEFAULT_MAX_BODY, "50 MB"),
            (200 * MIB, "200 MB"),
            (u64::MAX, "Any size"),
        ]
        .map(|(bytes, label)| (bytes, label, format!("max-body-{bytes}")));
        let downloads = Section::new("Downloads")
            .description("A larger message waits in the reader until you download it.")
            .child(labelled(
                "Download messages up to",
                self.segmented(
                    "max-body",
                    |settings| settings.max_body,
                    sizes,
                    |settings, bytes| settings.max_body = bytes,
                    cx,
                ),
                cx,
            ));
        let mut sections = vec![accounts, downloads, self.categories(cx)];
        sections.extend(self.junk(cx));
        sections
    }

    /// The categories of Inbox mail: what each is called and whether it has a tab.
    fn categories(&self, cx: &Context<Self>) -> Section {
        let categories = &self.mail.read(cx).settings().categories;
        let fields = self.category_names.iter().map(|&(category, ref name)| {
            let key = category.key();
            let input = div()
                .id(SharedString::from(format!("category-name-{key}")))
                .test_support()
                .w(theme::category_name_width())
                .child(
                    Input::new(name)
                        .aria_label(format!("Name of {}", category.label()))
                        .min_h(theme::form_control_height()),
                );
            let shown = self.toggle(
                format!("category-on-{key}"),
                categories.is_on(category),
                category != Category::Primary,
                move |settings, on| settings.categories.turn_on(category, on),
                cx,
            );
            Field::new(category.label()).control(
                h_flex()
                    .gap(cx.theme().spacing_tokens().md)
                    .child(input)
                    .child(shown),
            )
        });
        Section::new("Inbox categories")
            .description("Merle sorts Inbox mail on this computer and learns from what you move. Mail of a category you turn off is listed in Primary.")
            .children(fields)
            .child(
                Field::new("Write categories to the server")
                    .description("Adds a keyword such as $RM-Promotions to mail it sorts from now on, for your other mail apps.")
                    .control(self.toggle(
                        "categories-on-server",
                        categories.on_server,
                        true,
                        |settings, on| settings.categories.on_server = on,
                        cx,
                    )),
            )
    }

    /// How each account tells junk from good mail. A POP3 account has no junk filter.
    fn junk(&self, cx: &Context<Self>) -> Option<Section> {
        let mail = self.mail.read(cx);
        let junk = &mail.settings().junk;
        let filtered: Vec<_> = mail
            .accounts()
            .iter()
            .filter(|state| matches!(state.account.protocol, Protocol::Imap))
            .collect();
        if filtered.is_empty() {
            return None;
        }
        let several = mail.accounts().len() > 1;
        let fields = filtered.into_iter().flat_map(|state| {
            let id = state.account.id;
            let title = |what: &str| match several {
                true => format!("{what} for {}", state.label()),
                false => what.to_owned(),
            };
            [
                Field::new(title("Move junk out of the Inbox"))
                    .description("Merle judges new mail by what you marked as junk and as not junk.")
                    .control(self.toggle(
                        SharedString::from(format!("junk-filter-{}", id.0)),
                        junk.filters(id),
                        true,
                        move |settings, on| settings.junk.set_filter(id, on),
                        cx,
                    )),
                Field::new(title("Trust the server's verdict"))
                    .description("Goes by the X-Spam headers your mail server adds. Leave this off if it adds none: a sender can write them too.")
                    .control(self.toggle(
                        SharedString::from(format!("junk-trust-{}", id.0)),
                        junk.trusts_server(id),
                        true,
                        move |settings, on| settings.junk.trust_server(id, on),
                        cx,
                    )),
            ]
        });
        let section = Section::new("Junk mail")
            .description(format!(
                "Merle learns on this computer, once you have marked {LEARN_FROM} messages as junk and {LEARN_FROM} as not junk. Mail from people you wrote to never moves.",
            ))
            .children(fields);
        Some(section)
    }

    /// An account as a row: its avatar, name, address and sync status, and a menu of what can be
    /// done to it, with Remove last.
    fn account_row(&self, state: &AccountState, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let id = state.account.id;
        let (label, email) = (state.label(), state.email());
        let status = state.status_line().unwrap_or_else(|| "Up to date".to_owned());
        let line = match state.account.name {
            Some(_) => format!("{email} \u{b7} {status}"),
            None => status,
        };
        let check: Option<(SharedString, bool)> = match self.checks.get(&id) {
            Some(Check::Running) => Some(("Connecting\u{2026}".into(), false)),
            Some(Check::Passed) => Some(("Connected. The server accepted the login.".into(), false)),
            Some(Check::Failed(error)) => Some((error.clone(), true)),
            None => None,
        };
        let menu = self.account_menu(state, cx);
        h_flex()
            .id(SharedString::from(format!("account-{}", id.0)))
            .test_support()
            .w_full()
            .items_start()
            .gap(space.md)
            .child(Avatar::new(&label, &email))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_role(TextRole::Label).truncate().child(label))
                    .child(
                        div()
                            .text_role(TextRole::Chrome)
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(line),
                    )
                    .when_some(check, |column, (line, failed)| {
                        column.child(
                            div()
                                .id(SharedString::from(format!("account-check-{}", id.0)))
                                .test_support()
                                .text_role(TextRole::Chrome)
                                .text_color(if failed {
                                    theme.danger
                                } else {
                                    theme.muted_foreground
                                })
                                .child(line),
                        )
                    }),
            )
            .child(menu)
            .into_any_element()
    }

    /// The account's `⋯` menu: test the connection, edit its servers, rename it, and last, apart
    /// and in `error`, remove it.
    fn account_menu(&self, state: &AccountState, cx: &Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let id = state.account.id;
        let label: SharedString = state.label().into();
        let named: (SharedString, SharedString) = (
            state.account.name.clone().unwrap_or_default().into(),
            state.email().into(),
        );
        let testing = matches!(self.checks.get(&id), Some(Check::Running));
        Button::new(SharedString::from(format!("account-menu-{}", id.0)))
            .ghost()
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(format!("{label} actions"))
            .tooltip("Account actions")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (label, named) = (label.clone(), named.clone());
                let item = |name: &str, text: &'static str| {
                    menu_item(format!("{name}-account-{}", id.0).into(), text, name == "remove")
                };
                menu.item(
                    item("test", "Test connection")
                        .disabled(testing)
                        .on_click(on_screen(&this, move |this, _, cx| this.check(id, cx))),
                )
                .item(
                    item("edit", "Edit servers\u{2026}").on_click(on_screen(&this, move |_, _, cx| {
                        cx.emit(SettingsEvent::EditAccount(id));
                    })),
                )
                .item(
                    item("rename", "Rename\u{2026}").on_click(on_screen(&this, move |this, window, cx| {
                        this.ask_name(id, named.clone(), window, cx);
                    })),
                )
                .separator()
                .item(item("remove", "Remove account\u{2026}").on_click(on_screen(
                    &this,
                    move |this, window, cx| {
                        this.confirm_remove(id, label.clone(), window, cx);
                    },
                )))
            })
            .into_any_element()
    }

    fn appearance(&self, cx: &Context<Self>) -> Vec<Section> {
        let appearances = [
            (Appearance::System, "System"),
            (Appearance::Light, "Light"),
            (Appearance::Dark, "Dark"),
            (Appearance::Dusk, "Dusk"),
        ]
        .map(|(value, label)| (value, label, format!("appearance-{}", value.key())));
        let densities = [
            (Density::Comfortable, "Comfortable"),
            (Density::Compact, "Compact"),
        ]
        .map(|(value, label)| (value, label, format!("density-{}", value.key())));
        let accents = [
            (Accent::Blue, "Blue"),
            (Accent::Green, "Green"),
            (Accent::Orange, "Orange"),
        ]
        .map(|(value, label)| (value, label, format!("accent-{}", value.key())));
        vec![
            Section::new("Theme")
                .description(
                    "Light, dark, dusk with more separation between surfaces, or light or dark as the system has it.",
                )
                .child(self.segmented(
                    "appearance",
                    |settings| settings.appearance,
                    appearances,
                    |settings, value| settings.appearance = value,
                    cx,
                )),
            Section::new("Density")
                .description("Comfortable shows the subject under the sender; compact fits more messages.")
                .child(self.segmented(
                    "density",
                    |settings| settings.density,
                    densities,
                    |settings, value| settings.density = value,
                    cx,
                )),
            Section::new("Accent")
                .description("For the unread dot and the main button.")
                .child(self.segmented(
                    "accent",
                    |settings| settings.accent,
                    accents,
                    |settings, value| settings.accent = value,
                    cx,
                )),
        ]
    }

    fn notifications(&self, cx: &Context<Self>) -> Vec<Section> {
        let notify = Switch::new("notify-new-mail")
            .small()
            .checked(desktop::notifies(cx))
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                desktop::set_notifies(*on, cx);
                this.stamp(cx);
            }));
        let keep_running = Switch::new("keep-running")
            .small()
            .checked(desktop::wants_to_keep_running(cx))
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                desktop::set_keep_running(*on, cx);
                this.stamp(cx);
            }));
        vec![
            Section::new("Desktop")
                .description("How Merle tells you about mail outside its window.")
                .child(
                    Field::new("New mail")
                        .description("Show a notification when mail arrives in an Inbox.")
                        .control(notify),
                )
                .child(
                    Field::new("Keep running in the tray")
                        .description("Closing the window leaves Merle syncing and notifying.")
                        .control(keep_running),
                ),
        ]
    }

    fn compose(&self, cx: &Context<Self>) -> Vec<Section> {
        let plain = self.mail.read(cx).settings().compose_plain;
        vec![
            Section::new("New messages")
                .description("How a message starts.")
                .child(
                    Field::new("Plain text")
                        .description("Write new messages without formatting. Each message can still switch.")
                        .control(self.toggle(
                            "plain-text-default",
                            plain,
                            true,
                            |settings, on| {
                                settings.compose_plain = on;
                            },
                            cx,
                        )),
                ),
        ]
    }

    fn encryption(&self, cx: &Context<Self>) -> Vec<Section> {
        let this = cx.entity().downgrade();
        let owners: Vec<Address> = self
            .mail
            .read(cx)
            .accounts()
            .iter()
            .map(|state| state.account.identities.default_identity().address())
            .collect();
        let mut keys = Section::new("Your keys")
            .description("Your secret keys stay in the encrypted mail store on this computer.");
        let now = SystemTime::now();
        let mut in_use = Vec::new();
        for owner in &owners {
            let signs = own_signing_key(&self.keys, &owner.email, now);
            let encrypts = own_encryption_key(&self.keys, &owner.email, now);
            let lacks = match (signs, encrypts) {
                (Some(_), Some(key)) => {
                    in_use.push(key);
                    keys = keys.child(key_field(
                        owner.email.clone(),
                        &owner.email,
                        key,
                        key_note(key),
                        &this,
                        cx,
                    ));
                    continue;
                }
                (Some(_), None) => "No key that can encrypt",
                (None, Some(_)) => "No key that can sign",
                (None, None) if self.keys.iter().any(|key| key.has_email(&owner.email)) => {
                    "No key that can be used now"
                }
                (None, None) => "No key",
            };
            keys = keys.child(generate_field(owner.clone(), lacks, &this));
        }
        for key in self.keys.iter().filter(|key| !in_use.contains(key)) {
            let emails = key.emails();
            keys = keys.child(key_field(
                emails.join(", "),
                &key.fingerprint().0,
                key,
                key_note(key),
                &this,
                cx,
            ));
        }
        if let Some(export) = &self.export {
            keys = keys.child(export_form(export, cx));
        }
        keys = keys.child(match &self.import {
            Some(import) => import_form(import, cx).into_any_element(),
            None => h_flex()
                .child(
                    Button::new("import-key")
                        .outline()
                        .label("Import key")
                        .on_click(cx.listener(|this, _, window, cx| this.start_import(window, cx))),
                )
                .into_any_element(),
        });
        if let Some((note, failed)) = self.keys_note.clone() {
            let theme = cx.theme();
            keys = keys.child(
                div()
                    .id("keys-note")
                    .test_support()
                    .text_role(TextRole::Chrome)
                    .text_color(if failed {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(note),
            );
        }
        let contacts = Section::new("Contacts' keys")
            .description("Used to encrypt to people and check their signatures. Imported here, collected from mail that offers one in its Autocrypt header, or found online. A key found online is used once you accept it; verify it when you have compared its fingerprint with its owner.")
            .child(contact_list(self.contact_keys.clone(), self.loading_contacts.is_some(), &this, cx))
            .child(find_form(&self.find, self.finding.is_some(), cx));
        let (certificates, contact_certificates) = self.smime_sections(cx);
        let settings = self.mail.read(cx).settings();
        let sending = Section::new("Sending")
            .description("What Merle does with a message as it goes.")
            .child(
                Field::new("Encrypt automatically")
                    .description("Encrypt and sign a message when every recipient's key is known.")
                    .control(self.toggle("auto-encrypt", settings.auto_encrypt, true, |settings, on| {
                        settings.auto_encrypt = on;
                    }, cx)),
            )
            .child(
                Field::new("Find recipients' keys")
                    .description("When you add a recipient without a key, look it up on their domain (Web Key Directory), then on keys.openpgp.org, at most once a day. Only that address is sent.")
                    .control(self.toggle("find-keys", settings.find_keys, true, |settings, on| {
                        settings.find_keys = on;
                    }, cx)),
            );
        vec![keys, contacts, certificates, contact_certificates, sending]
    }

    /// The S/MIME sections of the Encryption view: the user's certificates and their import, and
    /// correspondents' certificates.
    fn smime_sections(&self, cx: &Context<Self>) -> (Section, Section) {
        let this = cx.entity().downgrade();
        let mut own = Section::new("S/MIME certificates").description(
            "Your certificates' private keys stay in the encrypted mail store on this computer. \
             With a certificate and no OpenPGP key for an address, Sign and Encrypt use S/MIME.",
        );
        for cert in &self.certificates {
            own = own.child(
                Field::new(cert.emails().join(", "))
                    .description(certificate_description(cert))
                    .control(remove_certificate_button(
                        cert,
                        Removed::Own(cert.fingerprint()),
                        this.clone(),
                    )),
            );
        }
        own = own.child(match &self.pkcs12 {
            Some(import) => pkcs12_form(import, cx).into_any_element(),
            None => h_flex()
                .child(
                    Button::new("import-pkcs12")
                        .outline()
                        .label("Import certificate (.p12)\u{2026}")
                        .on_click(cx.listener(|this, _, window, cx| this.choose_pkcs12(window, cx))),
                )
                .into_any_element(),
        });
        let contacts = Section::new("Contacts' certificates")
            .description(
                "Kept from signed mail whose certificate a trusted authority issued, to encrypt to the sender.",
            )
            .child(contact_certificate_list(
                self.contact_certificates.clone(),
                self.loading_contacts.is_some(),
                this,
                cx,
            ));
        (own, contacts)
    }

    fn agents(&self, cx: &Context<Self>) -> Vec<Section> {
        let mail = self.mail.read(cx);
        let agents = &mail.settings().agents;
        let access = Section::new("Access")
            .description("What agents connected through MCP may do.")
            .child(
                Field::new("Let agents use Merle")
                    .description(
                        "Agents connect with merle-mcp and see only what you allow here. Every call is logged.",
                    )
                    .control(self.toggle("agents-enabled", agents.enabled, true, |settings, on| {
                        settings.agents.enabled = on;
                    }, cx)),
            )
            .child(
                Field::new("Agents may ask to send mail")
                    .description("You approve each message in Merle before it goes.")
                    .control(self.toggle(
                        "agents-send",
                        agents.send_with_approval,
                        agents.enabled,
                        |settings, on| settings.agents.send_with_approval = on,
                        cx,
                    )),
            )
            .child(
                Field::new("Agents may attach programs and scripts")
                    .description(
                        "Files such as .exe, .js or .sh, which run when opened. Off, agents can't attach them.",
                    )
                    .control(self.toggle(
                        "agents-executables",
                        agents.executable_attachments,
                        agents.enabled,
                        |settings, on| settings.agents.executable_attachments = on,
                        cx,
                    )),
            );
        let accounts = mail.accounts().iter().map(|state| {
            let id = state.account.id;
            let folders: Vec<AnyElement> = mail
                .store()
                .mailboxes(id)
                .unwrap_or_default()
                .into_iter()
                .map(|(_, mailbox)| {
                    let (name, role) = (mailbox.name, mailbox.role);
                    Checkbox::new(SharedString::from(format!("agents-folder-{}-{name}", id.0)))
                        .label(role.map_or_else(|| name.clone(), |role| crate::inbox::role_name(role).to_owned()))
                        .checked(agents.sees_mailbox(id, &name, role))
                        .disabled(!agents.sees_account(id))
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.save(|settings| settings.agents.show_mailbox(id, &name, on), cx);
                        }))
                        .into_any_element()
                })
                .collect();
            let tools: Vec<AnyElement> = AgentTool::ALL
                .iter()
                .map(|&tool| {
                    Checkbox::new(SharedString::from(format!("agents-tool-{}-{}", id.0, tool.key())))
                        .label(tool_label(tool))
                        .checked(agents.allows_tool(id, tool))
                        .disabled(!agents.sees_account(id))
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.save(|settings| settings.agents.allow_tool(id, tool, on), cx);
                        }))
                        .into_any_element()
                })
                .collect();
            Section::new(state.label())
                .description("What agents see of this account.")
                .child(
                    Field::new("Visible to agents").control(self.toggle(
                        SharedString::from(format!("agents-account-{}", id.0)),
                        agents.sees_account(id),
                        agents.enabled,
                        move |settings, on| settings.agents.show_account(id, on),
                        cx,
                    )),
                )
                .child(
                    Field::new("Read encrypted mail")
                        .description("Agents see this account's encrypted mail decrypted. Off, they see that it is encrypted.")
                        .control(self.toggle(
                            SharedString::from(format!("agents-decrypt-{}", id.0)),
                            agents.decrypts(id),
                            agents.sees_account(id),
                            move |settings, on| settings.agents.allow_decryption(id, on),
                            cx,
                        )),
                )
                .child(
                    Field::new("Folders")
                        .description("Junk and Trash are hidden unless you show them.")
                        .control(v_flex().items_start().gap(cx.theme().spacing_tokens().xs).children(folders)),
                )
                .child(
                    Field::new("Changes")
                        .description(
                            "What agents may change in this account's mail. Each change is logged and can be undone; agents never delete mail.",
                        )
                        .control(v_flex().items_start().gap(cx.theme().spacing_tokens().xs).children(tools)),
                )
        });
        let mut sections = vec![access, self.allowlist(cx)];
        sections.extend(accounts);
        sections.push(self.activity(cx));
        sections
    }

    /// The addresses agents may draft or send to (ADR-0008), which only the user adds or removes.
    fn allowlist(&self, cx: &Context<Self>) -> Section {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let recipients = self.mail.read(cx).settings().agents.recipients.clone();
        let add = h_flex()
            .w_full()
            .gap(space.sm)
            .child(
                div()
                    .id("agents-recipient-address")
                    .test_support()
                    .flex_1()
                    .child(Input::new(&self.allow).min_h(theme::form_control_height())),
            )
            .child(
                Button::new("agents-recipient-add")
                    .outline()
                    .label("Add")
                    .on_click(cx.listener(|this, _, window, cx| this.allow_recipient(window, cx))),
            );
        let list = v_flex()
            .id("agents-recipients")
            .w_full()
            .gap(space.xs)
            .when(recipients.is_empty(), |list| {
                list.child(
                    div()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child("No addresses yet: agents can't write to anyone."),
                )
            })
            .children(recipients.into_iter().map(|email| {
                let id = SharedString::from(format!("agents-recipient-{email}"));
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(div().min_w_0().truncate().child(email.clone()))
                    .child(
                        Button::new(id)
                            .ghost()
                            .small()
                            .label("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save(|settings| settings.agents.allow_recipient(&email, false), cx);
                            })),
                    )
            }));
        Section::new("Recipient allowlist")
            .description(
                "Agents may draft or send only to these addresses. Contacts and known senders are never added for you.",
            )
            .child(labelled("Address", add, cx))
            .child(list)
    }

    fn activity(&self, cx: &Context<Self>) -> Section {
        let theme = cx.theme();
        let (space, muted) = (theme.spacing_tokens(), theme.muted_foreground);
        let lines = agents::activity(self.mail.read(cx).store());
        let (now, zone) = (std::time::SystemTime::now(), jiff::tz::TimeZone::system());
        let rows = lines.iter().enumerate().map(|(index, line)| {
            v_flex()
                .id(("agent-call", index))
                .gap(space.xs)
                .child(div().text_role(TextRole::Chrome).text_color(muted).child(format!(
                    "{} \u{b7} {} \u{b7} {}",
                    crate::dates::short(line.at, now, &zone),
                    line.client,
                    line.tool
                )))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_role(TextRole::Chrome)
                        .child(line.summary.clone()),
                )
                .children(
                    line.linked
                        .clone()
                        .map(|linked| div().text_role(TextRole::Chrome).child(linked)),
                )
        });
        Section::new("Activity")
            .description("Every call agents made, newest first, with the draft or send each one wrote. Agents can't read or change this log.")
            .child(
                v_flex()
                    .id("agent-activity")
                    .w_full()
                    .gap(space.md)
                    .when(lines.is_empty(), |list| {
                        list.child(
                            div()
                                .text_role(TextRole::Chrome)
                                .text_color(muted)
                                .child("No agent has made a call yet."),
                        )
                    })
                    .children(rows),
            )
    }

    fn about(&self, cx: &Context<Self>) -> Vec<Section> {
        let database = self.mail.read(cx).database().display().to_string();
        let value = |text: &'static str| div().text_role(TextRole::List).child(text);
        vec![
            Section::new("Merle")
                .description("Merle is free software.")
                .child(Field::new("Version").control(value(env!("CARGO_PKG_VERSION"))))
                .child(Field::new("Licence").control(value("AGPL-3.0-or-later")))
                .child(
                    Field::new("Mail store").description(
                        v_flex()
                            .child(div().text_color(cx.theme().foreground).child(database))
                            .child("Encrypted with SQLCipher. Its key is in the system keyring."),
                    ),
                )
                .child(Field::new("Artwork").description(
                    "Etchings by Charles Meryon (1850–54): The Met, Rijksmuseum, Art Institute of Chicago, \
                     public domain.",
                )),
            update::about_section(cx),
        ]
    }

    /// A segmented control choosing one of `options` (value, label, element id) for a setting
    /// read by `current` and written by `set`.
    fn segmented<T: Copy + PartialEq + 'static>(
        &self,
        group: &'static str,
        current: impl Fn(&Settings) -> T,
        options: impl IntoIterator<Item = (T, &'static str, String)>,
        set: fn(&mut Settings, T),
        cx: &Context<Self>,
    ) -> ButtonGroup {
        let chosen = current(self.mail.read(cx).settings());
        ButtonGroup::new(group)
            .outline()
            .children(options.into_iter().map(|(value, label, id)| {
                segment(id, label, value == chosen, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.save(|settings| set(settings, value), cx)),
                )
            }))
    }

    /// A 28×16 switch for a setting, `cta` when on, that saves itself.
    fn toggle(
        &self,
        id: impl Into<SharedString>,
        on: bool,
        enabled: bool,
        set: impl Fn(&mut Settings, bool) + 'static,
        cx: &Context<Self>,
    ) -> Switch {
        Switch::new(id.into())
            .small()
            .checked(on)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.save(|settings| set(settings, on), cx);
            }))
    }
}

/// A row of a settings view: a label column (16/500 title, 14 px `mute` description) beside a
/// panel of controls on `field` (docs/DESIGN.md, "Settings").
#[derive(IntoElement)]
pub(crate) struct Section {
    title: SharedString,
    description: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl Section {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            children: Vec::new(),
        }
    }

    pub(crate) fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub(crate) fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    pub(crate) fn children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.children
            .extend(children.into_iter().map(IntoElement::into_any_element));
        self
    }
}

impl RenderOnce for Section {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        h_flex()
            .w_full()
            .items_start()
            .gap(space.xl)
            .child(
                v_flex()
                    .id(SharedString::from(format!("label/{}", self.title)))
                    .test_support()
                    .w(theme::settings_label_width())
                    .flex_shrink_0()
                    .gap(space.xs)
                    .child(div().text_role(TextRole::SectionTitle).child(self.title.clone()))
                    .children(self.description.map(|description| {
                        div()
                            .text_role(TextRole::List)
                            .text_color(theme.muted_foreground)
                            .child(description)
                    })),
            )
            .child(
                v_flex()
                    .id(SharedString::from(format!("panel/{}", self.title)))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .max_w(theme::settings_panel_width())
                    .gap(space.lg)
                    .p(space.lg)
                    .rounded(theme::sheet_radius())
                    .bg(theme.group_box)
                    .children(self.children),
            )
    }
}

/// A control beside its title and description, inside a section's panel. A switch sits centred
/// on the title line, at the panel's padding from its edge.
#[derive(IntoElement)]
pub(crate) struct Field {
    title: SharedString,
    description: Option<AnyElement>,
    control: Option<AnyElement>,
}

impl Field {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            control: None,
        }
    }

    pub(crate) fn description(mut self, description: impl IntoElement) -> Self {
        self.description = Some(description.into_any_element());
        self
    }

    pub(crate) fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }
}

impl RenderOnce for Field {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        h_flex()
            .w_full()
            .items_start()
            .justify_between()
            .gap(space.lg)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_role(TextRole::Label).child(self.title))
                    .children(self.description.map(|description| {
                        div()
                            .text_role(TextRole::Chrome)
                            .text_color(theme.muted_foreground)
                            .child(description)
                    })),
            )
            .children(self.control.map(|control| {
                h_flex()
                    .flex_none()
                    .min_h(TextRole::Label.line_height())
                    .items_center()
                    .child(control)
            }))
    }
}

/// One option of a segmented control: the chosen one on `selected` in `ink`, the others on
/// `sheet` in `mute`, so the choice reads on a panel's `field` in light and dark.
pub(crate) fn segment(id: impl Into<SharedString>, label: &'static str, chosen: bool, cx: &App) -> Button {
    let theme = cx.theme();
    let (fill, text) = if chosen {
        (theme::selected_fill(theme), theme.foreground)
    } else {
        (theme.background, theme.muted_foreground)
    };
    Button::new(id.into())
        .label(label)
        .selected(chosen)
        .bg(fill)
        .text_color(text)
}

/// A menu item drawn as its label and found by `id`, in `error` when it destroys something.
fn menu_item(id: SharedString, label: &'static str, destroys: bool) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        div()
            .id(id.clone())
            .test_support()
            .when(destroys, |item| item.text_color(cx.theme().danger))
            .child(label)
    })
    .accessibility_label(label)
}

/// A menu item's click handler that runs `action` on the settings view while it is open, with the
/// focus back in the view first, so a dialog `action` opens returns it there and Esc still leaves.
fn on_screen(
    this: &WeakEntity<SettingsScreen>,
    action: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, window, cx| {
        this.update(cx, |this, cx| {
            this.focus.focus(window, cx);
            action(this, window, cx);
        })
        .ok();
    }
}

/// `control` under its 14/500 label, 8 px above it.
fn labelled(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .w_full()
        .gap(cx.theme().spacing_tokens().sm)
        .child(div().text_role(TextRole::Label).child(label.into()))
        .child(control)
}

/// `text`, a fingerprint or key, in monospace.
fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.into())
}

/// A fingerprint in monospace, grouped in fours, five groups to a line as OpenPGP tools show one.
pub(crate) fn fingerprint(fingerprint: &str, cx: &App) -> Div {
    let spaced = spaced(fingerprint);
    let groups: Vec<&str> = spaced.split(' ').collect();
    v_flex().children(groups.chunks(5).map(|line| mono(line.join(" "), cx)))
}

/// What a key of the user's can't do for new mail, if anything.
fn key_note(key: &PublicKey) -> Option<&'static str> {
    match (
        usable(key, PublicKey::signs_for),
        usable(key, PublicKey::encrypts_for),
    ) {
        (true, true) => None,
        (true, false) => Some("Can sign new mail but not encrypt it."),
        (false, true) => Some("Can encrypt new mail but not sign it."),
        (false, false) => Some("Can't be used for new mail. Kept to open old mail."),
    }
}

/// An address that `lacks` a key to sign or encrypt with, and a way to generate one.
fn generate_field(owner: Address, lacks: &'static str, this: &WeakEntity<SettingsScreen>) -> Field {
    let this = this.clone();
    let id = SharedString::from(format!("generate-key-{}", owner.email));
    Field::new(owner.email.clone()).description(lacks).control(
        Button::new(id)
            .outline()
            .label("Generate key")
            .on_click(move |_, _, cx| {
                this.update(cx, |this, cx| this.generate(&owner, cx)).ok();
            }),
    )
}

/// A key of the user's, to export or copy, with a `note` on what it can't do. `id` names its buttons.
fn key_field(
    title: String,
    id: &str,
    key: &PublicKey,
    note: Option<&'static str>,
    this: &WeakEntity<SettingsScreen>,
    cx: &App,
) -> Field {
    let key = key.clone();
    let (on_export, on_copy, exported) = (this.clone(), this.clone(), key.clone());
    let description = fingerprint(&key.fingerprint().0, cx).children(note);
    Field::new(title).description(description).control(
        h_flex()
            .gap(cx.theme().spacing_tokens().sm)
            .child(
                Button::new(SharedString::from(format!("export-key-{id}")))
                    .outline()
                    .label("Export secret key")
                    .on_click(move |_, window, cx| {
                        on_export
                            .update(cx, |this, cx| this.start_export(&exported, window, cx))
                            .ok();
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("copy-key-{id}")))
                    .outline()
                    .label("Copy public key")
                    .on_click(move |_, _, cx| {
                        let armored = key.to_armored().map_err(|error| error.to_string());
                        on_copy.update(cx, |this, cx| this.copy(armored, cx)).ok();
                    }),
            ),
    )
}

/// Contacts' keys, listed virtually: Autocrypt keeps one for every sender that offers a key.
fn contact_list(
    keys: Rc<[ContactKey]>,
    loading: bool,
    this: &WeakEntity<SettingsScreen>,
    cx: &App,
) -> AnyElement {
    let this = this.clone();
    contacts_list(
        "contact-keys",
        keys,
        loading,
        "No contacts' keys yet.",
        move |key, cx| {
            let theme = cx.theme();
            let space = theme.spacing_tokens();
            let (email, this) = (key.email.clone(), this.clone());
            let (decided, on_decide) = (email.clone(), this.clone());
            let description = h_flex()
                .min_w_0()
                .overflow_hidden()
                .gap(space.xs)
                .child(mono(spaced(&key.fingerprint.0), cx))
                .child(format!("\u{b7} {}", origin_label(key.origin)))
                .when_some(key.pending.as_ref(), |line, pending| {
                    line.child("\u{b7} Mail offered a new key:")
                        .child(mono(spaced(&pending.0), cx))
                });
            let pending = key.pending.is_some().then(|| {
                let decide = |use_it: bool, label: &'static str| {
                    let (email, this) = (email.clone(), this.clone());
                    let id = if use_it { "use" } else { "dismiss" };
                    Button::new(SharedString::from(format!("{id}-pending-key-{email}")))
                        .outline()
                        .small()
                        .label(label)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.decide_pending_key(&email, use_it, cx))
                                .ok();
                        })
                };
                [decide(true, "Use new key"), decide(false, "Keep this key")]
            });
            let acceptance = ButtonGroup::new(SharedString::from(format!("acceptance-{email}")))
                .outline()
                .small()
                .children(Acceptance::ALL.iter().map(|acceptance| {
                    let (acceptance, decided, on_decide) = (*acceptance, decided.clone(), on_decide.clone());
                    segment(
                        format!("{}-{email}", acceptance.key()),
                        acceptance_label(acceptance),
                        acceptance == key.acceptance,
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        on_decide
                            .update(cx, |this, cx| this.set_acceptance(&decided, acceptance, cx))
                            .ok();
                    })
                }));
            (
                key.email.clone(),
                description.into_any_element(),
                h_flex()
                    .flex_none()
                    .gap(space.sm)
                    .children(pending.into_iter().flatten())
                    .child(acceptance)
                    .child(
                        Button::new(SharedString::from(format!("copy-key-{email}")))
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Copy))
                            .accessibility_label("Copy public key")
                            .tooltip("Copy public key")
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| this.copy_contact_key(&email, cx)).ok();
                            }),
                    )
                    .into_any_element(),
            )
        },
        cx,
    )
}

/// `items` listed virtually, each as an address over a description beside its controls, or
/// `empty` once loaded with none.
fn contacts_list<T: 'static>(
    id: &'static str,
    items: Rc<[T]>,
    loading: bool,
    empty: &'static str,
    row: impl Fn(&T, &App) -> (String, AnyElement, AnyElement) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    if items.is_empty() {
        return div()
            .text_role(TextRole::Chrome)
            .text_color(theme.muted_foreground)
            .when(!loading, |list| list.child(empty))
            .into_any_element();
    }
    uniform_list(id, items.len(), move |range, _, cx| {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        items[range]
            .iter()
            .map(|item| {
                let (email, description, trailing) = row(item, cx);
                v_flex()
                    .w_full()
                    .py(space.xs)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .gap(space.sm)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_role(TextRole::Label)
                                    .truncate()
                                    .child(email),
                            )
                            .child(trailing),
                    )
                    .child(
                        div()
                            .w_full()
                            .overflow_hidden()
                            .text_role(TextRole::Meta)
                            .text_color(theme.muted_foreground)
                            .child(description),
                    )
            })
            .collect()
    })
    .with_sizing_behavior(ListSizingBehavior::Infer)
    .w_full()
    .max_h(theme::contact_keys_height())
    .into_any_element()
}

fn tool_label(tool: AgentTool) -> &'static str {
    match tool {
        AgentTool::MarkRead => "Mark as read",
        AgentTool::MarkUnread => "Mark as unread",
        AgentTool::Flag => "Flag",
        AgentTool::Unflag => "Remove flags",
        AgentTool::Move => "Move and archive",
        AgentTool::AddKeyword => "Add keywords",
        AgentTool::RemoveKeyword => "Remove keywords",
        AgentTool::Trash => "Move to Trash",
    }
}

fn acceptance_label(acceptance: Acceptance) -> &'static str {
    match acceptance {
        Acceptance::Undecided => "Undecided",
        Acceptance::Rejected => "Rejected",
        Acceptance::Accepted => "Accepted",
        Acceptance::Verified => "Verified",
    }
}

/// Looks up the key of an address typed in, online.
fn find_form(find: &Entity<InputState>, finding: bool, cx: &Context<SettingsScreen>) -> Div {
    let space = cx.theme().spacing_tokens();
    labelled(
        "Find a key online",
        h_flex()
            .w_full()
            .gap(space.sm)
            .child(
                div()
                    .id("find-key-address")
                    .test_support()
                    .flex_1()
                    .child(Input::new(find).min_h(theme::form_control_height())),
            )
            .child(
                Button::new("find-key")
                    .outline()
                    .label(if finding { "Finding\u{2026}" } else { "Find key" })
                    .disabled(finding)
                    .on_click(cx.listener(|this, _, _, cx| this.find_key(cx))),
            ),
        cx,
    )
}

/// The Cancel and confirm buttons that end an inline form.
fn form_buttons(
    (id, confirm): (&'static str, &'static str),
    busy: Option<&'static str>,
    on_cancel: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
    on_confirm: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
    cx: &Context<SettingsScreen>,
) -> Div {
    h_flex()
        .justify_end()
        .gap(cx.theme().spacing_tokens().sm)
        .child(
            Button::new(SharedString::from(format!("cancel-{id}")))
                .ghost()
                .label("Cancel")
                .disabled(busy.is_some())
                .on_click(cx.listener(move |this, _, window, cx| on_cancel(this, window, cx))),
        )
        .child(
            Button::new(SharedString::from(format!("finish-{id}")))
                .primary()
                .label(busy.unwrap_or(confirm))
                .disabled(busy.is_some())
                .on_click(cx.listener(move |this, _, window, cx| on_confirm(this, window, cx))),
        )
}

fn import_form(import: &Import, cx: &Context<SettingsScreen>) -> Div {
    let space = cx.theme().spacing_tokens();
    v_flex()
        .w_full()
        .gap(space.lg)
        .child(labelled(
            "Armored public or secret key",
            div()
                .id("import-key-text")
                .test_support()
                .w_full()
                .h(theme::quote_height())
                .child(Textarea::new(&import.key).h_full()),
            cx,
        ))
        .child(labelled(
            "Passphrase",
            div().id("import-key-passphrase").test_support().w_full().child(
                Input::new(&import.passphrase)
                    .mask_toggle()
                    .min_h(theme::form_control_height()),
            ),
            cx,
        ))
        .child(form_buttons(
            ("import", "Import"),
            import.importing.is_some().then_some("Importing\u{2026}"),
            |this, window, cx| {
                this.import = None;
                this.focus.focus(window, cx);
                cx.notify();
            },
            SettingsScreen::finish_import,
            cx,
        ))
}

fn export_form(export: &Export, cx: &Context<SettingsScreen>) -> Div {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .gap(theme.spacing_tokens().lg)
        .child(
            v_flex()
                .child(
                    div()
                        .text_role(TextRole::Label)
                        .child(format!("Export the secret key of {}", export.email)),
                )
                .child(
                    div()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child("Anyone with the file and its passphrase can read your mail and sign as you."),
                ),
        )
        .child(labelled(
            "Passphrase",
            div().id("export-key-passphrase").test_support().w_full().child(
                Input::new(&export.passphrase)
                    .mask_toggle()
                    .min_h(theme::form_control_height()),
            ),
            cx,
        ))
        .child(form_buttons(
            ("export", "Save\u{2026}"),
            export.exporting.is_some().then_some("Saving\u{2026}"),
            |this, window, cx| {
                this.export = None;
                this.focus.focus(window, cx);
                cx.notify();
            },
            SettingsScreen::finish_export,
            cx,
        ))
}

/// A certificate to remove.
#[derive(Clone)]
enum Removed {
    /// One of the user's own, by fingerprint.
    Own(String),
    /// A correspondent's, by address.
    Contact(String),
}

/// Who `cert` is for, who issued it and until when.
fn certificate_description(cert: &Certificate) -> String {
    let expires = jiff::Timestamp::try_from(cert.not_after())
        .map_or_default(|time| time.strftime("%-d %b %Y").to_string());
    format!(
        "{} · issued by {} · expires {expires}",
        cert.name(),
        cert.issuer()
    )
}

fn remove_certificate_button(
    cert: &Certificate,
    removed: Removed,
    this: WeakEntity<SettingsScreen>,
) -> Button {
    Button::new(SharedString::from(format!(
        "remove-certificate-{}",
        cert.fingerprint()
    )))
    .outline()
    .small()
    .label("Remove")
    .on_click(move |_, window, cx| {
        this.update(cx, |this, cx| match removed {
            Removed::Own(_) => this.confirm_remove_certificate(removed.clone(), window, cx),
            Removed::Contact(_) => this.remove_certificate(&removed, cx),
        })
        .ok();
    })
}

/// Contacts' certificates, listed virtually: one is kept for every sender whose signed mail
/// checks out.
fn contact_certificate_list(
    certificates: Rc<[(String, Certificate)]>,
    loading: bool,
    this: WeakEntity<SettingsScreen>,
    cx: &App,
) -> AnyElement {
    contacts_list(
        "contact-certificates",
        certificates,
        loading,
        "No contacts' certificates yet.",
        move |(email, cert), _| {
            (
                email.clone(),
                certificate_description(cert).into_any_element(),
                remove_certificate_button(cert, Removed::Contact(email.clone()), this.clone())
                    .into_any_element(),
            )
        },
        cx,
    )
}

fn pkcs12_form(import: &Pkcs12Import, cx: &Context<SettingsScreen>) -> Div {
    let file = import.path.file_name().map_or_else(
        || import.path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    v_flex()
        .w_full()
        .gap(cx.theme().spacing_tokens().lg)
        .child(labelled(
            format!("Password of {file}"),
            div().id("pkcs12-password").test_support().w_full().child(
                Input::new(&import.password)
                    .mask_toggle()
                    .min_h(theme::form_control_height()),
            ),
            cx,
        ))
        .child(form_buttons(
            ("pkcs12", "Import"),
            import.importing.is_some().then_some("Importing\u{2026}"),
            |this, window, cx| {
                this.pkcs12 = None;
                this.focus.focus(window, cx);
                cx.notify();
            },
            SettingsScreen::finish_pkcs12,
            cx,
        ))
}

/// A fingerprint in groups of four, as people read them out.
fn spaced(fingerprint: &str) -> String {
    fingerprint
        .as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Render for SettingsScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = match self.area {
            Area::Accounts => self.accounts(cx),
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
            .p(space.xl)
            .text_color(theme.foreground)
            .child(
                v_flex()
                    .w_full()
                    .max_w(theme::settings_label_width() + space.xl + theme::settings_panel_width())
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .pb(space.xl)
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
    fn settings_text_names_merle_and_its_mcp_binary() {
        let source = include_str!("settings.rs");
        let old = concat!("rust", "-mail");
        let shown = source
            .lines()
            .filter(|line| line.contains(old) && line.contains('"'));
        assert_eq!(shown.count(), 0);
        assert!(source.contains("Agents connect with merle-mcp"));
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

    /// `scripts/ui/settings.txt` names its screenshots `settings-<step>-<area>-<appearance>.png`.
    #[test]
    fn the_settings_flow_shoots_every_area_in_light_and_dark() {
        let flow = include_str!("../../../scripts/ui/settings.txt");
        let shots: Vec<&str> = flow
            .lines()
            .filter_map(|line| line.strip_prefix("screenshot "))
            .collect();
        let missing: Vec<String> = Area::ALL
            .iter()
            .flat_map(|area| {
                ["light", "dark"]
                    .map(|appearance| format!("-{}-{appearance}.png", area.label().to_lowercase()))
            })
            .filter(|suffix| !shots.iter().any(|shot| shot.ends_with(suffix.as_str())))
            .collect();
        assert!(missing.is_empty(), "no screenshot ending {missing:?}");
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
