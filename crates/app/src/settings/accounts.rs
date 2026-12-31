//! Settings › Accounts (docs/DESIGN.md, "Settings"): a row for each account with what is wrong and its
//! fix, which opens to what others see of it and to its servers, and a way to add one.

use std::cell::Cell;
use std::rc::Rc;
use std::time::SystemTime;

use engine::AccountId;
use gpui_kit::assets::IconName;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Rems, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use jiff::tz::TimeZone;
use mail_service::account::NotKept;
use mail_service::contacts;

use super::controls::{Group, Row, Standing, labelled, reveal, rows};
use super::senders::Checks;
use super::{Check, SettingsEvent, SettingsScreen};
use crate::account_trouble::Trouble;
use crate::address_book::{reason, server_name};
use crate::components::{Avatar, address_line, error_line, initial, muted_line, page_field, small_button};
use crate::format;
use crate::gravatar::Missing;
use crate::mail::address_book::usual_server;
use crate::mail::{AccountState, Status};
use crate::photo::Photo;
use crate::photo_dialog;
use crate::reasons::said;
use crate::texts::paragraph;
use crate::theme::{self, StyledText as _, TextRole};

/// The account whose row is open.
pub(super) struct OpenAccount {
    pub(super) account: AccountId,
    name: Entity<InputState>,
    /// The name as it was last saved, which Esc brings back.
    saved: String,
    /// The user typed in the field, or pressed Return in it, since the name was last saved.
    touched: bool,
    /// The focus of `Change photo…`, which the dialog gives back.
    photo: FocusHandle,
    pub(super) checks: Checks,
    in_view: Rc<Cell<bool>>,
    /// Whether how the connection test went was scrolled into view, since a test while the row is open.
    tested_in_view: Rc<Cell<bool>>,
    /// The field for the contacts server, once the usual one has no address book.
    contacts_server: Option<Entity<InputState>>,
    _events: [Subscription; 2],
}

impl OpenAccount {
    /// The name in its field.
    pub(super) fn typed(&self, cx: &App) -> SharedString {
        self.name.read(cx).value()
    }
}

impl SettingsScreen {
    pub(super) fn accounts(&mut self, window: &Window, cx: &Context<Self>) -> Vec<Group> {
        let accounts = self.mail.read(cx).accounts();
        for state in accounts {
            self.rows
                .entry(state.account.id)
                .or_insert_with(|| cx.focus_handle());
        }
        let listed = accounts
            .iter()
            .map(|state| self.account_row(state, window, cx).into_any_element());
        vec![Group::default().child(rows(
            listed.chain([
                Self::add_row(
                    "settings-add-account",
                    IconName::Plus,
                    text!("accounts.add"),
                    SettingsEvent::AddAccount,
                    cx,
                ),
                Self::add_row(
                    "settings-import-mail",
                    IconName::FolderInput,
                    text!("accounts.import"),
                    SettingsEvent::ImportMail,
                    cx,
                ),
            ]),
            cx,
        ))]
    }

