//! Settings › Compose, Identities: the addresses each account sends from, with the name and the
//! signature mail from each goes out with (docs/DESIGN.md, "Settings").

use std::cell::Cell;
use std::rc::Rc;

use engine::{AccountId, Identity};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{ActiveTheme as _, Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use super::accounts::item;
use super::controls::{Group, form_buttons, labelled, on_screen, reveal, rows};
use crate::components::{Hint, Hinted as _, error_line, muted_line};
use crate::mail::AccountState;
use crate::reasons::said;
use crate::theme::{self, StyledText as _, TextRole};

/// An identity being added or edited in the place of its row.
pub(super) struct IdentityForm {
    account: AccountId,
    /// The identity as it was, unless it is being added.
    editing: Option<Identity>,
    name: Entity<InputState>,
    email: Entity<InputState>,
    signature: Entity<TextareaState>,
    error: Option<SharedString>,
    /// Whether it has come into view, since it opened or was last refused.
    in_view: Rc<Cell<bool>>,
    _events: [Subscription; 2],
}

impl SettingsScreen {
    pub(super) fn identities(&self, cx: &Context<Self>) -> Group {
        let accounts = self.mail.read(cx).accounts();
        Group::new(text!("identities.title"))
            .note(text!("identities.note"))
            .children(
                accounts
                    .iter()
                    .map(|state| self.account_identities(state, accounts.len() > 1, cx)),
            )
    }

    /// The identities of one account, under its name when there are `several`. Its id keeps the rows
    /// of two accounts that send from one address apart.
    fn account_identities(
        &self,
        state: &AccountState,
        several: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let account = state.account.id;
        let form = self.identity.as_ref().filter(|form| form.account == account);
        let default = state.account.identities.default_identity();
        let all = state.account.identities.all();
        let removable = all.len() > 1;
        let listed: Vec<AnyElement> = all
            .into_iter()
            .map(|identity| match form {
                Some(form)
                    if form
                        .editing
                        .as_ref()
                        .is_some_and(|old| old.email == identity.email) =>
                {
                    let space = cx.theme().spacing_tokens();
                    identity_form(form, &self.scroll, cx)
                        .py(space.lg)
                        .into_any_element()
                }
                _ => {
                    let is_default = identity.email == default.email;
                    let failed = self.failed(&identity_id(&identity.email), cx);
                    identity_row(account, identity, is_default, removable, failed, cx).into_any_element()
                }
            })
            .collect();
        let last = match form {
            Some(form) if form.editing.is_none() => identity_form(form, &self.scroll, cx).into_any_element(),
            _ => h_flex()
                .child(
                    Button::new(SharedString::from(format!("add-identity-{}", account.0)))
                        .outline()
                        .label(text!("identities.add"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_identity(account, None, window, cx);
                        })),
                )
                .into_any_element(),
        };
        v_flex()
            .id(SharedString::from(format!("identities-{}", account.0)))
            .w_full()
            .when(several, |group| group.child(muted_line(state.label(), cx)))
            .child(rows(listed, cx))
            .child(div().w_full().pt(space.sm).child(last))
    }

    /// Opens the form on `editing`, or on a new identity named as the account's default one.
    fn edit_identity(
        &mut self,
        account: AccountId,
        editing: Option<Identity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = editing.clone().unwrap_or_else(|| Identity {
            name: self
                .mail
                .read(cx)
                .identities(account)
                .and_then(|identities| identities.default_identity().name),
            email: String::new(),
            reply_to: None,
            signature: String::new(),
        });
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text!("identities.your_name"))
                .default_value(shown.name.unwrap_or_default())
        });
        let email = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("name@example.org")
                .default_value(shown.email)
        });
        let signature = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(text!("identities.signature_hint"))
                .default_value(shown.signature)
        });
        email.update(cx, |email, cx| email.focus(window, cx));
        let events = [&name, &email].map(|input| {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save_identity(window, cx);
                }
            })
        });
        self.identity = Some(IdentityForm {
            account,
            editing,
            name,
            email,
            signature,
            error: None,
            in_view: Rc::default(),
            _events: events,
        });
        cx.notify();
    }

    fn close_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.identity = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn save_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.identity else { return };
        let name = form.name.read(cx).value().trim().to_owned();
        let identity = Identity {
            name: Some(name).filter(|name| !name.is_empty()),
            email: form.email.read(cx).value().trim().to_owned(),
            reply_to: form.editing.as_ref().and_then(|old| old.reply_to.clone()),
            signature: form.signature.read(cx).value().trim_end().to_owned(),
        };
        let account = form.account;
        let replacing = form.editing.as_ref().map(|old| old.email.as_str());
        let saved = self.mail.update(cx, |mail, cx| {
            mail.save_identity(account, replacing, identity, cx)
        });
        match saved {
            Ok(()) => {
                self.close_identity(window, cx);
                self.stamp(cx);
            }
            Err(problem) => {
                if let Some(form) = &mut self.identity {
                    form.error = Some(said(problem).into());
                    form.in_view.set(false);
                    form.email.update(cx, |email, cx| email.focus(window, cx));
                }
                cx.notify();
            }
        }
    }

    fn set_default_identity(&mut self, account: AccountId, email: &str, cx: &mut Context<Self>) {
        let set = self
            .mail
            .update(cx, |mail, cx| mail.set_default_identity(account, email, cx));
        self.report(identity_id(email), set.map_err(said), cx);
    }

    fn confirm_remove_identity(
        &mut self,
        account: AccountId,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, email) = (this.clone(), email.clone());
            alert
                .title(text!("identities.remove_question", email = email))
                .description(text!("identities.remove_note"))
                .ok_text(text!("dialog.remove"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        let removed = this
                            .mail
                            .update(cx, |mail, cx| mail.remove_identity(account, &email, cx));
                        this.report(identity_id(&email), removed.map_err(said), cx);
                    })
                    .ok();
                    true
                })
        });
    }
}

