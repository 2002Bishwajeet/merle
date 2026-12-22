//! The settings screen (#26): accounts, appearance, notifications, encryption keys, what agents
//! may do, and about. Every change applies at once and is kept in the store; the notification
//! switches are the tray menu's, kept with the notification queue (#22).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use engine::{
    Accent, Acceptance, Account, AccountId, Address, AgentTool, Appearance, DEFAULT_MAX_BODY, Density,
    Settings, TlsMode, is_valid_email,
};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings as SettingsPanel,
};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Global, InteractiveElement as _, IntoElement, KeyBinding, ListSizingBehavior,
    ParentElement as _, PathPromptOptions, Render, SharedString, Styled as _, Task, TestSupportExt as _,
    WeakEntity, Window, actions, div, prelude::FluentBuilder as _, uniform_list,
};
use mail_pgp::{Fingerprint, PublicKey};
use mail_smime::Certificate;

use crate::agents;
use crate::attachments::download_dir;
use crate::desktop;
use crate::mail::Mail;
use crate::openpgp::{ContactKey, origin_label};
use crate::theme::{self, StyledText as _, TextRole};
use crate::update;

actions!(settings, [CloseSettings]);

const KEY_CONTEXT: &str = "Settings";
const MIB: u64 = 1024 * 1024;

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
        let mut screen = Self {
            mail,
            focus,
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
        };
        screen.reload_keys(cx);
        screen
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
                .title(format!("Remove {label}?"))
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
                .ok_text("Rename")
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
        change(&self.mail, cx, |settings| {
            settings.agents.allow_recipient(&email, true);
        });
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
        if let Err(error) = self
            .mail
            .update(cx, |mail, _| mail.set_acceptance(email, acceptance))
        {
            self.keys_note = Some((error.into(), true));
        }
        self.reload_keys(cx);
        cx.notify();
    }

    fn decide_pending_key(&mut self, email: &str, use_it: bool, cx: &mut Context<Self>) {
        if let Err(error) = self
            .mail
            .update(cx, |mail, _| mail.decide_pending_key(email, use_it))
        {
            self.keys_note = Some((error.into(), true));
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

    /// The S/MIME groups of the Encryption page: the user's certificates and their import, and
    /// correspondents' certificates.
    fn smime_groups(&self, cx: &Context<Self>) -> (SettingGroup, SettingGroup) {
        let this = cx.entity().downgrade();
        let mut own = SettingGroup::new().title("S/MIME certificates").description(
            "Your certificates' private keys stay in the encrypted mail store on this computer. \
             With a certificate and no OpenPGP key for an address, Sign and Encrypt use S/MIME.",
        );
        for cert in &self.certificates {
            own = own.item(certificate_item(
                cert.emails().join(", "),
                cert,
                Removed::Own(cert.fingerprint()),
                this.clone(),
            ));
        }
        own = own.item(match &self.pkcs12 {
            Some(import) => pkcs12_form(import, this.clone()),
            None => {
                let this = this.clone();
                SettingItem::render(move |_, _, _| {
                    let this = this.clone();
                    h_flex().child(
                        Button::new("import-pkcs12")
                            .outline()
                            .small()
                            .label("Import certificate (.p12)…")
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.choose_pkcs12(window, cx)).ok();
                            }),
                    )
                })
            }
        });
        let contacts = SettingGroup::new()
            .title("Contacts' certificates")
            .description(
                "Kept from signed mail whose certificate a trusted authority issued, to encrypt to the sender.",
            )
            .item(contact_certificate_list(
                self.contact_certificates.clone(),
                self.loading_contacts.is_some(),
                this,
            ));
        (own, contacts)
    }

    fn accounts_page(&self, cx: &Context<Self>) -> SettingPage {
        let this = cx.entity().downgrade();
        let mail = self.mail.read(cx);
        let groups = mail
            .accounts()
            .iter()
            .map(|state| {
                let id = state.account.id;
                let label: SharedString = state.label().into();
                let email: SharedString = state.email().into();
                let name: SharedString = state.account.name.clone().unwrap_or_default().into();
                let [imap, smtp] = server_lines(&state.account).map(SharedString::from);
                let status: SharedString = state
                    .status_line()
                    .unwrap_or_else(|| "Up to date.".to_owned())
                    .into();
                let check: Option<(SharedString, bool)> = match self.checks.get(&id) {
                    Some(Check::Running) => Some(("Connecting…".into(), false)),
                    Some(Check::Passed) => Some(("Connected. The server accepted the login.".into(), false)),
                    Some(Check::Failed(error)) => Some((error.clone(), true)),
                    None => None,
                };
                let testing = matches!(self.checks.get(&id), Some(Check::Running));
                let this = this.clone();
                SettingGroup::new()
                    .title(label.clone())
                    .item(SettingItem::render(move |_, _, cx| {
                        let theme = cx.theme();
                        let space = theme.spacing_tokens();
                        let (on_test, on_edit, on_remove) = (this.clone(), this.clone(), this.clone());
                        let on_rename = this.clone();
                        let (label, named) = (label.clone(), (name.clone(), email.clone()));
                        v_flex()
                            .w_full()
                            .gap(space.sm)
                            .when(!name.is_empty(), |column| {
                                column.child(div().text_role(TextRole::Chrome).child(email.clone()))
                            })
                            .child(div().text_role(TextRole::Chrome).child(imap.clone()))
                            .child(div().text_role(TextRole::Chrome).child(smtp.clone()))
                            .child(
                                div()
                                    .text_role(TextRole::Chrome)
                                    .text_color(theme.muted_foreground)
                                    .child(status.clone()),
                            )
                            .when_some(check.clone(), |column, (line, failed)| {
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
                            })
                            .child(
                                h_flex()
                                    .gap(space.sm)
                                    .child(
                                        Button::new(SharedString::from(format!("test-account-{}", id.0)))
                                            .outline()
                                            .small()
                                            .label("Test connection")
                                            .disabled(testing)
                                            .on_click(move |_, _, cx| {
                                                on_test.update(cx, |this, cx| this.check(id, cx)).ok();
                                            }),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("edit-account-{}", id.0)))
                                            .outline()
                                            .small()
                                            .label("Edit")
                                            .on_click(move |_, _, cx| {
                                                on_edit
                                                    .update(cx, |_, cx| {
                                                        cx.emit(SettingsEvent::EditAccount(id));
                                                    })
                                                    .ok();
                                            }),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("rename-account-{}", id.0)))
                                            .outline()
                                            .small()
                                            .label("Rename")
                                            .on_click(move |_, window, cx| {
                                                let named = named.clone();
                                                on_rename
                                                    .update(cx, |this, cx| {
                                                        this.ask_name(id, named, window, cx);
                                                    })
                                                    .ok();
                                            }),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("remove-account-{}", id.0)))
                                            .ghost()
                                            .small()
                                            .label("Remove")
                                            .on_click(move |_, window, cx| {
                                                let label = label.clone();
                                                on_remove
                                                    .update(cx, |this, cx| {
                                                        this.confirm_remove(id, label, window, cx);
                                                    })
                                                    .ok();
                                            }),
                                    ),
                            )
                    }))
            })
            .collect::<Vec<_>>();
        let add = SettingGroup::new().item(SettingItem::render(move |_, _, _| {
            let this = this.clone();
            h_flex().child(
                Button::new("settings-add-account")
                    .outline()
                    .small()
                    .label("Add account")
                    .on_click(move |_, _, cx| {
                        this.update(cx, |_, cx| cx.emit(SettingsEvent::AddAccount)).ok();
                    }),
            )
        }));
        let mail = self.mail.clone();
        let max_body = |bytes: u64, label: &'static str| Choice {
            id: format!("max-body-{bytes}"),
            label,
            chosen: Rc::new(move |settings| settings.max_body == bytes),
            choose: Rc::new(move |settings| settings.max_body = bytes),
        };
        let choices = vec![
            max_body(10 * MIB, "10 MB"),
            max_body(DEFAULT_MAX_BODY, "50 MB"),
            max_body(200 * MIB, "200 MB"),
            max_body(u64::MAX, "Any size"),
        ];
        let downloads = SettingGroup::new().item(
            SettingItem::new(
                "Download messages up to",
                SettingField::render(move |_, _, cx| choose(&mail, choices.clone(), cx)),
            )
            .description("A larger message waits in the reader until you download it."),
        );
        SettingPage::new("Accounts")
            .description("The accounts Merle syncs. Passwords stay in the system keyring.")
            .groups(groups)
            .group(add)
            .group(downloads)
    }

    fn appearance_page(&self) -> SettingPage {
        let mail = self.mail.clone();
        let item = |title: &str, description: &str, choices: Vec<Choice>| {
            let mail = mail.clone();
            SettingItem::new(
                title.to_owned(),
                SettingField::render(move |_, _, cx| choose(&mail, choices.clone(), cx)),
            )
            .description(description.to_owned())
        };
        let appearance = |value: Appearance, label: &'static str| Choice {
            id: format!("appearance-{}", value.key()),
            label,
            chosen: Rc::new(move |settings| settings.appearance == value),
            choose: Rc::new(move |settings| settings.appearance = value),
        };
        let density = |value: Density, label: &'static str| Choice {
            id: format!("density-{}", value.key()),
            label,
            chosen: Rc::new(move |settings| settings.density == value),
            choose: Rc::new(move |settings| settings.density = value),
        };
        let accent = |value: Accent, label: &'static str| Choice {
            id: format!("accent-{}", value.key()),
            label,
            chosen: Rc::new(move |settings| settings.accent == value),
            choose: Rc::new(move |settings| settings.accent = value),
        };
        SettingPage::new("Appearance").group(
            SettingGroup::new()
                .item(item(
                    "Theme",
                    "Light, dark, dusk with more separation between surfaces, or light or dark as the system has it.",
                    vec![
                        appearance(Appearance::System, "System"),
                        appearance(Appearance::Light, "Light"),
                        appearance(Appearance::Dark, "Dark"),
                        appearance(Appearance::Dusk, "Dusk"),
                    ],
                ))
                .item(item(
                    "Density",
                    "Comfortable shows the subject under the sender; compact fits more messages.",
                    vec![
                        density(Density::Comfortable, "Comfortable"),
                        density(Density::Compact, "Compact"),
                    ],
                ))
                .item(item(
                    "Accent",
                    "For the unread dot and the main button.",
                    vec![
                        accent(Accent::Blue, "Blue"),
                        accent(Accent::Green, "Green"),
                        accent(Accent::Orange, "Orange"),
                    ],
                )),
        )
    }

    fn notifications_page(&self) -> SettingPage {
        SettingPage::new("Notifications").group(
            SettingGroup::new()
                .item(
                    SettingItem::new(
                        "New mail",
                        SettingField::render(|_, _, cx| {
                            Switch::new("notify-new-mail")
                                .checked(desktop::notifies(cx))
                                .on_click(|on, _, cx| desktop::set_notifies(*on, cx))
                        }),
                    )
                    .description("Show a notification when mail arrives in an Inbox."),
                )
                .item(
                    SettingItem::new(
                        "Keep running in the tray",
                        SettingField::render(|_, _, cx| {
                            Switch::new("keep-running")
                                .checked(desktop::wants_to_keep_running(cx))
                                .on_click(|on, _, cx| desktop::set_keep_running(*on, cx))
                        }),
                    )
                    .description("Closing the window leaves Merle syncing and notifying."),
                ),
        )
    }

    fn compose_page(&self) -> SettingPage {
        let mail = self.mail.clone();
        SettingPage::new("Compose").group(
            SettingGroup::new().item(
                SettingItem::new(
                    "Plain text",
                    SettingField::render(move |_, _, cx| {
                        let mail = mail.clone();
                        Switch::new("plain-text-default")
                            .checked(mail.read(cx).settings().compose_plain)
                            .on_click(move |on, _, cx| {
                                change(&mail, cx, |settings| settings.compose_plain = *on);
                            })
                    }),
                )
                .description("Write new messages without formatting. Each message can still switch."),
            ),
        )
    }

    fn encryption_page(&self, cx: &Context<Self>) -> SettingPage {
        let this = cx.entity().downgrade();
        let owners: Vec<Address> = self
            .mail
            .read(cx)
            .accounts()
            .iter()
            .map(|state| state.account.identities.default_identity().address())
            .collect();
        let mut keys = SettingGroup::new()
            .title("Keys")
            .description("Your secret keys stay in the encrypted mail store on this computer.");
        for owner in &owners {
            let key = self
                .keys
                .iter()
                .find(|key| key.emails().contains(&owner.email.to_lowercase()));
            keys = keys.item(key_item(
                owner.email.clone(),
                key.cloned(),
                Some(owner.clone()),
                this.clone(),
            ));
        }
        for key in &self.keys {
            let owned = owners
                .iter()
                .any(|owner| key.emails().contains(&owner.email.to_lowercase()));
            if !owned {
                let emails = key.emails().join(", ");
                keys = keys.item(key_item(emails, Some(key.clone()), None, this.clone()));
            }
        }
        if let Some(export) = &self.export {
            keys = keys.item(export_form(export, this.clone()));
        }
        let contacts = SettingGroup::new()
            .title("Contacts' keys")
            .description("Used to encrypt to people and check their signatures. Imported here, collected from mail that offers one in its Autocrypt header, or found online. A key found online is used once you accept it; verify it when you have compared its fingerprint with its owner.")
            .item(contact_list(
                self.contact_keys.clone(),
                self.loading_contacts.is_some(),
                this.clone(),
            ))
            .item(find_form(&self.find, self.finding.is_some(), this.clone()));
        let import = match &self.import {
            Some(import) => import_form(import, this),
            None => SettingItem::render(move |_, _, _| {
                let this = this.clone();
                h_flex().child(
                    Button::new("import-key")
                        .outline()
                        .small()
                        .label("Import key")
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.start_import(window, cx)).ok();
                        }),
                )
            }),
        };
        keys = keys.item(import);
        if let Some((note, failed)) = self.keys_note.clone() {
            keys = keys.item(SettingItem::render(move |_, _, cx| {
                let theme = cx.theme();
                div()
                    .id("keys-note")
                    .test_support()
                    .text_role(TextRole::Chrome)
                    .text_color(if failed {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(note.clone())
            }));
        }
        let mail = self.mail.clone();
        let finds = mail.clone();
        let (certificates, contact_certificates) = self.smime_groups(cx);
        SettingPage::new("Encryption")
            .group(keys)
            .group(contacts)
            .group(certificates)
            .group(contact_certificates)
            .group(
                SettingGroup::new()
                    .title("Sending")
                    .item(
                    SettingItem::new(
                        "Encrypt automatically",
                        SettingField::render(move |_, _, cx| {
                            let mail = mail.clone();
                            Switch::new("auto-encrypt")
                                .checked(mail.read(cx).settings().auto_encrypt)
                                .on_click(move |on, _, cx| {
                                    change(&mail, cx, |settings| settings.auto_encrypt = *on);
                                })
                        }),
                    )
                    .description("Encrypt and sign a message when every recipient's key is known."),
                )
                .item(
                    SettingItem::new(
                        "Find recipients' keys",
                        SettingField::render(move |_, _, cx| {
                            let mail = finds.clone();
                            Switch::new("find-keys")
                                .checked(mail.read(cx).settings().find_keys)
                                .on_click(move |on, _, cx| {
                                    change(&mail, cx, |settings| settings.find_keys = *on);
                                })
                        }),
                    )
                    .description("When you add a recipient without a key, look it up on their domain (Web Key Directory), then on keys.openpgp.org, at most once a day. Only that address is sent."),
                ),
            )
    }

    fn agents_page(&self, cx: &Context<Self>) -> SettingPage {
        let mail = self.mail.clone();
        let switch = |id: String,
                      on: fn(&Settings) -> bool,
                      set: fn(&mut Settings, bool),
                      enabled: fn(&Settings) -> bool| {
            let mail = mail.clone();
            SettingField::render(move |_, _, cx| {
                let mail = mail.clone();
                let settings = mail.read(cx).settings();
                Switch::new(SharedString::from(id.clone()))
                    .checked(on(settings))
                    .disabled(!enabled(settings))
                    .on_click(move |value, _, cx| change(&mail, cx, |settings| set(settings, *value)))
            })
        };
        let access = SettingGroup::new()
            .item(
                SettingItem::new(
                    "Let agents use Merle",
                    switch(
                        "agents-enabled".into(),
                        |settings| settings.agents.enabled,
                        |settings, on| settings.agents.enabled = on,
                        |_| true,
                    ),
                )
                .description(
                    "Agents connect with merle-mcp and see only what you allow here. Every call is logged.",
                ),
            )
            .item(
                SettingItem::new(
                    "Agents may ask to send mail",
                    switch(
                        "agents-send".into(),
                        |settings| settings.agents.send_with_approval,
                        |settings, on| settings.agents.send_with_approval = on,
                        |settings| settings.agents.enabled,
                    ),
                )
                .description("You approve each message in Merle before it goes."),
            )
            .item(
                SettingItem::new(
                    "Agents may attach programs and scripts",
                    switch(
                        "agents-executables".into(),
                        |settings| settings.agents.executable_attachments,
                        |settings, on| settings.agents.executable_attachments = on,
                        |settings| settings.agents.enabled,
                    ),
                )
                .description(
                    "Files such as .exe, .js or .sh, which run when opened. Off, agents can't attach them.",
                ),
            );
        let mail_state = self.mail.read(cx);
        let accounts = mail_state.accounts().iter().map(|state| {
            let id = state.account.id;
            let mailboxes: Vec<(String, Option<engine::MailboxRole>)> = mail_state
                .store()
                .mailboxes(id)
                .unwrap_or_default()
                .into_iter()
                .map(|(_, mailbox)| (mailbox.name, mailbox.role))
                .collect();
            let (visible, decrypt, folders, tools) =
                (self.mail.clone(), self.mail.clone(), self.mail.clone(), self.mail.clone());
            SettingGroup::new()
                .title(state.label())
                .item(
                    SettingItem::new(
                        "Visible to agents",
                        SettingField::render(move |_, _, cx| {
                            let mail = visible.clone();
                            let agents = &mail.read(cx).settings().agents;
                            Switch::new(SharedString::from(format!("agents-account-{}", id.0)))
                                .checked(agents.sees_account(id))
                                .disabled(!agents.enabled)
                                .on_click(move |on, _, cx| {
                                    change(&mail, cx, |settings| settings.agents.show_account(id, *on));
                                })
                        }),
                    ),
                )
                .item(
                    SettingItem::new(
                        "Read encrypted mail",
                        SettingField::render(move |_, _, cx| {
                            let mail = decrypt.clone();
                            let agents = &mail.read(cx).settings().agents;
                            Switch::new(SharedString::from(format!("agents-decrypt-{}", id.0)))
                                .checked(agents.decrypts(id))
                                .disabled(!agents.sees_account(id))
                                .on_click(move |on, _, cx| {
                                    change(&mail, cx, |settings| settings.agents.allow_decryption(id, *on));
                                })
                        }),
                    )
                    .description("Agents see this account's encrypted mail decrypted. Off, they see that it is encrypted."),
                )
                .item(
                    SettingItem::new(
                        "Folders",
                        SettingField::render(move |_, _, cx| {
                            let agents = folders.read(cx).settings().agents.clone();
                            v_flex()
                                .items_start()
                                .gap(cx.theme().spacing_tokens().xs)
                                .children(mailboxes.iter().map(|(name, role)| {
                                    let (mail, name, role) = (folders.clone(), name.clone(), *role);
                                    Checkbox::new(SharedString::from(format!("agents-folder-{}-{name}", id.0)))
                                        .label(role.map_or_else(
                                            || name.clone(),
                                            |role| crate::inbox::role_name(role).to_owned(),
                                        ))
                                        .checked(agents.sees_mailbox(id, &name, role))
                                        .disabled(!agents.sees_account(id))
                                        .on_click(move |on, _, cx| {
                                            change(&mail, cx, |settings| {
                                                settings.agents.show_mailbox(id, &name, *on);
                                            });
                                        })
                                }))
                        }),
                    )
                    .description("Junk and Trash are hidden unless you show them."),
                )
                .item(
                    SettingItem::new(
                        "Changes",
                        SettingField::render(move |_, _, cx| {
                            let agents = tools.read(cx).settings().agents.clone();
                            v_flex()
                                .items_start()
                                .gap(cx.theme().spacing_tokens().xs)
                                .children(AgentTool::ALL.iter().map(|&tool| {
                                    let mail = tools.clone();
                                    Checkbox::new(SharedString::from(format!("agents-tool-{}-{}", id.0, tool.key())))
                                        .label(tool_label(tool))
                                        .checked(agents.allows_tool(id, tool))
                                        .disabled(!agents.sees_account(id))
                                        .on_click(move |on, _, cx| {
                                            change(&mail, cx, |settings| settings.agents.allow_tool(id, tool, *on));
                                        })
                                }))
                        }),
                    )
                    .description(
                        "What agents may change in this account's mail. Each change is logged and can be undone; agents never delete mail.",
                    ),
                )
        });
        let allowlist = allowlist_group(&self.mail, &self.allow, cx.entity().downgrade());
        let lines = agents::activity(mail_state.store());
        let activity = SettingGroup::new().title("Activity").item(
            SettingItem::new(
                "Every call agents made",
                SettingField::render(move |_, _, cx| {
                    let theme = cx.theme();
                    let (space, muted) = (theme.spacing_tokens(), theme.muted_foreground);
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
                    v_flex()
                        .id("agent-activity")
                        .w_full()
                        .gap(space.md)
                        .when(lines.is_empty(), |list| {
                            list.child(div().text_color(muted).child("No agent has made a call yet."))
                        })
                        .children(rows)
                }),
            )
            .description(
                "Newest first, with the draft or send each one wrote. Agents can't read or change this log.",
            )
            .layout(Axis::Vertical),
        );
        SettingPage::new("Agents")
            .group(access)
            .group(allowlist)
            .groups(accounts)
            .group(activity)
    }

    fn about_page(&self, cx: &App) -> SettingPage {
        let database: SharedString = self.mail.read(cx).database().display().to_string().into();
        let text = |value: SharedString| SettingField::render(move |_, _, _| div().child(value.clone()));
        SettingPage::new("About")
            .group(
                SettingGroup::new()
                    .item(SettingItem::new(
                        "Version",
                        text(env!("CARGO_PKG_VERSION").into()),
                    ))
                    .item(
                        SettingItem::new("Licence", text("AGPL-3.0-or-later".into()))
                            .description("Merle is free software."),
                    )
                    .item(
                        SettingItem::new("Mail store", text(database))
                            .description("Encrypted with SQLCipher. Its key is in the system keyring."),
                    ),
            )
            .group(update::about_group(&self.mail, cx))
    }
}

