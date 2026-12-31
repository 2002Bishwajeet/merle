//! Settings: the senders the user knows, in Inbox, and in an account's row what tells who its mail is from
//! (ADR-0008).

use std::cell::Cell;
use std::rc::Rc;
use std::time::SystemTime;

use engine::AccountId;
use engine::trust::{AccountTrust, KnownBy};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, scroll::ScrollableElement as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ListSizingBehavior,
    ParentElement as _, Rems, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, UniformListScrollHandle, WeakEntity, Window, div, uniform_list,
};
use jiff::tz::TimeZone;
use mail_store::KnownSender;

use super::SettingsScreen;
use super::controls::{Group, Row, add_field, fold_button, labelled, removable_chip, reveal, rows};
use crate::components::{first_button, muted_line, small_button};
use crate::format;
use crate::mail::Mail;
use crate::reasons::said;
use crate::theme::{self, StyledText as _, TextRole};

/// Where it is said why a change of the senders the user knows, or of what an account trusts, wasn't saved.
const KNOWN: &str = "known-senders";
const TRUST: &str = "account-trust";

/// The senders the user knows, as Inbox lists them.
pub(super) struct Senders {
    known: Rc<[KnownSender]>,
    add: Entity<InputState>,
    scroll: UniformListScrollHandle,
}

impl Senders {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            known: Rc::default(),
            add: cx.new(|cx| InputState::new(window, cx).placeholder("name@example.org")),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub(super) fn read(&mut self, mail: &Mail) {
        self.known = mail
            .store()
            .known_senders()
            .inspect_err(|error| log::warn!("the known senders can't be read: {error}"))
            .unwrap_or_default()
            .into();
    }
}

/// What the account that is open trusts, and the field for another server.
pub(super) struct Checks {
    trust: AccountTrust,
    /// A server that looks like the one checking the account's mail, for the user to confirm.
    suggested: Option<String>,
    server: Entity<InputState>,
    /// Whether they show, and were scrolled into view since.
    open: bool,
    in_view: Rc<Cell<bool>>,
}

impl Checks {
    pub(super) fn of(account: AccountId, mail: &Entity<Mail>, window: &mut Window, cx: &mut App) -> Self {
        let store = mail.read(cx).store();
        let trust = store.account_trust(account);
        let trust = trust.inspect_err(|error| log::warn!("what an account trusts can't be read: {error}"));
        Self {
            trust: trust.unwrap_or_default(),
            suggested: store.suggested_server(account).ok().flatten(),
            server: cx.new(|cx| InputState::new(window, cx).placeholder("mx.example.org")),
            open: false,
            in_view: Rc::default(),
        }
    }

    fn show(&mut self, open: bool) {
        self.open = open;
        self.in_view = Rc::default();
    }
}

