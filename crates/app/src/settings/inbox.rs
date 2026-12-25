//! Settings › Accounts, for the mail of every account: what is downloaded, the categories of Inbox
//! mail and how junk is told from good mail.

use engine::{Category, DEFAULT_MAX_BODY, LEARN_FROM, Protocol};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _, Window, div,
};

use super::SettingsScreen;
use crate::components::{Avatar, choice, choices, muted_line, page_field};
use crate::mail::AccountState;
use crate::theme::{self, StyledText as _, TextRole};

const MIB: u64 = 1024 * 1024;

impl SettingsScreen {
    pub(super) fn downloads(&self, cx: &Context<Self>) -> impl IntoElement {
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
    pub(super) fn categories(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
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
    pub(super) fn junk(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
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
