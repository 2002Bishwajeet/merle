//! Adding the mailbox of a Homebase identity: its name, then the owner's approval in the browser. The
//! identity gives everything else (docs/DESIGN.md, "Adding another account" and "Onboarding").

use gpui_kit::component::form::{Field, field, v_form};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};
use mail_service::account::NotKept;

use super::{AccountSetup, SetupEvent, SetupStage, named, step_input};
use crate::components::{
    labelled_field, muted_line, page_cancel, page_field, page_heading, small_button, step_button,
    step_heading,
};
use crate::mail::homebase::HomebaseAccount;
use crate::mail::{AccountError, AccountField};
use crate::reasons::said;
use crate::texts::paragraph;
use crate::theme::{StyledText as _, TextRole};

/// How the mailbox is protected and what became of its keys, a sentence each.
pub(crate) fn summary(added: &HomebaseAccount, cx: &App) -> impl IntoElement {
    let mailbox = match added.encrypted {
        true => text!("homebase.added_encrypted"),
        false => text!("homebase.added_not_encrypted"),
    };
    let keys = match added.keys {
        0 => text!("homebase.added_no_keys"),
        keys => plural!("homebase.added_keys", keys),
    };
    let mut sentences = vec![mailbox, keys];
    if added.unreadable > 0 {
        sentences.push(plural!("homebase.added_unreadable", added.unreadable));
    }
    let said = paragraph(&sentences);
    div()
        .id("homebase-added")
        .test_support()
        .aria_label(said.clone())
        .text_role(TextRole::List)
        .text_color(cx.theme().muted_foreground)
        .child(said)
}

impl AccountSetup {
    /// What Homebase set up, once the account is in.
    pub(crate) fn homebase_added(&self) -> Option<HomebaseAccount> {
        self.homebase
    }

    fn choose_homebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_advancing();
        self.stage = Some(SetupStage::Homebase);
        self.error = None;
        self.identity
            .update(cx, |identity, cx| identity.focus(window, cx));
        cx.notify();
    }

    /// Has the identity approve Merle in the browser, then adds its mailbox.
    pub(super) fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let identity = self.identity.read(cx).value().trim().to_owned();
        self.error = None;
        self.approving = true;
        let approving = self.mail.read(cx).approve_homebase(identity.clone(), cx);
        self.checking = Some(cx.spawn_in(window, async move |this, cx| {
            let adding = match approving.await {
                Ok(login) => {
                    let adding = this.update(cx, |this, cx| {
                        this.approving = false;
                        cx.notify();
                        this.mail
                            .update(cx, |mail, cx| mail.add_homebase(identity, login, cx))
                    });
                    adding.map_err(|_| AccountError::from(said(NotKept::Removed)))
                }
                Err(error) => Err(error.into()),
            };
            let added = match adding {
                Ok(adding) => adding.await,
                Err(error) => Err(error),
            };
            this.update_in(cx, |this, window, cx| {
                this.checking = None;
                this.approving = false;
                match added {
                    Ok(account) => {
                        this.homebase = Some(account);
                        cx.emit(SetupEvent::Added);
                    }
                    Err(error) => {
                        this.fail(error, cx);
                        this.focus_error(window, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The choice under the address, which leads to the identity's name.
    pub(super) fn homebase_choice(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        v_flex()
            .pt(space.xl)
            .border_t_1()
            .border_color(theme.border)
            .items_start()
            .gap(space.xs)
            .child(
                div()
                    .text_role(TextRole::List)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Homebase"),
            )
            .child(muted_line(text!("homebase.choose_note"), cx))
            .child(
                div().pt(space.sm).child(
                    small_button("setup-homebase", text!("homebase.choose"), cx)
                        .on_click(cx.listener(|this, _, window, cx| this.choose_homebase(window, cx))),
                ),
            )
    }

    /// What the button says, and the line on what goes on meanwhile.
    fn homebase_progress(&self) -> (SharedString, Option<SharedString>) {
        match (self.approving, self.checking.is_some()) {
            (true, _) => (
                text!("homebase.waiting"),
                Some(text!("homebase.approve_in_browser")),
            ),
            (false, true) => (
                text!("homebase.setting_up"),
                Some(text!("homebase.setting_up_note")),
            ),
            (false, false) => (text!("homebase.continue"), None),
        }
    }

    pub(super) fn homebase_page(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let space = cx.theme().spacing_tokens();
        let busy = self.checking.is_some();
        let error = self.page_error(AccountField::Identity, cx);
        let name = page_field(&self.identity, true, error.is_some(), window, cx).disabled(busy);
        let (label, progress) = self.homebase_progress();
        v_flex()
            .id("setup-homebase-name")
            .test_support()
            .gap(space.xl)
            .child(page_heading(
                text!("homebase.ask"),
                Some(text!("homebase.ask_note")),
                cx,
            ))
            .child(
                labelled_field(text!("homebase.name"), false, named("setup-identity", name), cx).child(
                    error.unwrap_or_else(|| muted_line(text!("homebase.name_note"), cx).into_any_element()),
                ),
            )
            .children(self.page_error(AccountField::Form, cx))
            .child(
                v_flex()
                    .gap(space.sm)
                    .child(
                        h_flex()
                            .gap(space.sm)
                            .child(self.commit_button("homebase-continue", label, busy, cx))
                            .when(self.approving, |buttons| buttons.child(self.cancel_button(cx))),
                    )
                    .children(progress.map(|line| muted_line(line, cx).id("setup-checking").test_support())),
            )
            .into_any_element()
    }

    pub(super) fn homebase_step(&self, cx: &Context<Self>) -> AnyElement {
        let space = cx.theme().spacing_tokens();
        let busy = self.checking.is_some();
        let (label, progress) = self.homebase_progress();
        let error = self.error_under(AccountField::Identity, cx);
        let note = error.is_none().then(|| text!("homebase.name_note"));
        v_flex()
            .id("setup-homebase-name")
            .test_support()
            .w_full()
            .gap(space.xl)
            .child(step_heading(
                text!("homebase.ask"),
                Some(text!("homebase.ask_note")),
                cx,
            ))
            .child(
                v_form().child(
                    field()
                        .label(text!("homebase.name"))
                        .child(named("setup-identity", step_input(&self.identity, busy)))
                        .children(error)
                        .when_some(note, Field::description),
                ),
            )
            .children(self.error_under(AccountField::Form, cx))
            .child(
                v_flex()
                    .items_start()
                    .gap(space.md)
                    .child(
                        h_flex()
                            .gap(space.sm)
                            .child(
                                step_button("homebase-continue", label)
                                    .track_focus(&self.commit)
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                            )
                            .when(self.approving, |buttons| {
                                buttons.child(
                                    page_cancel("setup-cancel", cx)
                                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                                )
                            }),
                    )
                    .children(progress.map(|line| muted_line(line, cx).id("setup-checking").test_support())),
            )
            .into_any_element()
    }
}
