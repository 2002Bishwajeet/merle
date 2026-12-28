//! Settings › Inbox: the categories of Inbox mail, whether pictures load, how junk is told from good
//! mail, and what waits before it is downloaded.

use engine::{Categories, Category, DEFAULT_MAX_BODY, LEARN_FROM, Settings};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _, Window, div,
};

use super::SettingsScreen;
use super::controls::{Group, Row, labelled, rows};
use crate::components::{muted_line, page_field};
use crate::mail::AccountState;
use crate::reasons::said;
use crate::theme;

const MIB: u64 = 1024 * 1024;
/// What a message is waited for over. The last never waits.
const SIZES: [u64; 4] = [10 * MIB, DEFAULT_MAX_BODY, 200 * MIB, u64::MAX];

impl SettingsScreen {
    pub(super) fn inbox(&self, window: &Window, cx: &Context<Self>) -> Vec<Group> {
        let mut groups = vec![self.categories(window, cx), self.pictures(cx)];
        groups.extend(self.junk(cx));
        groups.push(Group::default().child(self.downloads(cx)));
        groups
    }

    /// Whether remote content loads by itself in the reader.
    fn pictures(&self, cx: &Context<Self>) -> Group {
        self.radio_setting(
            ("pictures", text!("pictures.title")),
            self.mail.read(cx).settings().load_pictures,
            &[
                (false, "ask", text!("pictures.ask"), text!("pictures.ask_line")),
                (
                    true,
                    "always",
                    text!("pictures.always"),
                    text!("pictures.always_line"),
                ),
            ],
            |settings, load| settings.load_pictures = load,
            cx,
        )
    }

    fn downloads(&self, cx: &Context<Self>) -> Row {
        let limit = self.mail.read(cx).settings().max_body;
        self.menu_setting(
            ("max-body", text!("downloads.title")),
            (limit, over(limit)),
            &SIZES.map(|bytes| (bytes, bytes.to_string(), over(bytes))),
            |settings, bytes| settings.max_body = bytes,
            cx,
        )
        .note(text!("downloads.note"))
    }

    /// The categories of Inbox mail: whether each has a tab, and what it is called.
    fn categories(&self, window: &Window, cx: &Context<Self>) -> Group {
        let categories = &self.mail.read(cx).settings().categories;
        let listed = self.category_names.iter().map(|&(category, ref name)| {
            let key = category.key();
            let id = SharedString::from(format!("category-row-{key}"));
            let open = self.opened.as_ref() == Some(&id);
            let body = open.then(|| self.category_name(category, name, window, cx));
            let (this, opening) = (cx.weak_entity(), id.clone());
            let row = Row::new(category_name(categories, category))
                .note(takes(category))
                .opens(id, body, move |open, _, _, cx| {
                    this.update(cx, |this, cx| {
                        this.opened = open.then(|| opening.clone());
                        cx.notify();
                    })
                    .ok();
                });
            if category == Category::Primary {
                return row;
            }
            let switch = SharedString::from(format!("category-on-{key}"));
            row.failed(self.failed(&switch, cx)).control(
                self.toggle(
                    switch,
                    categories.is_on(category),
                    true,
                    move |settings, on| settings.categories.turn_on(category, on),
                    cx,
                )
                .accessibility_label(text!("categories.show", category = category_label(category))),
            )
        });
        let on_server = self
            .switch_row(
                "categories-on-server",
                text!("categories.on_server"),
                categories.on_server,
                true,
                |settings, on| settings.categories.on_server = on,
                cx,
            )
            .note(text!("categories.on_server_note"));
        Group::new(text!("categories.title"))
            .note(text!("categories.note"))
            .child(rows(listed.chain([on_server]), cx))
    }

    /// The field that renames `category`, under its row while that is open.
    fn category_name(
        &self,
        category: Category,
        name: &Entity<InputState>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let id = category_name_id(category);
        let failed = self.failed(&id, cx);
        let field = page_field(name, false, failed.is_some(), window, cx)
            .aria_label(text!("categories.name_of", category = category_label(category)));
        labelled(
            text!("categories.name"),
            div()
                .id(id)
                .test_support()
                .w(theme::category_name_width())
                .child(field),
            cx,
        )
        .children(failed)
    }

    /// Calls `category` what is typed in `input`, which gets its old name back when that isn't saved.
    pub(super) fn rename_category(
        &mut self,
        category: Category,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = input.read(cx).value();
        let name = match category_label(category) == typed.trim() {
            true => category.label(),
            false => &typed,
        };
        let id = category_name_id(category);
        let mut refused = Ok(());
        let rename = |settings: &mut Settings| refused = settings.categories.rename(category, name);
        let saved = self.save(id.clone(), rename, cx);
        if let (true, Err(refused)) = (saved, refused) {
            self.report(id, Err(said(refused)), cx);
        }
        if !saved {
            let settings = self.mail.read(cx).settings();
            let kept = category_name(&settings.categories, category);
            input.update(cx, |input, cx| input.set_value(kept, window, cx));
        }
    }