/// One option of a set the user picks one of, as a radio button.
#[derive(Clone)]
struct Choice {
    id: String,
    label: &'static str,
    chosen: Rc<dyn Fn(&Settings) -> bool>,
    choose: Rc<dyn Fn(&mut Settings)>,
}

fn choose(mail: &Entity<Mail>, choices: Vec<Choice>, cx: &App) -> RadioGroup {
    let settings = mail.read(cx).settings();
    let selected = choices.iter().position(|choice| (choice.chosen)(settings));
    let group = choices.first().map_or_default(|choice| choice.id.clone());
    let mail = mail.clone();
    RadioGroup::horizontal(SharedString::from(format!("{group}-group")))
        .children(
            choices
                .iter()
                .map(|choice| Radio::new(SharedString::from(choice.id.clone())).label(choice.label)),
        )
        .selected_index(selected)
        .on_click(move |index: &usize, _, cx| {
            if let Some(choice) = choices.get(*index) {
                let choose = choice.choose.clone();
                change(&mail, cx, move |settings| choose(settings));
            }
        })
}

pub(crate) fn change(mail: &Entity<Mail>, cx: &mut App, change: impl FnOnce(&mut Settings)) {
    mail.update(cx, |mail, cx| {
        if let Err(error) = mail.change_settings(change, cx) {
            log::warn!("can't save the settings: {error}");
        }
    });
}