    /// A row that brings more mail in, by asking for `event`.
    fn add_row(
        id: &'static str,
        icon: IconName,
        label: SharedString,
        event: SettingsEvent,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let button = Button::new(id)
            .ghost()
            .mt(space.sm)
            .ml(-space.sm)
            .h(theme::accounts::settings_add_height())
            .px(space.sm)
            .rounded(theme::accounts::control_radius())
            .accessibility_label(label.clone())
            .child(
                h_flex()
                    .gap(space.md)
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(theme::accounts::settings_avatar())
                            .rounded(theme.radius_full())
                            .bg(theme.muted)
                            .child(Icon::new(icon)),
                    )
                    .child(div().text_role(TextRole::Label).child(label)),
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(event)));
        h_flex().child(button).into_any_element()
    }

    /// An account: its name and address, and when it last synced or what stops it with the fix. Open, all
    /// that can be done to it.
    fn account_row(&self, state: &AccountState, window: &Window, cx: &Context<Self>) -> Row {
        let theme = cx.theme();
        let id = state.account.id;
        let (seen_as, email) = (state.seen_as(), state.email());
        let title = match seen_as == email {
            true => state.title(),
            false => seen_as,
        };
        let open = self.account.as_ref().filter(|open| open.account == id);
        let trouble = Trouble::of(state);
        let status = match (&trouble, state.synced_at) {
            (Some(trouble), _) => trouble.text.to_string(),
            (None, Some(at)) if state.status == Status::UpToDate => {
                let at = format::short(at, SystemTime::now(), &TimeZone::system());
                text!("accounts.updated", at = at).into()
            }
            _ => state
                .status_line()
                .unwrap_or_else(|| text!("accounts.up_to_date").to_string()),
        };
        let named = title != email;
        let spoken = match named {
            true => format!("{title}, {email}, {status}"),
            false => format!("{title}, {status}"),
        };
        let note = v_flex()
            .children(named.then(|| address_line(&email)))
            .children(trouble.as_ref().map(|trouble| trouble.line(cx)));
        let this = cx.weak_entity();
        Row::new(title.clone())
            .height(theme::accounts::account_row_height())
            .note(note)
            .spoken(spoken)
            .map(|row| match &trouble {
                Some(trouble) => {
                    let fix = trouble.fix;
                    row.control(
                        small_button(format!("fix-account-{}", id.0), fix.label(), cx).on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::FixAccount(id, fix))),
                        ),
                    )
                }
                None => row.state(Standing {
                    icon: None,
                    words: status.into(),
                    needs: false,
                }),
            })
            .when(open.is_none(), |row| {
                row.lead(
                    Avatar::new(&title, &email)
                        .photo(state.photo.clone())
                        .large(theme::accounts::settings_avatar(), TextRole::PaneTitle),
                )
                .failed(self.failed(&account_id(id), cx))
            })
            .opens(
                account_id(id),
                open.map(|open| {
                    v_flex()
                        .relative()
                        .w_full()
                        .pt(theme.spacing_tokens().sm)
                        .gap(theme.spacing_tokens().lg)
                        .child(self.who(open, state, &title, window, cx))
                        .child(seen_by(state, cx))
                        .child(self.on_gravatar(state, cx))
                        .children(self.contacts_sync(open, state, window, cx))
                        .child(self.servers(state, cx))
                        .children(self.check_line(open, cx))
                        .child(self.sender_checks(&open.checks, cx))
                        .child(reveal(
                            &self.scroll,
                            &open.in_view,
                            theme::accounts::account_row_height(),
                            cx,
                        ))
                }),
                move |open, _, window, cx| {
                    this.update(cx, |this, cx| match open {
                        true => this.open_account(id, window, cx),
                        false => this.close_account(window, cx),
                    })
                    .ok();
                },
            )
            .focus(self.rows.get(&id))
    }

    pub(super) fn open_account(&mut self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_account(window, cx);
        let Some(identities) = self.mail.read(cx).identities(account) else {
            return;
        };
        let identity = identities.default_identity();
        let saved = identity.name.unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(saved.clone())
                .placeholder(identity.email)
        });
        let events = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } | InputEvent::Change = event
                && let Some(open) = &mut this.account
            {
                open.touched = true;
            }
            if let InputEvent::PressEnter { .. } | InputEvent::Blur = event {
                this.save_name(window, cx);
            }
        });
        let renames = cx.observe_in(&self.mail, window, |this, _, window, cx| {
            this.follow_name(window, cx);
        });
        self.account = Some(OpenAccount {
            account,
            name,
            saved,
            touched: false,
            photo: cx.focus_handle(),
            checks: Checks::of(account, &self.mail, window, cx),
            in_view: Rc::default(),
            tested_in_view: Rc::new(Cell::new(true)),
            contacts_server: None,
            _events: [events, renames],
        });
        cx.notify();
    }

    /// Closes the row that is open, if one is, and saves the name typed in it.
    pub(super) fn close_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_name(window, cx);
        self.account = None;
        cx.notify();
    }

    /// Shows the open account's name when something else than its field changed it, but not over one being
    /// typed.
    fn follow_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.account else { return };
        let Some(identities) = self.mail.read(cx).identities(open.account) else {
            return;
        };
        let named = identities.default_identity().name.unwrap_or_default();
        if named == open.saved {
            return;
        }
        open.saved = named;
        if !open.touched {
            self.bring_name_back(window, cx);
        }
    }

    /// Saves the name typed in the open account, if it isn't the one it has. An account may still have a
    /// name only this computer sees, from when it had one apart; what the user leaves in the field then
    /// replaces that too.
    pub(super) fn keep_name(&mut self, cx: &mut App) -> Option<Result<(), NotKept>> {
        let open = self.account.as_mut()?;
        let touched = std::mem::take(&mut open.touched);
        let name = open.typed(cx).trim().to_owned();
        let account = open.account;
        let named_here = self.mail.read(cx).named_here(account);
        if name == open.saved && !(touched && named_here) {
            return None;
        }
        let kept = self
            .mail
            .update(cx, |mail, cx| mail.rename_account(account, &name, cx));
        if kept.is_ok() {
            open.saved = name;
        }
        Some(kept)
    }

    fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.account.as_ref().map(|open| open.account) else {
            return;
        };
        if let Some(kept) = self.keep_name(cx)
            && !self.report(account_id(account), kept.map_err(said), cx)
        {
            self.bring_name_back(window, cx);
        }
    }

    /// Puts the saved name in the field again. Whether another one was in it.
    fn bring_name_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = &mut self.account else {
            return false;
        };
        open.touched = false;
        let saved = open.saved.clone();
        open.name.update(cx, |name, cx| {
            let typed = *name.value() != *saved;
            if typed {
                name.set_value(saved, window, cx);
            }
            typed
        })
    }

    fn change_photo(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.account {
            photo_dialog::open(self.mail.clone(), open.account, &open.photo, window, cx);
        }
    }

    /// The open account's photo, and the name others see.
    fn who(
        &self,
        open: &OpenAccount,
        state: &AccountState,
        title: &str,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let id = open.account;
        let photo = div()
            .id(SharedString::from(format!("photo-badge-{}", id.0)))
            .relative()
            .flex_shrink_0()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.change_photo(window, cx)))
            .child(
                Avatar::new(title, &state.email())
                    .photo(state.photo.clone())
                    .large(theme::accounts::settings_photo(), TextRole::StepTitle),
            )
            .child(
                div()
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(theme::accounts::settings_photo_badge())
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius_full())
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(Icon::new(IconName::Camera)),
            );
        let failed = self.failed(&account_id(id), cx);
        let label = text!("accounts.name_others_see");
        let field = page_field(&open.name, false, failed.is_some(), window, cx).aria_label(label.clone());
        let name = div()
            .id("account-name")
            .test_support()
            .w(theme::accounts::name_field_width())
            .max_w_full()
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                if !this.bring_name_back(window, cx) {
                    cx.propagate();
                }
            }))
            .child(field);
        h_flex().w_full().items_start().gap(space.xl).child(photo).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .gap(space.md)
                .child(labelled(label, name, cx).children(failed))
                .child(
                    small_button(
                        format!("photo-account-{}", id.0),
                        text!("accounts.change_photo"),
                        cx,
                    )
                    .track_focus(&open.photo)
                    .on_click(cx.listener(|this, _, window, cx| this.change_photo(window, cx))),
                ),
        )
    }

    /// Whether Gravatar has a picture for the account's address, which nobody asks before the user does.
    fn on_gravatar(&self, state: &AccountState, cx: &Context<Self>) -> Row {
        let id = state.account.id;
        let (found, line) = match state.on_gravatar().map(|answered| answered.photo.is_some()) {
            Some(true) => (true, text!("accounts.gravatar_found")),
            Some(false) => (false, text!("accounts.gravatar_none")),
            None => (false, text!("accounts.gravatar_not_asked")),
        };
        let lookup = self.lookups.get(&id);
        let failed = match lookup {
            Some(Check::Failed(reason)) if !found => Some(
                error_line(reason.clone(), cx)
                    .id(SharedString::from(format!("gravatar-failed-{}", id.0)))
                    .test_support()
                    .aria_label(reason.clone())
                    .into_any_element(),
            ),
            _ => None,
        };
        Row::new(text!("accounts.on_gravatar"))
            .note(
                div()
                    .id(SharedString::from(format!("on-gravatar-{}", id.0)))
                    .test_support()
                    .aria_label(line.clone())
                    .child(line),
            )
            .failed(failed)
            .map(|row| match found {
                true => row.state(Standing {
                    icon: Some(IconName::CircleCheck),
                    words: text!("accounts.gravatar_on"),
                    needs: false,
                }),
                false => {
                    let looking = matches!(lookup, Some(Check::Running));
                    let label = match looking {
                        true => text!("accounts.looking"),
                        false => text!("accounts.look_now"),
                    };
                    let email = state.email();
                    row.control(
                        small_button(format!("look-now-{}", id.0), label, cx)
                            .disabled(looking)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.look_on_gravatar(id, email.clone(), cx);
                            })),
                    )
                }
            })
    }

    fn look_on_gravatar(&mut self, account: AccountId, address: String, cx: &mut Context<Self>) {
        let answer = self.mail.update(cx, |mail, cx| mail.ask_gravatar(account, cx));
        self.lookups.insert(account, Check::Running);
        cx.spawn(async move |this, cx| {
            let answer = answer.await.map(drop);
            this.update(cx, |this, cx| {
                match answer {
                    Ok(()) | Err(Missing::None) => this.lookups.remove(&account),
                    Err(missing) => this
                        .lookups
                        .insert(account, Check::Failed(missing.reason(&address).into())),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Whether the account's contacts sync with the address book on its server, which nothing asks before the
    /// user does. An account signed in with OAuth has no password to ask with.
    fn contacts_sync(
        &self,
        open: &OpenAccount,
        state: &AccountState,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if state.account.oauth.is_some() {
            return None;
        }
        let id = state.account.id;
        let mail = self.mail.read(cx);
        let (sync, server) = (
            mail.contacts_sync(),
            mail.store().contacts_server(id).ok().flatten(),
        );
        let looking = self.contacts_checks.get(&id);
        let running = self.syncing_contacts(id, cx);
        let failed = match looking {
            Some(Check::Failed(why)) => Some(why.clone()),
            _ => sync.failed(id).filter(|_| server.is_some()).map(reason),
        };
        let line = match server.as_deref().and_then(server_name) {
            Some(server) => {
                let with = text!("address_book.synced_with", server = server);
                let at = sync.synced_at(id).filter(|_| failed.is_none()).map(|at| {
                    let at = format::short(at, SystemTime::now(), &TimeZone::system());
                    text!("address_book.updated_at", at = at)
                });
                paragraph(&[Some(with), at].into_iter().flatten().collect::<Vec<_>>()).into()
            }
            None => text!("address_book.sync_offer"),
        };
        let label = match (running, server.is_some()) {
            (true, true) => text!("address_book.syncing"),
            (true, false) => text!("accounts.looking"),
            (false, true) => text!("address_book.sync_now"),
            (false, false) => text!("address_book.sync"),
        };
        let syncs = server.is_some();
        let button = small_button(format!("sync-contacts-{}", id.0), label, cx)
            .disabled(running)
            .on_click(cx.listener(move |this, _, window, cx| match syncs {
                true => this.mail.update(cx, |mail, cx| mail.sync_contacts_of(id, cx)),
                false => this.start_contacts_sync(window, cx),
            }));
        let stop = syncs.then(|| {
            small_button(
                format!("stop-contacts-{}", id.0),
                text!("address_book.stop_sync"),
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let stopped = this.mail.update(cx, |mail, cx| mail.stop_contacts_sync(id, cx));
                this.report(account_id(id), stopped, cx);
            }))
        });
        let space = cx.theme().spacing_tokens();
        let row = Row::new(text!("address_book.title"))
            .note(
                div()
                    .id(SharedString::from(format!("contacts-sync-{}", id.0)))
                    .test_support()
                    .aria_label(line.clone())
                    .child(line),
            )
            .failed(failed.map(|why| {
                error_line(why.clone(), cx)
                    .id(SharedString::from(format!("contacts-failed-{}", id.0)))
                    .test_support()
                    .aria_label(why)
                    .into_any_element()
            }))
            .control(h_flex().gap(space.sm).children(stop).child(button));
        let field = open.contacts_server.as_ref().filter(|_| !syncs).map(|field| {
            let label = text!("address_book.server");
            let input = page_field(field, false, false, window, cx).aria_label(label.clone());
            let input = div()
                .id("contacts-server")
                .test_support()
                .w(theme::accounts::name_field_width())
                .max_w_full()
                .child(input);
            labelled(label, input, cx)
        });
        Some(v_flex().w_full().gap(space.md).child(row).children(field))
    }

    fn syncing_contacts(&self, account: AccountId, cx: &Context<Self>) -> bool {
        matches!(self.contacts_checks.get(&account), Some(Check::Running))
            || self.mail.read(cx).contacts_sync().running(account)
    }

    /// Looks for the open account's address book where it usually is, or on the server typed, and syncs with
    /// it from then on. Without one, asks for its server.
    fn start_contacts_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.account else { return };
        let account = open.account;
        if self.syncing_contacts(account, cx) {
            return;
        }
        let mail = self.mail.read(cx);
        let Some(usual) = mail.account(account).map(|saved| usual_server(saved).to_owned()) else {
            return;
        };
        let typed = open
            .contacts_server
            .as_ref()
            .map(|field| field.read(cx).value().trim().to_owned());
        let server = typed.filter(|typed| !typed.is_empty()).unwrap_or(usual);
        let starting = self.mail.update(cx, |mail, cx| {
            mail.start_contacts_sync(account, server.clone(), cx)
        });
        self.contacts_checks.insert(account, Check::Running);
        cx.spawn_in(window, async move |this, cx| {
            let started = starting.await;
            this.update_in(cx, |this, window, cx| {
                match started {
                    Ok(()) => {
                        this.contacts_checks.remove(&account);
                    }
                    Err(error) => {
                        this.contacts_checks
                            .insert(account, Check::Failed(reason(&error)));
                        this.ask_contacts_server(account, &error, server, window, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Shows the field for `account`'s contacts server, with the one that didn't do or the one it sent
    /// Merle to.
    fn ask_contacts_server(
        &mut self,
        account: AccountId,
        error: &contacts::Error,
        server: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.account.as_mut().filter(|open| open.account == account) else {
            return;
        };
        let server = match error {
            contacts::Error::Elsewhere(url) => url.clone(),
            _ => server,
        };
        match &open.contacts_server {
            Some(field) => field.update(cx, |field, cx| field.set_value(server, window, cx)),
            None => {
                let field = cx.new(|cx| InputState::new(window, cx).default_value(server));
                cx.subscribe_in(&field, window, |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.start_contacts_sync(window, cx);
                    }
                })
                .detach();
                field.update(cx, |field, cx| field.focus(window, cx));
                open.contacts_server = Some(field);
            }
        }
    }

    /// The buttons for the account's servers, and the one that removes it, apart from them.
    fn servers(&self, state: &AccountState, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let id = state.account.id;
        let label = SharedString::from(state.label());
        let testing = matches!(self.checks.get(&id), Some(Check::Running));
        let destroys = ButtonCustomVariant::new(cx)
            .foreground(theme.danger)
            .hover(theme.muted)
            .active(theme.muted);
        h_flex()
            .w_full()
            .gap(space.sm)
            .child(
                small_button(format!("edit-account-{}", id.0), text!("accounts.servers"), cx)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::EditAccount(id)))),
            )
            .child(
                small_button(format!("test-account-{}", id.0), text!("accounts.test"), cx)
                    .disabled(testing)
                    .on_click(cx.listener(move |this, _, _, cx| this.check(id, cx))),
            )
            .child(div().flex_1())
            .child(
                Button::new(SharedString::from(format!("remove-account-{}", id.0)))
                    .custom(destroys)
                    .h(theme::control_height())
                    .px(space.sm)
                    .mr(-space.sm)
                    .rounded(theme::accounts::small_radius())
                    .label(text!("accounts.remove"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // The dialog gives the focus back, and this button may be gone by then.
                        this.focus.focus(window, cx);
                        this.confirm_remove(id, label.clone(), window, cx);
                    })),
            )
    }

    /// Notes how the connection test of `account` stands.
    pub(super) fn tested(&mut self, account: AccountId, check: Check, cx: &mut Context<Self>) {
        self.checks.insert(account, check);
        if let Some(open) = self.account.as_mut().filter(|open| open.account == account) {
            open.tested_in_view.set(false);
        }
        cx.notify();
    }

    /// How the connection test of the account that is `open` went.
    fn check_line(&self, open: &OpenAccount, cx: &App) -> Option<impl IntoElement + use<>> {
        let theme = cx.theme();
        let account = open.account;
        let (line, colour): (SharedString, _) = match self.checks.get(&account)? {
            Check::Running => (text!("accounts.connecting"), theme.muted_foreground),
            Check::Passed => (text!("accounts.connected"), theme.muted_foreground),
            Check::Failed(error) => (error.clone(), theme.danger),
        };
        Some(
            div()
                .id(SharedString::from(format!("account-check-{}", account.0)))
                .test_support()
                .relative()
                .text_role(TextRole::Chrome)
                .text_color(colour)
                .child(div().child(line.clone()).test_text(line))
                .child(reveal(&self.scroll, &open.tested_in_view, Rems::default(), cx)),
        )
    }
}

/// What each kind of reader sees beside the account's mail: a photo only where Merle knows it is there.
fn seen_by(state: &AccountState, cx: &App) -> Div {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let (seen_as, email) = (state.seen_as(), state.email());
    let letter = initial(&seen_as);
    let sees = |key: &str, who: SharedString, photo: Option<Photo>| {
        let sight = match photo {
            Some(_) => text!("accounts.sees_photo"),
            None => text!("accounts.sees_letter", letter = letter),
        };
        h_flex()
            .id(SharedString::from(format!("seen-by-{key}")))
            .test_support()
            .aria_label(text!("accounts.who_sees", who = who, sight = sight))
            .flex_1()
            .min_w_0()
            .gap(space.md)
            .child(
                Avatar::new(&seen_as, &email)
                    .photo(photo)
                    .large(theme::accounts::settings_avatar(), TextRole::PaneTitle),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .text_role(TextRole::Chrome)
                            .font_weight(FontWeight::MEDIUM)
                            .child(who),
                    )
                    .child(muted_line(sight, cx)),
            )
    };
    let on_gravatar = state.on_gravatar().and_then(|answered| answered.photo.clone());
    v_flex()
        .w_full()
        .gap(space.md)
        .px(space.lg)
        .py(space.lg)
        .rounded(theme.radius_lg)
        .bg(theme.muted)
        .child(muted_line(text!("accounts.no_photo_in_mail"), cx))
        .child(
            h_flex()
                .w_full()
                .items_start()
                .gap(space.lg)
                .child(sees("gravatar", text!("accounts.apps_ask_gravatar"), on_gravatar))
                .child(sees("others", text!("accounts.everyone_else"), None)),
        )
}

/// The id of an account's row.
fn account_id(account: AccountId) -> SharedString {
    format!("account-{}", account.0).into()
}

/// A menu item found by `id`, in `error` when it destroys something.
pub(crate) fn item(id: String, icon: IconName, label: SharedString, destroys: bool) -> PopupMenuItem {
    let (id, shown) = (SharedString::from(id), label.clone());
    PopupMenuItem::element(move |_, cx| {
        let theme = cx.theme();
        h_flex()
            .id(id.clone())
            .test_support()
            .h(theme::accounts::menu_item_height())
            .gap(theme.spacing_tokens().sm)
            .when(destroys, |item| item.text_color(theme.danger))
            .child(Icon::new(icon))
            .child(shown.clone())
    })
    .accessibility_label(label)
}