    /// Writes the categories' names in the fields that change them, in the language in use.
    pub(super) fn name_categories(&self, window: &mut Window, cx: &mut Context<Self>) {
        let categories = self.mail.read(cx).settings().categories.clone();
        for (category, input) in &self.category_names {
            input.update(cx, |input, cx| {
                input.set_placeholder(category_label(*category), window, cx);
                input.set_value(category_name(&categories, *category), window, cx);
            });
        }
    }

    /// How each account tells junk from good mail.
    fn junk(&self, cx: &Context<Self>) -> Option<Group> {
        let accounts = self.mail.read(cx).accounts();
        let group = Group::new(text!("junk.title"));
        let examples = usize::try_from(LEARN_FROM).unwrap_or(usize::MAX);
        Some(match accounts {
            [] => return None,
            [state] => group
                .note(plural!("junk.learns", examples))
                .child(self.junk_rows(state, cx)),
            several => group
                .note(plural!("junk.learns_or_trusts", examples))
                .child(self.junk_table(several, cx)),
        })
    }

    /// The junk switches of the only account.
    fn junk_rows(&self, state: &AccountState, cx: &Context<Self>) -> Div {
        let [moves, trusts] = self.junk_switches(state, cx);
        let row = |name: SharedString, (id, switch): (SharedString, AnyElement)| {
            Row::new(name).control(switch).failed(self.failed(&id, cx))
        };
        rows(
            [
                row(text!("junk.moves"), moves),
                row(text!("junk.trusts"), trusts).note(text!("junk.trusts_note")),
            ],
            cx,
        )
    }

    /// Whether Merle moves the account's junk, and whether it trusts its server's verdict: each
    /// switch with its id.
    fn junk_switches(&self, state: &AccountState, cx: &Context<Self>) -> [(SharedString, AnyElement); 2] {
        let id = state.account.id;
        let junk = &self.mail.read(cx).settings().junk;
        let (moves, trusts) = (
            SharedString::from(format!("junk-filter-{}", id.0)),
            SharedString::from(format!("junk-trust-{}", id.0)),
        );
        let filter = self
            .toggle(
                moves.clone(),
                junk.filters(id),
                true,
                move |settings, on| settings.junk.set_filter(id, on),
                cx,
            )
            .accessibility_label(text!("junk.moves_for", account = state.label()));
        let trust = self
            .toggle(
                trusts.clone(),
                junk.trusts_server(id),
                true,
                move |settings, on| settings.junk.trust_server(id, on),
                cx,
            )
            .accessibility_label(text!("junk.trusts_for", account = state.label()));
        [
            (moves, filter.into_any_element()),
            (trusts, trust.into_any_element()),
        ]
    }

    fn junk_table(&self, accounts: &[AccountState], cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let cells = |cells: [AnyElement; 2]| {
            h_flex().gap(space.md).children(cells.map(|cell| {
                h_flex()
                    .w(theme::accounts::junk_column())
                    .justify_end()
                    .child(cell)
            }))
        };
        let titles = [text!("junk.moves_short"), text!("junk.trusts_short")]
            .map(|title| muted_line(title, cx).min_w_0().text_right().into_any_element());
        let listed = accounts.iter().map(|state| {
            let [(moves, filter), (trusts, trust)] = self.junk_switches(state, cx);
            Row::new(state.label())
                .control(cells([filter, trust]))
                .failed(self.failed(&moves, cx).or_else(|| self.failed(&trusts, cx)))
        });
        v_flex()
            .w_full()
            .child(h_flex().w_full().justify_end().child(cells(titles)))
            .child(rows(listed, cx))
    }
}

/// What the size `bytes` is called: over it a message waits.
fn over(bytes: u64) -> SharedString {
    match bytes {
        u64::MAX => text!("downloads.never"),
        bytes => text!("downloads.over", megabytes = bytes / MIB),
    }
}

/// The name `category` comes with, in the language in use.
pub(super) fn category_label(category: Category) -> SharedString {
    match category {
        Category::Primary => text!("category.primary"),
        Category::Updates => text!("category.updates"),
        Category::Promotions => text!("category.promotions"),
        Category::Social => text!("category.social"),
        Category::Forums => text!("category.forums"),
        Category::Own(_) => category.label().into(),
    }
}

/// What the user calls `category`, or the name it comes with.
pub(crate) fn category_name(categories: &Categories, category: Category) -> SharedString {
    match categories.name(category) {
        name if name == category.label() => category_label(category),
        name => name.to_owned().into(),
    }
}

/// What Merle files under `category`.
fn takes(category: Category) -> SharedString {
    match category {
        Category::Primary => text!("categories.primary_takes"),
        Category::Updates => text!("categories.updates_takes"),
        Category::Promotions => text!("categories.promotions_takes"),
        Category::Social => text!("categories.social_takes"),
        Category::Forums => text!("categories.forums_takes"),
        Category::Own(_) => text!("categories.own_takes"),
    }
}

fn category_name_id(category: Category) -> SharedString {
    format!("category-name-{}", category.key()).into()
}
