//! The account button in the top bar and its menu (docs/DESIGN.md, "Shell"): who is shown, the
//! other accounts, and the one way to add another from the mail.

use engine::AccountId;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::{
    Anchor, App, FocusHandle, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, WeakEntity, div, prelude::FluentBuilder as _,
};

use crate::account_trouble::Trouble;
use crate::components::{Avatar, Hint, Hinted as _, address_line, address_lines};
use crate::inbox::{AddAccount, Inbox};
use crate::mail::AccountState;
use crate::photo::Photo;
use crate::settings;
use crate::theme::{self, StyledText as _, TextRole};

/// An account as the menu shows it.
#[derive(Clone)]
struct Card {
    id: AccountId,
    title: SharedString,
    email: SharedString,
    /// Whether the user named the account; two of them can share the name their mail goes out with.
    named: bool,
    photo: Option<Photo>,
    trouble: Option<Trouble>,
    /// The letter the people written to see, while a photo is offered. Trouble comes first.
    offer: Option<SharedString>,
}

impl Card {
    fn new(state: &AccountState) -> Self {
        let trouble = Trouble::of(state);
        let urgent = trouble.as_ref().is_some_and(|trouble| trouble.urgent);
        Self {
            id: state.account.id,
            title: state.title().into(),
            email: state.email().into(),
            named: state.account.name.as_ref().is_some_and(|name| !name.is_empty()),
            photo: state.photo.clone(),
            trouble,
            offer: state.photo_offer().filter(|_| !urgent),
        }
    }

    /// The address, unless it is the title already.
    fn address(&self) -> Option<&SharedString> {
        (self.title != self.email).then_some(&self.email)
    }

    fn avatar(&self) -> Avatar {
        Avatar::new(&self.title, &self.email).photo(self.photo.clone())
    }

    fn spoken(&self) -> SharedString {
        [
            Some(&self.title),
            self.address(),
            self.trouble.as_ref().map(|trouble| &trouble.text),
        ]
        .into_iter()
        .flatten()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
        .into()
    }

    /// The account the window shows, at the top of the menu.
    fn head(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (size, _) = theme::accounts::menu_avatars();
        let title = div().text_role(TextRole::PaneTitle);
        h_flex()
            .gap(space.md)
            .py(space.sm)
            .child(self.avatar().large(size, TextRole::ViewTitle))
            .child(
                v_flex()
                    .w(theme::accounts::menu_text_width(size))
                    .map(|words| match self.address() {
                        Some(address) => words.child(title.truncate().child(self.title.clone())).child(
                            address_lines(address)
                                .text_role(TextRole::Chrome)
                                .text_color(theme.muted_foreground),
                        ),
                        None => words.child(address_line(&self.email).text_role(TextRole::Label)),
                    })
                    .children(self.trouble.as_ref().map(|trouble| trouble.brief_line(cx))),
            )
    }

    /// Another account. Its trouble takes the place of its address, and the address that of a name
    /// the user didn't give it.
    fn row(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (_, size) = theme::accounts::menu_avatars();
        menu_row(
            self.avatar().diameter(size),
            v_flex()
                .w(theme::accounts::menu_text_width(size))
                .child(match self.address() {
                    Some(_) if self.named || self.trouble.is_none() => div()
                        .truncate()
                        .text_role(TextRole::List)
                        .child(self.title.clone()),
                    _ => address_line(&self.email).text_role(TextRole::List),
                })
                .map(|words| match (&self.trouble, self.address()) {
                    (Some(trouble), _) => words.child(trouble.brief_line(cx)),
                    (None, Some(address)) => words.child(
                        address_line(address)
                            .text_role(TextRole::Chrome)
                            .text_color(theme.muted_foreground),
                    ),
                    (None, None) => words,
                }),
            cx,
        )
    }
}

/// A 52 px row of the menu: a 32 px circle and what it stands for.
fn menu_row(circle: impl IntoElement, words: impl IntoElement, cx: &App) -> gpui_kit::Div {
    h_flex()
        .min_h(theme::accounts::menu_row_height())
        .gap(cx.theme().spacing_tokens().md)
        .child(circle)
        .child(words)
}

