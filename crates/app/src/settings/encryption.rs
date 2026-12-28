//! Settings › Encryption: the user's own keys and S/MIME certificates, and what a message is
//! encrypted with as it goes. `contacts` has other people's keys.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use engine::Address;
use gpui_kit::component::button::{Button, ButtonVariant};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, SharedString, Styled as _, Task, TestSupportExt as _,
    WeakEntity, Window, div,
};
use mail_pgp::{Fingerprint, PublicKey, own_encryption_key, own_signing_key};
use mail_smime::Certificate;

use super::SettingsScreen;
use super::contacts::contacts_list;
use super::controls::{Group, Row, fingerprint, form_buttons, labelled, rows};
use crate::attachments::download_dir;
use crate::openpgp::usable;
use crate::theme::{self, StyledText as _, TextRole};

pub(super) struct Import {
    key: Entity<TextareaState>,
    passphrase: Entity<InputState>,
    pub(super) importing: Option<Task<()>>,
}

/// A secret key being exported to a file, protected with a passphrase.
pub(super) struct Export {
    fingerprint: Fingerprint,
    email: String,
    passphrase: Entity<InputState>,
    pub(super) exporting: Option<Task<()>>,
}

/// A PKCS#12 file being imported, with its password.
pub(super) struct Pkcs12Import {
    path: PathBuf,
    password: Entity<InputState>,
    pub(super) importing: Option<Task<()>>,
}

impl SettingsScreen {
    pub(super) fn encryption(&self, cx: &Context<Self>) -> Vec<Group> {
        let this = cx.entity().downgrade();
        let owners: Vec<Address> = self
            .mail
            .read(cx)
            .accounts()
            .iter()
            .map(|state| state.account.identities.default_identity().address())
            .collect();
        let mut listed = Vec::new();
        let now = SystemTime::now();
        let mut in_use = Vec::new();
        for owner in &owners {
            let signs = own_signing_key(&self.keys, &owner.email, now);
            let encrypts = own_encryption_key(&self.keys, &owner.email, now);
            let lacks = match (signs, encrypts) {
                (Some(_), Some(key)) => {
                    in_use.push(key);
                    listed.push(key_row(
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
            listed.push(generate_row(owner.clone(), lacks, &this));
        }
        for key in self.keys.iter().filter(|key| !in_use.contains(key)) {
            let emails = key.emails();
            listed.push(key_row(
                emails.join(", "),
                &key.fingerprint().0,
                key,
                key_note(key),
                &this,
                cx,
            ));
        }
        let mut keys = Group::new("Your keys")
            .note("Your secret keys stay in the encrypted mail store on this computer.")
            .children((!listed.is_empty()).then(|| rows(listed, cx)));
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
        let (certificates, contact_certificates) = self.smime_groups(cx);
        let settings = self.mail.read(cx).settings();
        let encrypt = self
            .switch_row(
                "auto-encrypt",
                "Encrypt automatically",
                settings.auto_encrypt,
                true,
                |settings, on| settings.auto_encrypt = on,
                cx,
            )
            .note("Encrypts and signs a message when every recipient's key is known.");
        let find = self
            .switch_row(
                "find-keys",
                "Find recipients' keys",
                settings.find_keys,
                true,
                |settings, on| settings.find_keys = on,
                cx,
            )
            .note("Asks their domain, then keys.openpgp.org, at most once a day. Only the address is sent.");
        let sending = Group::new("Sending").child(rows([encrypt, find], cx));
        vec![
            keys,
            self.contacts(cx),
            certificates,
            contact_certificates,
            sending,
        ]
    }

    /// The S/MIME groups of the Encryption view: the user's certificates and their import, and
    /// correspondents' certificates.
    fn smime_groups(&self, cx: &Context<Self>) -> (Group, Group) {
        let this = cx.entity().downgrade();
        let own = Group::new("S/MIME certificates").note(
            "Your certificates' private keys stay in the encrypted mail store on this computer. \
             With a certificate and no OpenPGP key for an address, Sign and Encrypt use S/MIME.",
        );
        let listed = self.certificates.iter().map(|cert| {
            Row::new(cert.emails().join(", "))
                .note(certificate_description(cert))
                .control(remove_certificate_button(
                    cert,
                    Removed::Own(cert.fingerprint()),
                    this.clone(),
                ))
        });
        let own = own.children((!self.certificates.is_empty()).then(|| rows(listed, cx)));
        let own = own.child(match &self.pkcs12 {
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
        let contacts = Group::new("Contacts' certificates")
            .note(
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

    fn generate(&mut self, owner: &Address, cx: &mut Context<Self>) {
        self.keys_note = Some(match self.mail.update(cx, |mail, _| mail.generate_key(owner)) {
            Ok(_) => {
                self.stamp(cx);
                (format!("Generated a key for {}.", owner.email).into(), false)
            }
            Err(error) => (error.into(), true),
        });
        self.reload_keys(cx);
        cx.notify();
    }

    pub(super) fn copy(&mut self, armored: Result<String, String>, cx: &mut Context<Self>) {
        self.keys_note = Some(match armored {
            Ok(armored) => {
                cx.write_to_clipboard(ClipboardItem::new_string(armored));
                ("Copied the public key.".into(), false)
            }
            Err(error) => (error.into(), true),
        });
        cx.notify();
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
                        this.stamp(cx);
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
                        this.stamp(cx);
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
            Ok(()) => {
                self.stamp(cx);
                ("Removed the certificate.".into(), false)
            }
            Err(error) => (error.into(), true),
        });
        self.reload_keys(cx);
        cx.notify();
    }
}

/// What a key of the user's can't do for new mail, if anything.
pub(super) fn key_note(key: &PublicKey) -> Option<&'static str> {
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
fn generate_row(owner: Address, lacks: &'static str, this: &WeakEntity<SettingsScreen>) -> Row {
    let this = this.clone();
    let id = SharedString::from(format!("generate-key-{}", owner.email));
    Row::new(owner.email.clone()).note(lacks).control(
        Button::new(id)
            .outline()
            .label("Generate key")
            .on_click(move |_, _, cx| {
                this.update(cx, |this, cx| this.generate(&owner, cx)).ok();
            }),
    )
}

/// A key of the user's, to export or copy, with a `note` on what it can't do. `id` names its buttons.
fn key_row(
    title: String,
    id: &str,
    key: &PublicKey,
    note: Option<&'static str>,
    this: &WeakEntity<SettingsScreen>,
    cx: &App,
) -> Row {
    let key = key.clone();
    let (on_export, on_copy, exported) = (this.clone(), this.clone(), key.clone());
    let description = fingerprint(&key.fingerprint().0, cx).children(note);
    Row::new(title).note(description).control(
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
