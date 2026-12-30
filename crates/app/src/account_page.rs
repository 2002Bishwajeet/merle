//! The pages on the sheet that add an account or change one (docs/DESIGN.md, "Adding another
//! account"): the questions of [`AccountSetup`] under a way back, then the account that is in, with
//! its first mail and its encryption key.

use std::time::SystemTime;

use engine::AccountId;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Escape;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyBinding, ObjectFit, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, TestSupportExt as _,
    Window, actions, div, img, prelude::FluentBuilder as _,
};
use mail_pgp::own_encryption_key;

use crate::assets::Etching;
use crate::components::{
    Avatar, address_lines, error_line, first_sync, muted_line, page_button, page_heading, photo_offer,
    small_button,
};
use crate::mail::homebase::HomebaseAccount;
use crate::mail::{Mail, NotKept, SyncProgress};
use crate::photo_dialog;
use crate::quiet::{Print, printed};
use crate::reasons::said;
use crate::settings::fingerprint;
use crate::setup::homebase::summary;
use crate::setup::{AccountSetup, SetupEvent, SetupStage};
use crate::theme::{self, StyledText as _, TextRole};

actions!(account_page, [Leave]);

const KEY_CONTEXT: &str = "AccountPage";
/// The longest address a title takes, in characters.
const ADDRESS_IN_TITLE: usize = 26;

/// Binds Esc to the way back. Call once at startup.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Leave, Some(KEY_CONTEXT))]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountPageEvent {
    /// Back to where the page was opened from.
    Closed,
    /// To the Inbox of the account just added.
    OpenInbox(AccountId),
    /// To Settings › Encryption, to import a key.
    ImportKey,
}

/// What the page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Add,
    Edit(AccountId),
    /// Ask for the password, or the provider's sign-in, again.
    Renew(AccountId),
}

/// The account that is in.
struct Added {
    account: AccountId,
    /// The fingerprint of the key others encrypt to, once there is one.
    key: Option<String>,
    error: Option<SharedString>,
    /// What Homebase set up, when the account came from there.
    homebase: Option<HomebaseAccount>,
}

pub struct AccountPage {
    mail: Entity<Mail>,
    purpose: Purpose,
    setup: Entity<AccountSetup>,
    added: Option<Added>,
    /// What the way back from the first page is called.
    from: &'static str,
    /// Open inbox.
    button: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AccountPageEvent> for AccountPage {}

impl Focusable for AccountPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.added {
            Some(_) => self.button.clone(),
            None => self.setup.focus_handle(cx),
        }
    }
}