/// The avatar of `shown`, or of the first account while the window shows several, over the menu.
/// The dot says that account needs the user. `focus` is the button's own.
pub(crate) fn account_button(
    accounts: &[AccountState],
    shown: Option<AccountId>,
    focus: &FocusHandle,
    inbox: WeakEntity<Inbox>,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let mut others: Vec<Card> = accounts.iter().map(Card::new).collect();
    let face = others.iter().position(|card| Some(card.id) == shown).unwrap_or(0);
    let head = (face < others.len()).then(|| others.remove(face));
    let name = match head.as_ref().and_then(|card| card.offer.as_ref()) {
        Some(_) => text!("accounts.title_no_photo"),
        None => text!("accounts.title"),
    };
    let button = Button::new("account")
        .ghost()
        .track_focus(focus)
        .accessibility_label(name);
    let button = match &head {
        Some(card) => {
            let urgent = card.trouble.as_ref().filter(|trouble| trouble.urgent);
            let (size, ring) = theme::accounts::trouble_dot();
            let inset = theme::accounts::trouble_dot_inset();
            let tooltip = match &card.trouble {
                Some(trouble) => format!("{}. {}", card.email, trouble.text).into(),
                None => card.email.clone(),
            };
            button
                .size(theme::accounts::button_size())
                .p_0()
                .rounded(theme.radius_full())
                .hint(Hint::new(tooltip), cx)
                .child(
                    div()
                        .relative()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(card.avatar().diameter(theme::accounts::button_avatar()))
                        .when(urgent.is_some(), |face| {
                            face.child(
                                div()
                                    .id("account-trouble")
                                    .test_support()
                                    .absolute()
                                    .top(inset)
                                    .right(inset)
                                    .size(size)
                                    .p(ring)
                                    .rounded(theme.radius_full())
                                    .bg(theme.sidebar)
                                    .child(div().size_full().rounded(theme.radius_full()).bg(theme.danger)),
                            )
                        })
                        .when(card.offer.is_some(), |face| face.child(photo_badge(cx))),
                )
        }
        None => button
            .icon(Icon::new(IconName::CircleUser))
            .hint(Hint::new(text!("accounts.title")), cx),
    };
    button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
        let width = theme::accounts::menu_width().to_pixels(window.rem_size());
        let show = |card: &Card| {
            let (inbox, id) = (inbox.clone(), card.id);
            move |_: &gpui_kit::ClickEvent, window: &mut gpui_kit::Window, cx: &mut App| {
                inbox
                    .update(cx, |inbox, cx| inbox.show_inbox_of(id, window, cx))
                    .ok();
            }
        };
        let menu = menu
            .min_w(width)
            .max_w(width)
            .max_h(theme::accounts::menu_max_height())
            .scrollable(true);
        let menu = match head.clone() {
            Some(card) => {
                let (spoken, on_click) = (card.spoken(), show(&card));
                let (id, trouble) = (card.id, card.trouble.clone());
                let offer = card.offer.clone();
                let menu = menu.item(
                    PopupMenuItem::element(move |_, cx| card.head(cx))
                        .accessibility_label(spoken)
                        .on_click(on_click),
                );
                let menu = match trouble {
                    Some(trouble) => menu.item(fix_item(id, &trouble, &inbox)),
                    None => menu,
                };
                match offer {
                    Some(letter) => menu
                        .item(offer_line(&letter))
                        .item(add_photo_item(id, &inbox))
                        .item(no_thanks_item(id, &inbox)),
                    None => menu.item(photo_item(id, &inbox)),
                }
                .separator()
            }
            None => menu,
        };
        others
            .iter()
            .fold(menu, |menu, card| {
                let (spoken, on_click, card) = (card.spoken(), show(card), card.clone());
                menu.item(
                    PopupMenuItem::element(move |_, cx| card.row(cx))
                        .accessibility_label(spoken)
                        .on_click(on_click),
                )
            })
            .item(add_item())
    })
}

