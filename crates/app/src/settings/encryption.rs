//! Settings › Encryption: the user's S/MIME certificates, and what a message is encrypted with as it goes.
//! `own_keys` has the user's own keys, `contacts` other people's keys and certificates.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariant};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, SharedString, Styled as _, Task, TestSupportExt as _, Window, div,
};
use jiff::tz::TimeZone;
use mail_smime::Certificate;

use super::SettingsScreen;
use super::controls::{Group, Row, form_buttons, labelled, rows};
use crate::components::small_button;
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
    pub(super) fn encryption(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let contacts = self.contacts(window, cx);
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
        vec![self.own_keys(cx), contacts, self.own_certificates(cx), sending]
    }

    /// The user's own S/MIME certificates, and their import.
    fn own_certificates(&self, cx: &Context<Self>) -> Group {
        let own = Group::new(text!("smime.title")).note(text!("smime.note"));
        let listed = self.certificates.iter().map(|cert| {
            let fingerprint = cert.fingerprint();
            Row::new(cert.emails().join(", "))
                .note(certificate_description(cert))
                .control(
                    remove_certificate_button(cert, text!("dialog.remove"), cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.confirm_remove_certificate(fingerprint.clone(), window, cx);
                        },
                    )),
                )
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
        own.children(self.said(CERTIFICATES, cx))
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
    fn confirm_remove_certificate(
        &mut self,
        fingerprint: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_remove_key(
            (text!("smime.remove_question"), text!("smime.remove_note")),
            move |this, cx| {
                let removed = this
                    .mail
                    .update(cx, |mail, _| mail.remove_smime_identity(&fingerprint));
                this.removed(CERTIFICATES, removed, text!("smime.removed"), cx);
            },
            window,
            cx,
        );
    }

    /// Asks `question`, with a note under it, and does `remove` once the user confirms.
    pub(super) fn confirm_remove_key(
        &mut self,
        (question, note): (SharedString, SharedString),
        remove: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The button that asked goes with what it removes.
        self.focus.focus(window, cx);
        let (this, remove) = (cx.weak_entity(), Rc::new(remove));
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, remove) = (this.clone(), remove.clone());
            alert
                .title(question.clone())
                .description(note.clone())
                .ok_text(text!("dialog.remove"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| remove(this, cx)).ok();
                    true
                })
        });
    }

    /// Says `done` in `place` once a key or certificate is `removed`, or why it isn't.
    pub(super) fn removed(
        &mut self,
        place: &'static str,
        removed: Result<(), String>,
        done: SharedString,
        cx: &mut Context<Self>,
    ) {
        if removed.is_ok() {
            self.stamp(cx);
        }
        self.note(place, removed.map(|()| done.into()), cx);
        self.reload_keys(cx);
    }
}

/// Who `cert` is for, who issued it and until when.
pub(super) fn certificate_description(cert: &Certificate) -> String {
    let expires = format::full_date(cert.not_after(), &TimeZone::system());
    text!(
        "smime.description",
        name = cert.name(),
        issuer = cert.issuer(),
        expires = expires
    )
    .into()
}

pub(super) fn remove_certificate_button(cert: &Certificate, label: SharedString, cx: &App) -> Button {
    small_button(format!("remove-certificate-{}", cert.fingerprint()), label, cx)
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