impl AccountPage {
    /// The page for `purpose`, opened `from` the place its way back names, or `None` when the
    /// account is gone.
    pub fn new(
        mail: Entity<Mail>,
        purpose: Purpose,
        from: &'static str,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let saved = |id: AccountId| {
            let accounts = mail.read(cx).accounts();
            let state = accounts.iter().find(|state| state.account.id == id)?;
            Some(state.account.clone())
        };
        let account = match purpose {
            Purpose::Add => None,
            Purpose::Edit(id) | Purpose::Renew(id) => Some(saved(id)?),
        };
        let forms = mail.clone();
        let setup = cx.new(|cx| match (&account, purpose) {
            (Some(account), Purpose::Renew(_)) => AccountSetup::renew(forms, account, window, cx),
            (Some(account), _) => AccountSetup::edit(forms, account, window, cx),
            (None, _) => AccountSetup::add(forms, window, cx),
        });
        Some(cx.new(|cx| {
            let subscriptions = [
                cx.subscribe_in(&setup, window, |this: &mut Self, _, event, window, cx| {
                    match (event, this.purpose) {
                        (SetupEvent::Added, Purpose::Add) => this.show_added(window, cx),
                        _ => cx.emit(AccountPageEvent::Closed),
                    }
                }),
                cx.observe(&setup, |_, _, cx| cx.notify()),
            ];
            Self {
                mail,
                purpose,
                setup,
                added: None,
                from,
                button: cx.focus_handle().tab_stop(true),
                _subscriptions: subscriptions,
            }
        }))
    }

    /// Whether the page adds an account.
    pub fn adds(&self) -> bool {
        self.purpose == Purpose::Add
    }

    pub fn setup(&self) -> &Entity<AccountSetup> {
        &self.setup
    }

    /// Whether nothing is being looked up or checked.
    pub fn settled(&self, cx: &App) -> bool {
        let setup = self.setup.read(cx);
        !setup.checking() && !setup.looking_up()
    }

    /// The account is in: its first mail, and the key others encrypt to, if the store has one for
    /// its address.
    fn show_added(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let homebase = self.setup.read(cx).homebase_added();
        let accounts = self.mail.read(cx).accounts();
        let newest = match homebase {
            // It may have been here already, with a password that Homebase now replaced.
            Some(added) => accounts.iter().find(|state| state.account.id == added.account),
            None => accounts.last(),
        };
        let Some((account, email)) = newest.map(|state| (state.account.id, state.email())) else {
            return cx.emit(AccountPageEvent::Closed);
        };
        let keys = self
            .mail
            .update(cx, |mail, _| mail.public_keys())
            .inspect_err(|error| log::warn!("the secret keys can't be read: {error}"))
            .unwrap_or_default();
        self.added = Some(Added {
            account,
            key: own_encryption_key(&keys, &email, SystemTime::now()).map(|key| key.fingerprint().0),
            error: None,
            homebase,
        });
        self._subscriptions[1] = cx.observe(&self.mail, |_, _, cx| cx.notify());
        self.button.focus(window, cx);
        cx.notify();
    }

    fn create_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(added) = &mut self.added else { return };
        let made = self.mail.update(cx, |mail, _| {
            let accounts = mail.accounts();
            let state = accounts.iter().find(|state| state.account.id == added.account);
            let owner = state
                .ok_or_else(|| said(NotKept::Removed))?
                .account
                .identities
                .default_identity()
                .address();
            mail.generate_key(&owner)
        });
        match made {
            Ok(key) => {
                added.key = Some(key.fingerprint().0);
                added.error = None;
                self.button.focus(window, cx);
            }
            Err(error) => added.error = Some(format!("The key wasn't made: {error}").into()),
        }
        cx.notify();
    }

    /// The way back: to the address from the sign-in, to the Inbox once the account is in, else to
    /// where the page was opened from. Does nothing while a password is being checked.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(added) = &self.added {
            return cx.emit(AccountPageEvent::OpenInbox(added.account));
        }
        if !self.can_leave(cx) {
            return;
        }
        match self.setup.read(cx).stage() {
            Some(SetupStage::SignIn | SetupStage::Homebase) => self
                .setup
                .update(cx, |setup, cx| setup.back_to_address(window, cx)),
            _ => cx.emit(AccountPageEvent::Closed),
        }
    }

    fn can_leave(&self, cx: &App) -> bool {
        let setup = self.setup.read(cx);
        !setup.checking() || setup.signing_in()
    }

    fn back_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let label = match self.setup.read(cx).stage() {
            Some(SetupStage::SignIn | SetupStage::Homebase) => "Address",
            _ => self.from,
        };
        let (left, top) = theme::accounts::page_back();
        let theme = cx.theme();
        div().absolute().left(left).top(top).child(
            Button::new("page-back")
                .ghost()
                .h(theme::control_height())
                .rounded(theme::accounts::small_radius())
                .text_color(theme.muted_foreground)
                .icon(Icon::new(IconName::ChevronLeft))
                .label(label)
                .disabled(!self.can_leave(cx))
                .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
        )
    }

    fn added_page(&self, added: &Added, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let accounts = self.mail.read(cx).accounts();
        let state = accounts.iter().find(|state| state.account.id == added.account)?;
        let email = state.email();
        let (title, address) = match email.chars().count() > ADDRESS_IN_TITLE {
            true => ("Your account is in Merle".to_owned(), Some(address_lines(&email))),
            false => (format!("{email} is in Merle"), None),
        };
        let counted =
            |progress: &SyncProgress| format!("{}. You can start reading.", progress.arrived_line());
        let (bar, line) = first_sync(state, counted, "Your mail is here.");
        let (size, ring, out) = theme::accounts::tick();
        let tick = div()
            .absolute()
            .right(-out)
            .bottom(-out)
            .size(size)
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_full())
            .border(ring)
            .border_color(theme.background)
            .bg(theme.success)
            .child(
                Icon::new(IconName::Check)
                    .size(TextRole::Chip.size())
                    .text_color(theme.success_foreground),
            );
        let progress = v_flex()
            .gap(space.sm)
            .child(
                div()
                    .h(theme::accounts::progress_height())
                    .children(bar.map(|bar| {
                        bar.progress("added-progress", "Mail fetched")
                            .h(theme::accounts::progress_height())
                    })),
            )
            .child(
                muted_line(line.clone(), cx)
                    .id("added-line")
                    .test_support()
                    .aria_label(line)
                    .tabular_figures(),
            );
        Some(
            v_flex()
                .id("account-added")
                .test_support()
                .gap(space.xl)
                .child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .self_start()
                        .child(
                            Avatar::new(&email, &email)
                                .photo(state.photo.clone())
                                .large(theme::accounts::page_avatars().1, TextRole::ViewTitle),
                        )
                        .child(tick),
                )
                .child(
                    v_flex()
                        .gap(space.lg)
                        .child(
                            v_flex()
                                .gap(space.xs)
                                .child(page_heading(title, None, cx))
                                .children(address.map(|address| {
                                    address
                                        .text_role(TextRole::List)
                                        .text_color(theme.muted_foreground)
                                })),
                        )
                        .child(progress),
                )
                .child(
                    h_flex().child(
                        page_button("open-inbox", "Open inbox", false, cx)
                            .track_focus(&self.button)
                            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
                    ),
                )
                .child(self.encryption(added, cx))
                .children(photo_offer(
                    state,
                    "added-add-photo",
                    {
                        let account = added.account;
                        cx.listener(move |this, _, window, cx| {
                            photo_dialog::open(this.mail.clone(), account, &this.button, window, cx);
                        })
                    },
                    cx,
                ))
                .into_any_element(),
        )
    }

    fn encryption(&self, added: &Added, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let heading = |text: SharedString| {
            div()
                .text_role(TextRole::List)
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        v_flex()
            .mt(space.lg)
            .pt(space.xl)
            .border_t_1()
            .border_color(theme.border)
            .gap(space.xs)
            .map(|section| match (&added.key, &added.homebase) {
                (_, Some(homebase)) => section
                    .child(heading(text!("homebase.added_title")))
                    .child(summary(homebase, cx)),
                (Some(key), None) => section
                    .child(heading("The encryption key is ready".into()))
                    .child(
                        div()
                            .id("added-key")
                            .test_support()
                            .aria_label(key.clone())
                            .text_color(theme.muted_foreground)
                            .child(fingerprint(key, cx)),
                    )
                    .child(muted_line("Back it up in Settings › Encryption.", cx)),
                (None, None) => section
                    .child(heading("Encrypted mail".into()))
                    .child(muted_line(
                        "People can only encrypt to this address once it has a key. You can add one later in \
                         Settings.",
                        cx,
                    ))
                    .children(added.error.clone().map(|error| error_line(error, cx)))
                    .child(
                        h_flex()
                            .pt(space.sm)
                            .gap(space.sm)
                            .child(
                                small_button("create-key", "Create a key", cx)
                                    .on_click(cx.listener(|this, _, window, cx| this.create_key(window, cx))),
                            )
                            .child(
                                Button::new("import-key")
                                    .ghost()
                                    .h(theme::control_height())
                                    .rounded(theme::accounts::small_radius())
                                    .label("Use my own…")
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(AccountPageEvent::ImportKey)),
                                    ),
                            ),
                    ),
            })
    }
}