/// What ends the shown account's trouble, drawn as a button under its address.
fn fix_item(account: AccountId, trouble: &Trouble, inbox: &WeakEntity<Inbox>) -> PopupMenuItem {
    let (fix, inbox) = (trouble.fix, inbox.clone());
    button_item("account-fix", fix.label(), true).on_click(move |_, window, cx| {
        inbox
            .update(cx, |inbox, cx| inbox.fix_account(account, fix, window, cx))
            .ok();
    })
}

/// A menu item drawn as a button in the column of the shown account's address.
fn button_item(id: &'static str, label: impl Into<SharedString>, outlined: bool) -> PopupMenuItem {
    let label = label.into();
    let spoken = label.clone();
    PopupMenuItem::element(move |_, cx| {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (avatar, _) = theme::accounts::menu_avatars();
        h_flex().py(space.xs).pl(avatar).child(
            h_flex()
                .id(id)
                .test_support()
                .ml(space.md)
                .h(theme::control_height())
                .px(space.md)
                .rounded(theme::accounts::small_radius())
                .when(outlined, |button| {
                    button
                        .border_1()
                        .border_color(theme::accounts::button_edge(theme))
                })
                .text_role(TextRole::Label)
                .font_weight(FontWeight::MEDIUM)
                .child(label.clone()),
        )
    })
    .accessibility_label(spoken)
}

/// Why a photo is offered, over its two answers.
fn offer_line(letter: &str) -> PopupMenuItem {
    let line: SharedString = text!("accounts.photo_offer", letter = letter);
    let spoken = line.clone();
    PopupMenuItem::element(move |_, cx| {
        let theme = cx.theme();
        let (avatar, _) = theme::accounts::menu_avatars();
        h_flex().pl(avatar).child(
            div()
                .id("account-photo-offer")
                .test_support()
                .ml(theme.spacing_tokens().md)
                .w(theme::accounts::menu_text_width(avatar))
                .text_role(TextRole::Chrome)
                .text_color(theme.muted_foreground)
                .child(line.clone()),
        )
    })
    .accessibility_label(spoken)
    .disabled(true)
}

fn add_photo_item(account: AccountId, inbox: &WeakEntity<Inbox>) -> PopupMenuItem {
    let inbox = inbox.clone();
    button_item("account-add-photo", text!("accounts.add_photo"), true).on_click(move |_, window, cx| {
        inbox
            .update(cx, |inbox, cx| inbox.choose_photo(account, window, cx))
            .ok();
    })
}

fn no_thanks_item(account: AccountId, inbox: &WeakEntity<Inbox>) -> PopupMenuItem {
    let inbox = inbox.clone();
    button_item("account-no-thanks", text!("accounts.no_thanks"), false).on_click(move |_, _, cx| {
        inbox
            .update(cx, |inbox, cx| inbox.decline_photo(account, cx))
            .ok();
    })
}

/// The plus on the account button's circle while the account has no photo.
fn photo_badge(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (size, ring) = theme::accounts::photo_badge();
    div()
        .id("account-photo-badge")
        .test_support()
        .absolute()
        .right_0()
        .bottom_0()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme.radius_full())
        .border(ring)
        .border_color(theme.sidebar)
        .bg(theme.primary)
        .child(
            Icon::new(IconName::Plus)
                .size(size - ring * 4.)
                .text_color(theme.primary_foreground),
        )
}

fn photo_item(account: AccountId, inbox: &WeakEntity<Inbox>) -> PopupMenuItem {
    let inbox = inbox.clone();
    settings::item(
        "account-photo".to_owned(),
        IconName::Image,
        text!("accounts.your_photo"),
        false,
    )
    .on_click(move |_, window, cx| {
        inbox
            .update(cx, |inbox, cx| inbox.choose_photo(account, window, cx))
            .ok();
    })
}

fn add_item() -> PopupMenuItem {
    PopupMenuItem::element(|_, cx| {
        let theme = cx.theme();
        let (_, size) = theme::accounts::menu_avatars();
        let plus = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(size)
            .rounded(theme.radius_full())
            .bg(theme.muted)
            .child(Icon::new(IconName::Plus));
        menu_row(
            plus,
            div().text_role(TextRole::List).child(text!("accounts.add")),
            cx,
        )
    })
    .accessibility_label(text!("accounts.add"))
    .action(Box::new(AddAccount))
}
