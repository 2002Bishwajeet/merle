//! Settings › Accounts (docs/DESIGN.md, "Settings"): a row for each account with what is wrong and
//! its fix, then what is downloaded, the categories of Inbox mail and how junk is told from good mail.

use std::path::PathBuf;
use std::time::SystemTime;

use engine::{AccountId, Category, DEFAULT_MAX_BODY, LEARN_FROM, Protocol};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, SharedString, Styled as _, Subscription,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use jiff::tz::TimeZone;

use super::{Check, MIB, SettingsEvent, SettingsScreen, on_screen};
use crate::account_trouble::Trouble;
use crate::components::{Avatar, address_line, choice, choices, muted_line, page_field, small_button};
use crate::dates;
use crate::mail::{AccountState, Status};
use crate::theme::{self, StyledText as _, TextRole};

/// An account's name being typed in its row.
pub(super) struct Renaming {
    account: AccountId,
    name: Entity<InputState>,
    _events: Subscription,
}

impl SettingsScreen {
    pub(super) fn accounts(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let space = cx.theme().spacing_tokens();
        let rows: Vec<AnyElement> = self
            .mail
            .read(cx)
            .accounts()
            .iter()
            .map(|state| self.account_row(state, window, cx))
            .collect();
        v_flex()
            .w_full()
            .gap(space.xxl + space.sm)
            .child(v_flex().w_full().children(rows).child(Self::add_row(cx)))
            .child(self.downloads(cx))
            .child(self.categories(window, cx))
            .children(self.junk(cx))
            .into_any_element()
    }