impl Render for AccountPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let (width, left, top) = theme::accounts::page_column();
        let wide =
            window.viewport_size().width >= theme::accounts::page_art_below().to_pixels(window.rem_size());
        let art = wide && (self.added.is_some() || self.setup.read(cx).asks_one_thing(cx));
        let bridge = art.then(|| bridge(window, cx));
        let page = match &self.added {
            Some(added) => self
                .added_page(added, cx)
                .unwrap_or_else(|| div().into_any_element()),
            None => self.setup.clone().into_any_element(),
        };
        div()
            .id("account-page")
            .test_support()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            // The field in use keeps Esc from the binding.
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.leave(window, cx)))
            .relative()
            .size_full()
            .children(bridge)
            .child(
                div()
                    .id("account-page-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .relative()
                            .pt(top)
                            .pb(space.xxl)
                            .pl(left)
                            .when(self.added.is_none(), |column| column.child(self.back_button(cx)))
                            .child(div().w(width).child(page)),
                    ),
            )
    }
}

/// Meryon's bridge in the theme's `cta`, beside the column.
fn bridge(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let (size, right, top) = theme::accounts::page_art();
    let print = Print {
        tint: theme::accounts::etching_tint(cx.theme()),
        size: Some(size.to_device_pixels(window.scale_factor())),
    };
    let image = printed(Etching::Bridge, print, window, cx);
    div()
        .absolute()
        .right(right)
        .top(top)
        .w(size.width)
        .h(size.height)
        .children(image.map(|image| img(image).size_full().object_fit(ObjectFit::Contain)))
}

#[cfg(test)]
mod tests;