/// An address's key, to export or copy, with a way to generate one when there is none.
fn key_item(
    title: String,
    key: Option<PublicKey>,
    owner: Option<Address>,
    this: WeakEntity<SettingsScreen>,
) -> SettingItem {
    let fingerprint: SharedString = key
        .as_ref()
        .map_or_else(|| "No key".to_owned(), |key| spaced(&key.fingerprint().0))
        .into();
    let id = owner
        .as_ref()
        .map_or_else(|| title.clone(), |owner| owner.email.clone());
    SettingItem::new(
        title,
        SettingField::render(move |_, _, cx| {
            let this = this.clone();
            match (&key, &owner) {
                (Some(key), _) => {
                    let (copied, exported) = (key.clone(), key.clone());
                    let on_export = this.clone();
                    h_flex()
                        .gap(cx.theme().spacing_tokens().sm)
                        .child(
                            Button::new(SharedString::from(format!("export-key-{id}")))
                                .outline()
                                .small()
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
                                .small()
                                .label("Copy public key")
                                .on_click(move |_, _, cx| {
                                    let armored = copied.to_armored().map_err(|error| error.to_string());
                                    this.update(cx, |this, cx| this.copy(armored, cx)).ok();
                                }),
                        )
                        .into_any_element()
                }
                (None, owner) => {
                    let owner = owner.clone();
                    Button::new(SharedString::from(format!("generate-key-{id}")))
                        .outline()
                        .small()
                        .label("Generate key")
                        .on_click(move |_, _, cx| {
                            if let Some(owner) = owner.clone() {
                                this.update(cx, |this, cx| this.generate(&owner, cx)).ok();
                            }
                        })
                        .into_any_element()
                }
            }
        }),
    )
    .description(fingerprint)
}