impl SettingsScreen {
    /// Everyone the user knows, how that came and when, to remove any of them or add one.
    pub(super) fn known_senders(&self, cx: &Context<Self>) -> Group {
        let theme = cx.theme();
        let known = self.senders.known.clone();
        let list = match known.is_empty() {
            true => muted_line(text!("known_senders.none"), cx).into_any_element(),
            false => {
                let this = cx.weak_entity();
                let list = uniform_list("known-senders", known.len(), move |range, _, cx| {
                    range
                        .map(|index| known_row(&known[index], &this, cx))
                        .collect::<Vec<_>>()
                })
                .track_scroll(&self.senders.scroll)
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .max_h(theme::known_senders_height());
                div()
                    .relative()
                    .w_full()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme::accounts::note_radius())
                    .overflow_hidden()
                    .child(list)
                    .vertical_scrollbar(&self.senders.scroll)
                    .into_any_element()
            }
        };
        let add = add_field(
            "known-sender",
            &self.senders.add,
            cx.listener(|this, _, window, cx| this.know_sender(window, cx)),
            cx,
        );
        Group::new(text!("known_senders.title"))
            .note(text!("known_senders.note"))
            .child(list)
            .child(labelled(text!("known_senders.address"), add, cx).children(self.failed(KNOWN, cx)))
    }

    fn know_sender(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.senders.add.read(cx).value().trim().to_owned();
        if email.is_empty() {
            return;
        }
        let knowing = self.mail.read(cx).know_sender(email.clone(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let known = match knowing.await {
                Ok(true) => Ok(()),
                Ok(false) => Err(text!("known_senders.cant").into()),
                Err(error) => Err(said(error)),
            };
            this.update_in(cx, |this, window, cx| {
                if !this.report(KNOWN, known, cx) {
                    return;
                }
                this.senders.read(this.mail.read(cx));
                this.senders.add.update(cx, |add, cx| {
                    if add.value().trim() == email {
                        add.set_value("", window, cx);
                    }
                });
            })
            .ok();
        })
        .detach();
    }

    fn remove_known_sender(&mut self, email: &str, cx: &mut Context<Self>) {
        let others = self.senders.known.iter().filter(|known| known.address != email);
        self.senders.known = others.cloned().collect();
        cx.notify();
        let removing = self.mail.read(cx).remove_known_sender(email.to_owned(), cx);
        cx.spawn(async move |this, cx| {
            let removed = removing.await;
            this.update(cx, |this, cx| {
                this.report(KNOWN, removed.map_err(said), cx);
                this.senders.read(this.mail.read(cx));
            })
            .ok();
        })
        .detach();
    }

    /// Who tells the user who the account's mail is from, behind a button: its own servers once the user trusts
    /// them, and the DNS if it may be asked. A server to trust is offered beside it.
    pub(super) fn sender_checks(&self, checks: &Checks, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let suggested = checks.suggested.clone().map(|id| {
            Row::new(text!("sender_check.suggested", server = id))
                .note(text!("sender_check.suggested_note"))
                .control(
                    first_button("trust-suggested", text!("sender_check.trust"), cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let id = id.clone();
                            if this.change_trust(|trust| trust.authserv_ids.push(id), cx)
                                && let Some(open) = &mut this.account
                            {
                                open.checks.show(true);
                            }
                        },
                    )),
                )
        });
        let button = fold_button(
            "sender-checks",
            text!("sender_check.title"),
            checks.open,
            cx.listener(|this, _, _, cx| {
                if let Some(open) = &mut this.account {
                    open.checks.show(!open.checks.open);
                    cx.notify();
                }
            }),
            cx,
        );
        v_flex()
            .w_full()
            .gap(space.sm)
            .children(suggested.map(|row| rows([row], cx)))
            .child(button)
            .children(checks.open.then(|| self.trusted_servers(checks, cx)))
            .children(self.failed(TRUST, cx))
    }

    fn trusted_servers(&self, checks: &Checks, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let lookups = Row::new(text!("sender_check.lookups"))
            .note(text!("sender_check.lookups_note"))
            .control(
                Switch::new("sender-lookups")
                    .small()
                    .checked(checks.trust.lookups)
                    .accessibility_label(text!("sender_check.lookups"))
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        this.change_trust(|trust| trust.lookups = on, cx);
                    })),
            );
        let servers = checks.trust.authserv_ids.iter().map(|id| {
            let removed = id.clone();
            removable_chip(
                format!("trusted-server-{id}"),
                id,
                text!("sender_check.stop_trusting", server = id),
                cx.listener(move |this, _, _, cx| {
                    this.change_trust(|trust| trust.authserv_ids.retain(|id| *id != removed), cx);
                }),
                cx,
            )
        });
        let add = add_field(
            "trusted-server",
            &checks.server,
            cx.listener(|this, _, window, cx| this.trust_server(window, cx)),
            cx,
        );
        v_flex()
            .relative()
            .w_full()
            .gap(space.sm)
            .child(rows([lookups], cx))
            .child(
                labelled(text!("sender_check.servers"), add, cx)
                    .child(muted_line(text!("sender_check.servers_note"), cx))
                    .child(h_flex().w_full().flex_wrap().gap(space.sm).children(servers)),
            )
            .child(reveal(&self.scroll, &checks.in_view, Rems::default(), cx))
    }

    fn trust_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.account.as_ref().map(|open| open.checks.server.clone()) else {
            return;
        };
        let id = field.read(cx).value().trim().to_lowercase();
        if id.is_empty() || id.contains(char::is_whitespace) {
            return;
        }
        let add = |trust: &mut AccountTrust| {
            if !trust.authserv_ids.contains(&id) {
                trust.authserv_ids.push(id);
            }
        };
        if self.change_trust(add, cx) {
            field.update(cx, |field, cx| field.set_value("", window, cx));
        }
    }

    fn change_trust(&mut self, change: impl FnOnce(&mut AccountTrust), cx: &mut Context<Self>) -> bool {
        let Some(open) = &mut self.account else {
            return false;
        };
        let (account, mut trust) = (open.account, open.checks.trust.clone());
        change(&mut trust);
        let saved = self
            .mail
            .update(cx, |mail, _| mail.set_account_trust(account, &trust));
        if saved.is_ok() {
            open.checks.trust = trust;
            let store = self.mail.read(cx).store();
            open.checks.suggested = store.suggested_server(account).ok().flatten();
        }
        self.report(TRUST, saved.map_err(said), cx)
    }
}

/// All rows are as high as the first, so long addresses are cut.
fn known_row(
    sender: &KnownSender,
    screen: &WeakEntity<SettingsScreen>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let how = match sender.by {
        KnownBy::Sent => text!("known_senders.sent"),
        KnownBy::Replied => text!("known_senders.replied"),
        KnownBy::Added => text!("known_senders.added"),
    };
    let since = format::date(sender.since, SystemTime::now(), &TimeZone::system());
    let how = text!("known_senders.since", how = how, date = since);
    let address = SharedString::from(sender.address.clone());
    let (screen, removed) = (screen.clone(), address.clone());
    h_flex()
        .id(SharedString::from(format!("known-{address}")))
        .test_support()
        .aria_label(format!("{address}. {how}"))
        .w_full()
        .h(theme::settings_row_height())
        .px(space.md)
        .gap(space.md)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_role(TextRole::Label).child(address.clone()))
                .child(muted_line(how, cx).truncate()),
        )
        .child(remove_button(&address, cx).on_click(move |_, _, cx| {
            screen
                .update(cx, |this, cx| this.remove_known_sender(&removed, cx))
                .ok();
        }))
}

fn remove_button(address: &str, cx: &App) -> Button {
    small_button(format!("forget-{address}"), text!("dialog.remove"), cx)
        .accessibility_label(text!("known_senders.remove", address = address))
}
