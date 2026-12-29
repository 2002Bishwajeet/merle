//! Settings › Encryption: the user's S/MIME certificates, and what a message is encrypted with as it goes.
//! `own_keys` has the user's own keys, `contacts` other people's.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariant};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, SharedString, Styled as _, Task, TestSupportExt as _, WeakEntity,
    Window, div,
};
use jiff::tz::TimeZone;
use mail_smime::Certificate;

use super::SettingsScreen;
use super::contacts::contacts_list;
use super::controls::{Group, Row, form_buttons, labelled, rows};
use crate::{format, theme};

/// Where what came of an action on a certificate is said.
const CERTIFICATES: &str = "certificates";

/// A PKCS#12 file being imported, with its password.
pub(super) struct Pkcs12Import {
    path: PathBuf,
    password: Entity<InputState>,
    pub(super) importing: Option<Task<()>>,
}

impl SettingsScreen {
    pub(super) fn encryption(&self, cx: &Context<Self>) -> Vec<Group> {
        let (certificates, contact_certificates) = self.smime_groups(cx);
        let settings = self.mail.read(cx).settings();
        let encrypt = self
            .switch_row(
                "auto-encrypt",
                text!("encryption.automatic"),
                settings.auto_encrypt,
                true,
                |settings, on| settings.auto_encrypt = on,
                cx,
            )
            .note(text!("encryption.automatic_note"));
        let find = self
            .switch_row(
                "find-keys",
                text!("encryption.find_keys"),
                settings.find_keys,
                true,
                |settings, on| settings.find_keys = on,
                cx,
            )
            .note(text!("encryption.find_keys_note"));
        let sending = Group::new(text!("encryption.sending")).child(rows([encrypt, find], cx));
        vec![
            self.own_keys(cx),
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
        let own = Group::new(text!("smime.title")).note(text!("smime.note"));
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
                        .label(text!("smime.import"))
                        .on_click(cx.listener(|this, _, window, cx| this.choose_pkcs12(window, cx))),
                )
                .into_any_element(),
        });
        let own = own.children(self.said(CERTIFICATES, cx));
        let contacts = Group::new(text!("smime.contacts"))
            .note(text!("smime.contacts_note"))
            .child(contact_certificate_list(
                self.contact_certificates.clone(),
                self.loading_contacts.is_some(),
                this,
                cx,
            ));
        (own, contacts)
    }

    fn choose_pkcs12(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(text!("smime.import_button")),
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
                        .placeholder(text!("keys.empty_if_none"))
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
                        this.note(CERTIFICATES, Ok(note), cx);
                        this.pkcs12 = None;
                        this.focus.focus(window, cx);
                        this.stamp(cx);
                    }
                    Err(error) => {
                        this.note(CERTIFICATES, Err(error), cx);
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
                .title(text!("smime.remove_question"))
                .description(text!("smime.remove_note"))
                .ok_text(text!("dialog.remove"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| this.remove_certificate(&removed, cx))
                        .ok();
                    true
                })
        });
    }

    fn remove_certificate(&mut self, removed: &Removed, cx: &mut Context<Self>) {
        let done = self.mail.update(cx, |mail, _| match removed {
            Removed::Own(fingerprint) => mail.remove_smime_identity(fingerprint),
            Removed::Contact(email) => mail.remove_smime_certificate(email),
        });
        if done.is_ok() {
            self.stamp(cx);
        }
        let said = done.map(|()| text!("smime.removed").to_string());
        self.note(CERTIFICATES, said, cx);
        self.reload_keys(cx);
        cx.notify();
    }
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
    let expires = format::full_date(cert.not_after(), &TimeZone::system());
    text!(
        "smime.description",
        name = cert.name(),
        issuer = cert.issuer(),
        expires = expires
    )
    .into()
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
    .label(text!("dialog.remove"))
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
        text!("smime.no_contacts"),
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
            text!("smime.password_of", file = file),
            div().id("pkcs12-password").test_support().w_full().child(
                Input::new(&import.password)
                    .mask_toggle()
                    .min_h(theme::form_control_height()),
            ),
            cx,
        ))
        .child(form_buttons(
            ("pkcs12", text!("smime.import_button")),
            import.importing.is_some().then_some(text!("keys.importing")),
            |this, window, cx| {
                this.pkcs12 = None;
                this.focus.focus(window, cx);
                cx.notify();
            },
            SettingsScreen::finish_pkcs12,
            cx,
        ))
}