/// Contacts' keys, listed virtually: Autocrypt keeps one for every sender that offers a key.
fn contact_list(keys: Rc<[ContactKey]>, loading: bool, this: WeakEntity<SettingsScreen>) -> SettingItem {
    contacts_list(
        "contact-keys",
        keys,
        loading,
        "No contacts' keys yet.",
        move |key, cx| {
            let (email, this) = (key.email.clone(), this.clone());
            let (decided, on_decide) = (email.clone(), this.clone());
            let mut description = format!("{} · {}", spaced(&key.fingerprint.0), origin_label(key.origin));
            if let Some(pending) = &key.pending {
                description.push_str(&format!(" · Mail offered a new key: {}", spaced(&pending.0)));
            }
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
            (
                key.email.clone(),
                description,
                h_flex()
                    .flex_none()
                    .gap(cx.theme().spacing_tokens().sm)
                    .children(pending.into_iter().flatten())
                    .child(
                        RadioGroup::horizontal(SharedString::from(format!("acceptance-{email}")))
                            .children(Acceptance::ALL.iter().map(|acceptance| {
                                Radio::new(SharedString::from(format!("{}-{email}", acceptance.key())))
                                    .label(acceptance_label(*acceptance))
                            }))
                            .selected_index(Acceptance::ALL.iter().position(|a| *a == key.acceptance))
                            .on_click(move |index: &usize, _, cx| {
                                if let Some(acceptance) = Acceptance::ALL.get(*index) {
                                    on_decide
                                        .update(cx, |this, cx| {
                                            this.set_acceptance(&decided, *acceptance, cx);
                                        })
                                        .ok();
                                }
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("copy-key-{email}")))
                            .outline()
                            .small()
                            .label("Copy public key")
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| this.copy_contact_key(&email, cx)).ok();
                            }),
                    )
                    .into_any_element(),
            )
        },
    )
}