    fn add_row(cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let button = Button::new("settings-add-account")
            .ghost()
            .mt(space.sm)
            .ml(-space.sm)
            .h(theme::accounts::settings_add_height())
            .px(space.sm)
            .rounded(theme::accounts::control_radius())
            .accessibility_label("Add account")
            .child(
                h_flex()
                    .gap(space.lg)
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(theme::accounts::settings_avatar())
                            .rounded(theme.radius_full())
                            .bg(theme.muted)
                            .child(Icon::new(IconName::Plus)),
                    )
                    .child(div().text_role(TextRole::Label).child("Add account")),
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::AddAccount)));
        h_flex().child(button)
    }

    /// An account: its name and address, when it last synced or what stops it, the fix, and a menu
    /// of what else can be done to it.
    fn account_row(&self, state: &AccountState, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let id = state.account.id;
        let (title, email) = (state.title(), state.email());
        let trouble = Trouble::of(state);
        let renaming = self.renaming.as_ref().filter(|renaming| renaming.account == id);
        let line = match (&trouble, state.synced_at) {
            (Some(trouble), _) => trouble.line(cx).into_any_element(),
            (None, Some(at)) if state.status == Status::UpToDate => {
                let at = dates::short(at, SystemTime::now(), &TimeZone::system());
                muted_line(format!("Updated {at}"), cx).into_any_element()
            }
            _ => {
                let line = state.status_line().unwrap_or_else(|| "Up to date".to_owned());
                muted_line(line, cx).truncate().into_any_element()
            }
        };
        let strong = |text: Div| text.text_role(TextRole::List).font_weight(FontWeight::SEMIBOLD);
        let name = match renaming {
            Some(renaming) => self.name_field(&renaming.name, window, cx).into_any_element(),
            None if title != email => h_flex()
                .gap(space.sm)
                .child(
                    strong(
                        div()
                            .flex_shrink_0()
                            .max_w(theme::accounts::rename_width())
                            .truncate(),
                    )
                    .child(title.clone()),
                )
                .child(
                    address_line(&email)
                        .text_role(TextRole::List)
                        .text_color(theme.muted_foreground),
                )
                .into_any_element(),
            None => strong(address_line(&email)).into_any_element(),
        };
        let button = match (renaming, trouble) {
            (Some(_), _) => Some(
                small_button("save-name", "Save", cx)
                    .on_click(cx.listener(|this, _, window, cx| this.save_name(window, cx))),
            ),
            (None, Some(trouble)) => {
                let fix = trouble.fix;
                let button = small_button(format!("fix-account-{}", id.0), fix.label(), cx)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::FixAccount(id, fix))));
                Some(button)
            }
            (None, None) => None,
        };
        h_flex()
            .id(SharedString::from(format!("account-{}", id.0)))
            .test_support()
            .w_full()
            .min_h(theme::accounts::settings_row_height())
            .py(space.sm)
            .gap(space.lg)
            .border_b_1()
            .border_color(theme.border)
            .child(
                Avatar::new(&title, &email)
                    .photo(state.photo.clone())
                    .large(theme::accounts::settings_avatar(), TextRole::PaneTitle),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .child(line)
                    .children(self.check_line(id, cx)),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(space.lg)
                    .children(button)
                    .child(self.account_menu(state, cx)),
            )
            .into_any_element()
    }

    /// How the connection test went, or why a file can't be the photo.
    fn check_line(&self, account: AccountId, cx: &App) -> Option<impl IntoElement + use<>> {
        let theme = cx.theme();
        let (line, colour): (SharedString, _) = match self.checks.get(&account)? {
            Check::Running => ("Connecting\u{2026}".into(), theme.muted_foreground),
            Check::Passed => (
                "Connected. The server accepted the login.".into(),
                theme.muted_foreground,
            ),
            Check::Failed(error) => (error.clone(), theme.danger),
        };
        Some(
            div()
                .id(SharedString::from(format!("account-check-{}", account.0)))
                .test_support()
                .text_role(TextRole::Chrome)
                .text_color(colour)
                .child(line),
        )
    }

    /// The account's `⋯` menu: test the connection, edit its servers, rename it, choose or
    /// remove its photo, and last, apart and in `error`, remove it.
    fn account_menu(&self, state: &AccountState, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let id = state.account.id;
        let label: SharedString = state.label().into();
        let has_photo = state.photo.is_some();
        let testing = matches!(self.checks.get(&id), Some(Check::Running));
        Button::new(SharedString::from(format!("account-menu-{}", id.0)))
            .ghost()
            .size(theme::control_height())
            .rounded(theme::accounts::small_radius())
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(format!("{label} actions"))
            .tooltip("Account actions")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let label = label.clone();
                let item = |action, icon, text| item(format!("{action}-account-{}", id.0), icon, text, false);
                menu.item(
                    item("test", IconName::Plug, "Test connection")
                        .disabled(testing)
                        .on_click(on_screen(&this, move |this, _, cx| this.check(id, cx))),
                )
                .item(
                    item("edit", IconName::Server, "Edit account\u{2026}").on_click(on_screen(
                        &this,
                        move |_, _, cx| {
                            cx.emit(SettingsEvent::EditAccount(id));
                        },
                    )),
                )
                .item(item("rename", IconName::Pencil, "Rename").on_click(on_screen(
                    &this,
                    move |this, window, cx| {
                        this.rename(id, window, cx);
                    },
                )))
                .item(
                    item("photo", IconName::Image, "Choose photo\u{2026}").on_click(on_screen(
                        &this,
                        move |this, _, cx| {
                            this.pick_photo(id, cx);
                        },
                    )),
                )
                .when(has_photo, |menu| {
                    let remove = item("remove-photo", IconName::ImageOff, "Remove photo");
                    menu.item(remove.on_click(on_screen(&this, move |this, window, cx| {
                        this.checks.remove(&id);
                        let removed = this.mail.update(cx, |mail, cx| mail.remove_photo(id, cx));
                        if let Err(problem) = removed {
                            window.push_notification(problem, cx);
                        }
                    })))
                })
                .separator()
                .item(
                    self::item(
                        format!("remove-account-{}", id.0),
                        IconName::Trash,
                        "Remove account\u{2026}",
                        true,
                    )
                    .on_click(on_screen(&this, move |this, window, cx| {
                        this.confirm_remove(id, label.clone(), window, cx);
                    })),
                )
            })
    }

    fn pick_photo(&mut self, account: AccountId, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update(cx, |this, cx| this.use_photo(account, path, cx)).ok();
            }
        })
        .detach();
    }

    /// Shows `account` with the picture at `path`, or says in its row why it can't.
    pub(crate) fn use_photo(&mut self, account: AccountId, path: PathBuf, cx: &mut Context<Self>) {
        let choosing = self
            .mail
            .update(cx, |mail, cx| mail.choose_photo(account, path, cx));
        cx.spawn(async move |this, cx| {
            let chosen = choosing.await;
            this.update(cx, |this, cx| {
                match chosen {
                    Ok(()) => this.checks.remove(&account),
                    Err(problem) => this.checks.insert(account, Check::Failed(problem.into())),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Turns the account's name into a field, filled in with it.
    fn rename(&mut self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        let accounts = self.mail.read(cx).accounts();
        let Some(state) = accounts.iter().find(|state| state.account.id == account) else {
            return;
        };
        let (name, email) = (state.account.name.clone().unwrap_or_default(), state.email());
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name).placeholder(email));
        name.update(cx, |name, cx| name.focus(window, cx));
        let events = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.save_name(window, cx);
            }
        });
        self.renaming = Some(Renaming {
            account,
            name,
            _events: events,
        });
        cx.notify();
    }

    fn name_field(&self, name: &Entity<InputState>, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let field = page_field(name, false, false, window, cx)
            .rounded(theme::accounts::small_radius())
            .px(cx.theme().spacing_tokens().sm)
            .aria_label("Account name");
        div()
            .id("account-name")
            .test_support()
            .w(theme::accounts::rename_width())
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.stop_renaming(window, cx)))
            .child(gpui_kit::Styled::h(field, theme::control_height()))
    }

    fn stop_renaming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = &self.renaming else { return };
        let (account, name) = (renaming.account, renaming.name.read(cx).value().to_string());
        let renamed = self
            .mail
            .update(cx, |mail, cx| mail.rename_account(account, &name, cx));
        if let Err(problem) = renamed {
            window.push_notification(problem, cx);
        }
        self.stop_renaming(window, cx);
    }

    fn downloads(&self, cx: &Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let chosen = self.mail.read(cx).settings().max_body;
        let sizes = [
            (10 * MIB, "10 MB"),
            (DEFAULT_MAX_BODY, "50 MB"),
            (200 * MIB, "200 MB"),
            (u64::MAX, "Any"),
        ];
        let (width, height) = theme::accounts::size_picker();
        let picker = choices(cx)
            .id("max-body")
            .flex_shrink_0()
            .w(width)
            .h(height)
            .children(sizes.map(|(bytes, label)| {
                choice(format!("max-body-{bytes}"), label, bytes == chosen, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.save(|settings| settings.max_body = bytes, cx)),
                )
            }));
        v_flex()
            .w_full()
            .gap(space.md)
            .child(heading("Downloads"))
            .child(setting(
                "Largest message to download",
                "A bigger one waits in the reader until you ask for it.",
                picker,
                cx,
            ))
    }

    /// The categories of Inbox mail: what each is called and whether it has a tab.
    fn categories(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let categories = &self.mail.read(cx).settings().categories;
        let rows = self.category_names.iter().map(|&(category, ref name)| {
            let key = category.key();
            let label = category.label();
            let field = page_field(name, false, false, window, cx)
                .rounded(theme::accounts::small_radius())
                .px(space.sm)
                .aria_label(format!("Name of {label}"));
            let shown = self
                .toggle(
                    format!("category-on-{key}"),
                    categories.is_on(category),
                    category != Category::Primary,
                    move |settings, on| settings.categories.turn_on(category, on),
                    cx,
                )
                .accessibility_label(format!("Show {label}"));
            h_flex()
                .w_full()
                .gap(space.md)
                .child(div().flex_1().min_w_0().text_role(TextRole::List).child(label))
                .child(
                    div()
                        .id(SharedString::from(format!("category-name-{key}")))
                        .test_support()
                        .w(theme::category_name_width())
                        .child(gpui_kit::Styled::h(field, theme::control_height())),
                )
                .child(shown)
        });
        v_flex()
            .w_full()
            .gap(space.md)
            .child(heading("Inbox categories"))
            .child(
                muted_line(
                    "Merle sorts Inbox mail on this computer and learns from what you move. Mail of a category \
                     you turn off is listed in Primary.",
                    cx,
                )
                .max_w(theme::accounts::settings_note_width()),
            )
            .child(v_flex().w_full().gap(space.sm).children(rows))
            .child(setting(
                "Write categories to the server",
                "Adds a keyword such as $RM-Promotions to mail it sorts from now on, for your other mail apps.",
                self.toggle(
                    "categories-on-server",
                    categories.on_server,
                    true,
                    |settings, on| settings.categories.on_server = on,
                    cx,
                )
                .accessibility_label("Write categories to the server"),
                cx,
            ))
    }

    /// How each account tells junk from good mail. A POP3 account has no junk filter, and says so.
    fn junk(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let space = cx.theme().spacing_tokens();
        let accounts = self.mail.read(cx).accounts();
        if accounts.is_empty() {
            return None;
        }
        let (filtered, unfiltered): (Vec<_>, Vec<_>) = accounts
            .iter()
            .partition(|state| matches!(state.account.protocol, Protocol::Imap));
        let section = v_flex().w_full().gap(space.md).child(heading("Junk mail"));
        let learns = format!(
            "Merle learns from what you mark, after {LEARN_FROM} messages of each kind. It never moves mail from \
             people you wrote to."
        );
        let section = match filtered.as_slice() {
            [] => section,
            [state] => {
                let [moves, trusts] = self.junk_switches(state, cx);
                section
                    .child(setting("Move junk out of the Inbox", learns, moves, cx))
                    .child(setting(
                        "Trust the server's verdict",
                        "Leave this off unless your mail server filters junk itself: a sender can fake the \
                         headers.",
                        trusts,
                        cx,
                    ))
            }
            several => self.junk_table(section, &learns, several, cx),
        };
        Some(section.children((!unfiltered.is_empty()).then(|| {
            let names: Vec<_> = unfiltered.iter().map(|state| state.label()).collect();
            muted_line(
                format!(
                    "No filter for {}: Merle doesn't move new mail of POP3 accounts to Junk. You can still mark it \
                     yourself.",
                    names.join(", ")
                ),
                cx,
            )
            .max_w(theme::accounts::settings_note_width())
            .id("junk-pop3")
            .test_support()
        })))
    }

    fn junk_switches(&self, state: &AccountState, cx: &Context<Self>) -> [impl IntoElement + use<>; 2] {
        let id = state.account.id;
        let junk = &self.mail.read(cx).settings().junk;
        [
            self.toggle(
                format!("junk-filter-{}", id.0),
                junk.filters(id),
                true,
                move |settings, on| settings.junk.set_filter(id, on),
                cx,
            )
            .accessibility_label(format!("Move junk for {}", state.label())),
            self.toggle(
                format!("junk-trust-{}", id.0),
                junk.trusts_server(id),
                true,
                move |settings, on| settings.junk.trust_server(id, on),
                cx,
            )
            .accessibility_label(format!("Trust the server for {}", state.label())),
        ]
    }

    fn junk_table(&self, section: Div, learns: &str, accounts: &[&AccountState], cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let (column, avatar) = theme::accounts::junk_column();
        let cell = |content: AnyElement| h_flex().flex_shrink_0().w(column).justify_end().child(content);
        let title = |text: &'static str| cell(muted_line(text, cx).into_any_element());
        let rows = accounts.iter().map(|state| {
            let [moves, trusts] = self.junk_switches(state, cx);
            let label = state.label();
            h_flex()
                .id(SharedString::from(format!("junk-account-{}", state.account.id.0)))
                .w_full()
                .h(theme::accounts::junk_row_height())
                .gap(space.md)
                .child(
                    Avatar::new(&state.title(), &state.email())
                        .photo(state.photo.clone())
                        .large(avatar, TextRole::Chip),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_role(TextRole::List)
                        .child(label),
                )
                .child(cell(moves.into_any_element()))
                .child(cell(trusts.into_any_element()))
        });
        section
            .child(
                muted_line(
                    format!(
                        "{learns} Trust a server's verdict only if that server filters junk: a sender can fake the \
                         headers."
                    ),
                    cx,
                )
                .max_w(theme::accounts::settings_note_width()),
            )
            .child(
                v_flex()
                    .w_full()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .gap(space.md)
                            .child(title("Move junk"))
                            .child(title("Trust the server")),
                    )
                    .children(rows),
            )
    }
}

fn heading(text: &'static str) -> Div {
    div().text_role(TextRole::SectionTitle).child(text)
}

/// A setting on one row: what it is over what it does, and its control at the end.
fn setting(
    title: &'static str,
    note: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    let space = cx.theme().spacing_tokens();
    h_flex()
        .w_full()
        .justify_between()
        .gap(space.xl)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .max_w(theme::accounts::settings_note_width())
                .child(div().text_role(TextRole::List).child(title))
                .child(muted_line(note, cx)),
        )
        .child(control)
}

/// A menu item found by `id`, in `error` when it destroys something.
pub(super) fn item(id: String, icon: IconName, label: &'static str, destroys: bool) -> PopupMenuItem {
    let id = SharedString::from(id);
    PopupMenuItem::element(move |_, cx| {
        let theme = cx.theme();
        h_flex()
            .id(id.clone())
            .test_support()
            .h(theme::accounts::menu_item_height())
            .gap(theme.spacing_tokens().sm)
            .when(destroys, |item| item.text_color(theme.danger))
            .child(Icon::new(icon))
            .child(label)
    })
    .accessibility_label(label)
}
