//! Settings › Encryption, other people's keys: which of them to use, and finding one online.

use std::rc::Rc;

use engine::{Acceptance, is_valid_email};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, ListSizingBehavior,
    ParentElement as _, SharedString, Styled as _, TestSupportExt as _, WeakEntity, div,
    prelude::FluentBuilder as _, uniform_list,
};

use super::SettingsScreen;
use super::controls::{Group, labelled, mono, segment, spaced};
use crate::components::{Hint, Hinted as _};
use crate::openpgp::{ContactKey, origin_label};
use crate::theme::{self, StyledText as _, TextRole};

/// The id of the list of contacts' keys.
pub(super) const CONTACT_KEYS: &str = "contact-keys";

impl SettingsScreen {
    pub(super) fn contacts(&self, cx: &Context<Self>) -> Group {
        let this = cx.entity().downgrade();
        Group::new(text!("contacts.title"))
            .note(text!("contacts.note"))
            .child(contact_list(
                self.contact_keys.clone(),
                self.loading_contacts.is_some(),
                &this,
                cx,
            ))
            .children(self.failed(CONTACT_KEYS, cx))
            .child(find_form(&self.find, self.finding.is_some(), cx))
            .child(self.contact_key_import(cx))
            .children(self.said(CONTACT_KEYS, cx))
    }

    /// Looks up online the key of the address typed in Find key.
    fn find_key(&mut self, cx: &mut Context<Self>) {
        if self.finding.is_some() {
            return;
        }
        let email = self.find.read(cx).value().trim().to_owned();
        if !is_valid_email(&email) {
            self.note(CONTACT_KEYS, Err(text!("contacts.type_address").into()), cx);
            return;
        }
        let finding = self.mail.read(cx).find_key(email, cx);
        self.finding = Some(cx.spawn(async move |this, cx| {
            let found = finding.await;
            this.update(cx, |this, cx| {
                this.note(CONTACT_KEYS, found, cx);
                this.finding = None;
                this.reload_keys(cx);
                cx.notify();
            })
            .ok();
        }));
        self.keys_note = None;
        cx.notify();
    }

    pub(super) fn set_acceptance(&mut self, email: &str, acceptance: Acceptance, cx: &mut Context<Self>) {
        let decided = self
            .mail
            .update(cx, |mail, _| mail.set_acceptance(email, acceptance));
        self.decided_key(decided, cx);
    }

    pub(super) fn decide_pending_key(&mut self, email: &str, use_it: bool, cx: &mut Context<Self>) {
        let decided = self
            .mail
            .update(cx, |mail, _| mail.decide_pending_key(email, use_it));
        self.decided_key(decided, cx);
    }

    /// Stamps a decision on a contact's key "Saved", or says why it wasn't.
    fn decided_key(&mut self, decided: Result<(), String>, cx: &mut Context<Self>) {
        self.report(CONTACT_KEYS, decided, cx);
        self.reload_keys(cx);
    }

    fn copy_contact_key(&mut self, email: &str, cx: &mut Context<Self>) {
        let armored = self.mail.read(cx).armored_contact_key(email);
        self.copy(CONTACT_KEYS, armored, cx);
    }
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
        CONTACT_KEYS,
        keys,
        loading,
        text!("contacts.none"),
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
                .child(SharedString::from(format!("\u{b7} {}", origin_label(key.origin))))
                .when_some(key.pending.as_ref(), |line, pending| {
                    line.child(text!("contacts.new_key"))
                        .child(mono(spaced(&pending.0), cx))
                });
            let pending = key.pending.is_some().then(|| {
                let decide = |use_it: bool, label: SharedString| {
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
                [
                    decide(true, text!("contacts.use_new")),
                    decide(false, text!("contacts.keep_this")),
                ]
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
                            .accessibility_label(text!("keys.copy"))
                            .hint(Hint::new(text!("keys.copy")), cx)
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
pub(super) fn contacts_list<T: 'static>(
    id: &'static str,
    items: Rc<[T]>,
    loading: bool,
    empty: SharedString,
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
        range
            .map(|index| {
                let (email, description, trailing) = row(&items[index], cx);
                v_flex()
                    .w_full()
                    .min_h(theme::settings_row_height())
                    .justify_center()
                    .py(space.sm)
                    .border_t_1()
                    .border_color(match index {
                        0 => theme.background,
                        _ => theme.border,
                    })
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

fn acceptance_label(acceptance: Acceptance) -> SharedString {
    match acceptance {
        Acceptance::Undecided => text!("contacts.undecided"),
        Acceptance::Rejected => text!("contacts.rejected"),
        Acceptance::Accepted => text!("contacts.accepted"),
        Acceptance::Verified => text!("contacts.verified"),
    }
}

/// Looks up the key of an address typed in, online.
fn find_form(find: &Entity<InputState>, finding: bool, cx: &Context<SettingsScreen>) -> Div {
    let space = cx.theme().spacing_tokens();
    labelled(
        text!("contacts.find_online"),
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
                    .label(if finding {
                        text!("contacts.finding")
                    } else {
                        text!("contacts.find")
                    })
                    .disabled(finding)
                    .on_click(cx.listener(|this, _, _, cx| this.find_key(cx))),
            ),
        cx,
    )
}