/// `items` listed virtually, each as an address over a description beside its controls, or
/// `empty` once loaded with none.
fn contacts_list<T: 'static>(
    id: &'static str,
    items: Rc<[T]>,
    loading: bool,
    empty: &'static str,
    row: impl Fn(&T, &App) -> (String, String, AnyElement) + 'static,
) -> SettingItem {
    let row = Rc::new(row);
    SettingItem::render(move |_, _, cx| {
        let theme = cx.theme();
        if items.is_empty() {
            return div()
                .text_role(TextRole::Chrome)
                .text_color(theme.muted_foreground)
                .when(!loading, |list| list.child(empty))
                .into_any_element();
        }
        let (items, row) = (items.clone(), row.clone());
        uniform_list(id, items.len(), move |range, _, cx| {
            let theme = cx.theme();
            let space = theme.spacing_tokens();
            items[range]
                .iter()
                .map(|item| {
                    let (email, description, trailing) = row(item, cx);
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap(space.sm)
                        .py(space.xs)
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().text_role(TextRole::Chrome).child(email))
                                .child(
                                    div()
                                        .text_role(TextRole::Meta)
                                        .text_color(theme.muted_foreground)
                                        .child(description),
                                ),
                        )
                        .child(trailing)
                })
                .collect()
        })
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .w_full()
        .max_h(theme::contact_keys_height())
        .into_any_element()
    })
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