/// The id of the row of an address to send from.
fn identity_id(email: &str) -> SharedString {
    format!("identity-{email}").into()
}

/// An address over the name and the start of the signature it sends with, and the menu of what can
/// be done to it. The default says so.
fn identity_row(
    account: AccountId,
    identity: Identity,
    is_default: bool,
    removable: bool,
    failed: Option<AnyElement>,
    cx: &Context<SettingsScreen>,
) -> impl IntoElement {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let email = identity.email.clone();
    let signature = identity.signature.lines().next();
    let signature = signature.map_or_else(|| text!("identities.no_signature"), |line| line.to_owned().into());
    let line = match &identity.name {
        Some(name) => format!("{name} \u{b7} {signature}"),
        None => signature.into(),
    };
    let this = cx.weak_entity();
    let menu =
        Button::new(SharedString::from(format!("identity-menu-{email}")))
            .ghost()
            .size(theme::control_height())
            .rounded(theme::accounts::small_radius())
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(text!("identities.actions_of", email = email))
            .hint(Hint::new(text!("identities.actions")), cx)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (email, edited) = (identity.email.clone(), identity.clone());
                let item = |action: &str, icon, label, destroys| {
                    item(
                        format!("{action}-identity-{}", identity.email),
                        icon,
                        label,
                        destroys,
                    )
                };
                let edit = item("edit", IconName::Pencil, text!("identities.edit"), false).on_click(
                    on_screen(&this, move |this, window, cx| {
                        this.edit_identity(account, Some(edited.clone()), window, cx);
                    }),
                );
                let default = item(
                    "default",
                    IconName::Check,
                    text!("identities.make_default"),
                    false,
                )
                .disabled(is_default)
                .on_click(on_screen(&this, {
                    let email = email.clone();
                    move |this, _, cx| this.set_default_identity(account, &email, cx)
                }));
                menu.item(edit).item(default).when(removable, |menu| {
                    menu.separator().item(
                        item("remove", IconName::Trash, text!("identities.remove"), true).on_click(
                            on_screen(&this, move |this, window, cx| {
                                this.confirm_remove_identity(account, email.clone(), window, cx);
                            }),
                        ),
                    )
                })
            });
    h_flex()
        .id(identity_id(&email))
        .test_support()
        .aria_label(format!("{email}, {line}"))
        .w_full()
        .min_h(theme::settings_row_height())
        .py(space.sm)
        .gap(space.md)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_role(TextRole::Label).child(email.clone()))
                .child(muted_line(line, cx).truncate())
                .children(failed),
        )
        .when(is_default, |row| {
            row.child(
                h_flex()
                    .id(SharedString::from(format!("default-{email}")))
                    .test_support()
                    .flex_shrink_0()
                    .h(theme::chip_height())
                    .px(space.sm)
                    .rounded(theme::chip_radius())
                    .bg(theme.secondary)
                    .text_role(TextRole::Chip)
                    .child(text!("identities.default")),
            )
        })
        .child(menu)
}

fn identity_form(form: &IdentityForm, view: &ScrollHandle, cx: &Context<SettingsScreen>) -> Div {
    let space = cx.theme().spacing_tokens();
    let input = |id: &'static str, label: SharedString, input: &Entity<InputState>| {
        labelled(
            label.clone(),
            div().id(id).test_support().w_full().child(
                Input::new(input)
                    .min_h(theme::form_control_height())
                    .aria_label(label),
            ),
            cx,
        )
    };
    v_flex()
        .relative()
        .w_full()
        .gap(space.lg)
        .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_identity(window, cx)))
        .child(
            input("identity-email", text!("identities.address"), &form.email).children(
                form.error.clone().map(|error| {
                    error_line(error.clone(), cx)
                        .id("identity-error")
                        .test_support()
                        .aria_label(error)
                }),
            ),
        )
        .child(input("identity-name", text!("identities.name"), &form.name))
        .child(labelled(
            text!("identities.signature"),
            div()
                .id("identity-signature")
                .test_support()
                .w_full()
                .h(theme::signature_height())
                .child(
                    Textarea::new(&form.signature)
                        .h_full()
                        .aria_label(text!("identities.signature")),
                ),
            cx,
        ))
        .child(form_buttons(
            ("identity", text!("dialog.save")),
            None,
            SettingsScreen::close_identity,
            SettingsScreen::save_identity,
            cx,
        ))
        .child(reveal(view, &form.in_view, Rems::default(), cx))
}