/// The addresses agents may draft or send to (ADR-0008), which only the user adds or removes.
fn allowlist_group(
    mail: &Entity<Mail>,
    allow: &Entity<InputState>,
    this: WeakEntity<SettingsScreen>,
) -> SettingGroup {
    let (mail, allow) = (mail.clone(), allow.clone());
    SettingGroup::new()
        .title("Recipient allowlist")
        .description(
            "Agents may draft or send only to these addresses. Contacts and known senders are never added for you.",
        )
        .item(SettingItem::render(move |_, _, cx| {
            let this = this.clone();
            h_flex()
                .w_full()
                .gap(cx.theme().spacing_tokens().sm)
                .child(
                    div()
                        .id("agents-recipient-address")
                        .test_support()
                        .flex_1()
                        .child(Input::new(&allow)),
                )
                .child(
                    Button::new("agents-recipient-add")
                        .outline()
                        .small()
                        .label("Add")
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.allow_recipient(window, cx)).ok();
                        }),
                )
        }))
        .item(SettingItem::render(move |_, _, cx| {
            let recipients = mail.read(cx).settings().agents.recipients.clone();
            let theme = cx.theme();
            let (space, muted) = (theme.spacing_tokens(), theme.muted_foreground);
            v_flex()
                .id("agents-recipients")
                .w_full()
                .gap(space.xs)
                .when(recipients.is_empty(), |list| {
                    list.child(div().text_color(muted).child("No addresses yet: agents can't write to anyone."))
                })
                .children(recipients.into_iter().map(|email| {
                    let (mail, id) = (mail.clone(), SharedString::from(format!("agents-recipient-{email}")));
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(div().min_w_0().truncate().child(email.clone()))
                        .child(Button::new(id).ghost().small().label("Remove").on_click(move |_, _, cx| {
                            change(&mail, cx, |settings| settings.agents.allow_recipient(&email, false));
                        }))
                }))
        }))
}

/// Looks up the key of an address typed in, online.
fn find_form(find: &Entity<InputState>, finding: bool, this: WeakEntity<SettingsScreen>) -> SettingItem {
    let find = find.clone();
    SettingItem::render(move |_, _, cx| {
        let this = this.clone();
        h_flex()
            .w_full()
            .gap(cx.theme().spacing_tokens().sm)
            .child(
                div()
                    .id("find-key-address")
                    .test_support()
                    .flex_1()
                    .child(Input::new(&find)),
            )
            .child(
                Button::new("find-key")
                    .outline()
                    .small()
                    .label(if finding { "Finding…" } else { "Find key" })
                    .disabled(finding)
                    .on_click(move |_, _, cx| {
                        this.update(cx, SettingsScreen::find_key).ok();
                    }),
            )
    })
}

fn import_form(import: &Import, this: WeakEntity<SettingsScreen>) -> SettingItem {
    let (key, passphrase) = (import.key.clone(), import.passphrase.clone());
    let importing = import.importing.is_some();
    SettingItem::render(move |_, _, cx| {
        let space = cx.theme().spacing_tokens();
        let (on_import, on_cancel) = (this.clone(), this.clone());
        v_flex()
            .w_full()
            .gap(space.sm)
            .child(
                div()
                    .text_role(TextRole::Chrome)
                    .child("Armored public or secret key"),
            )
            .child(
                div()
                    .id("import-key-text")
                    .test_support()
                    .h(theme::quote_height())
                    .child(Textarea::new(&key).h_full()),
            )
            .child(div().text_role(TextRole::Chrome).child("Passphrase"))
            .child(
                div()
                    .id("import-key-passphrase")
                    .test_support()
                    .child(Input::new(&passphrase).mask_toggle()),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(space.sm)
                    .child(
                        Button::new("cancel-import")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .disabled(importing)
                            .on_click(move |_, window, cx| {
                                on_cancel
                                    .update(cx, |this, cx| {
                                        this.import = None;
                                        this.focus.focus(window, cx);
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new("finish-import")
                            .primary()
                            .small()
                            .label(if importing { "Importing…" } else { "Import" })
                            .disabled(importing)
                            .on_click(move |_, window, cx| {
                                on_import
                                    .update(cx, |this, cx| this.finish_import(window, cx))
                                    .ok();
                            }),
                    ),
            )
    })
}

fn export_form(export: &Export, this: WeakEntity<SettingsScreen>) -> SettingItem {
    let passphrase = export.passphrase.clone();
    let exporting = export.exporting.is_some();
    let title: SharedString = format!("Export the secret key of {}", export.email).into();
    SettingItem::render(move |_, _, cx| {
        let space = cx.theme().spacing_tokens();
        let (on_save, on_cancel) = (this.clone(), this.clone());
        v_flex()
            .w_full()
            .gap(space.sm)
            .child(div().text_role(TextRole::Chrome).child(title.clone()))
            .child(
                div()
                    .text_role(TextRole::Chrome)
                    .text_color(cx.theme().muted_foreground)
                    .child("Anyone with the file and its passphrase can read your mail and sign as you."),
            )
            .child(div().text_role(TextRole::Chrome).child("Passphrase"))
            .child(
                div()
                    .id("export-key-passphrase")
                    .test_support()
                    .child(Input::new(&passphrase).mask_toggle()),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(space.sm)
                    .child(
                        Button::new("cancel-export")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .disabled(exporting)
                            .on_click(move |_, window, cx| {
                                on_cancel
                                    .update(cx, |this, cx| {
                                        this.export = None;
                                        this.focus.focus(window, cx);
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new("finish-export")
                            .primary()
                            .small()
                            .label(if exporting { "Saving…" } else { "Save…" })
                            .disabled(exporting)
                            .on_click(move |_, window, cx| {
                                on_save.update(cx, |this, cx| this.finish_export(window, cx)).ok();
                            }),
                    ),
            )
    })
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

/// One of the user's certificates, and a way to remove it.
fn certificate_item(
    title: String,
    cert: &Certificate,
    removed: Removed,
    this: WeakEntity<SettingsScreen>,
) -> SettingItem {
    let (description, cert) = (certificate_description(cert), cert.clone());
    SettingItem::new(
        title,
        SettingField::render(move |_, _, _| remove_certificate_button(&cert, removed.clone(), this.clone())),
    )
    .description(description)
}

/// Contacts' certificates, listed virtually: one is kept for every sender whose signed mail
/// checks out.
fn contact_certificate_list(
    certificates: Rc<[(String, Certificate)]>,
    loading: bool,
    this: WeakEntity<SettingsScreen>,
) -> SettingItem {
    contacts_list(
        "contact-certificates",
        certificates,
        loading,
        "No contacts' certificates yet.",
        move |(email, cert), _| {
            (
                email.clone(),
                certificate_description(cert),
                remove_certificate_button(cert, Removed::Contact(email.clone()), this.clone())
                    .into_any_element(),
            )
        },
    )
}

fn pkcs12_form(import: &Pkcs12Import, this: WeakEntity<SettingsScreen>) -> SettingItem {
    let password = import.password.clone();
    let importing = import.importing.is_some();
    let title: SharedString = format!(
        "Password of {}",
        import.path.file_name().map_or_else(
            || import.path.display().to_string(),
            |name| name.to_string_lossy().into_owned()
        )
    )
    .into();
    SettingItem::render(move |_, _, cx| {
        let space = cx.theme().spacing_tokens();
        let (on_import, on_cancel) = (this.clone(), this.clone());
        v_flex()
            .w_full()
            .gap(space.sm)
            .child(div().text_role(TextRole::Chrome).child(title.clone()))
            .child(
                div()
                    .id("pkcs12-password")
                    .test_support()
                    .child(Input::new(&password).mask_toggle()),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(space.sm)
                    .child(
                        Button::new("cancel-pkcs12")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .disabled(importing)
                            .on_click(move |_, window, cx| {
                                on_cancel
                                    .update(cx, |this, cx| {
                                        this.pkcs12 = None;
                                        this.focus.focus(window, cx);
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                    )
                    .child(
                        Button::new("finish-pkcs12")
                            .primary()
                            .small()
                            .label(if importing { "Importing…" } else { "Import" })
                            .disabled(importing)
                            .on_click(move |_, window, cx| {
                                on_import
                                    .update(cx, |this, cx| this.finish_pkcs12(window, cx))
                                    .ok();
                            }),
                    ),
            )
    })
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
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let pages = [
            self.accounts_page(cx),
            self.appearance_page(),
            self.notifications_page(),
            self.compose_page(),
            self.encryption_page(cx),
            self.agents_page(cx),
            self.about_page(cx),
        ];
        v_flex()
            .id("settings")
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|_, _: &CloseSettings, _, cx| cx.emit(SettingsEvent::Close)))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .justify_between()
                    .px(space.lg)
                    .py(space.sm)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().text_role(TextRole::ViewTitle).child("Settings"))
                    .child(
                        Button::new("close-settings")
                            .ghost()
                            .small()
                            .label("Close")
                            .tooltip_with_action("Back to mail", &CloseSettings, Some(KEY_CONTEXT))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(SettingsPanel::new("settings-pages").pages(pages)),
            )
    }
}

/// The account's incoming and SMTP servers, each with its security and login.
fn server_lines(account: &Account) -> [String; 2] {
    let security = |tls: TlsMode| match tls {
        TlsMode::Implicit => "TLS",
        TlsMode::StartTls => "STARTTLS",
        TlsMode::Plain => "unencrypted",
    };
    let incoming = match account.protocol {
        engine::Protocol::Imap => "IMAP",
        engine::Protocol::Pop3 { .. } => "POP3",
    };
    let smtp = &account.smtp;
    [
        format!(
            "{incoming} {}:{}, {}, as {}",
            account.host,
            account.port,
            security(account.tls),
            account.username
        ),
        format!(
            "SMTP {}:{}, {}, as {}",
            smtp.host,
            smtp.port,
            security(smtp.tls),
            smtp.username
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_accounts_servers_read_with_their_security() {
        let account = Account {
            id: AccountId(1),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.org".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "ada".into(),
            smtp: engine::SmtpServer {
                host: "smtp.office365.com".into(),
                port: 587,
                tls: TlsMode::StartTls,
                username: "ada@example.org".into(),
            },
            oauth: None,
            identities: engine::Identities::new(engine::Identity {
                name: None,
                email: "ada@example.org".into(),
                reply_to: None,
                signature: String::new(),
            }),
        };
        assert_eq!(
            server_lines(&account),
            [
                "IMAP imap.example.org:993, TLS, as ada",
                "SMTP smtp.office365.com:587, STARTTLS, as ada@example.org"
            ]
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
}
