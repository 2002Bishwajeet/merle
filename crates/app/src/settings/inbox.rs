//! Settings › Inbox: the categories of Inbox mail, whether pictures load, how junk is told from good
//! mail, and what waits before it is downloaded.

use engine::{Category, DEFAULT_MAX_BODY, LEARN_FROM, Protocol, Settings};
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
            ("pictures", "Pictures in mail"),
            self.mail.read(cx).settings().load_pictures,
            &[
                (
                    false,
                    "ask",
                    "Ask for each message",
                    "Senders can't see that you opened their mail. This is how Merle comes.",
                ),
                (
                    true,
                    "always",
                    "Always load",
                    "Senders can see when you open their mail, and your IP address.",
                ),
            ],
            |settings, load| settings.load_pictures = load,
            cx,
        )
    }

    fn downloads(&self, cx: &Context<Self>) -> Row {
        let limit = self.mail.read(cx).settings().max_body;
        self.menu_setting(
            ("max-body", "Wait before downloading"),
            (limit, over(limit)),
            &SIZES.map(|bytes| (bytes, bytes.to_string(), over(bytes))),
            |settings, bytes| settings.max_body = bytes,
            cx,
        )
        .note("A bigger message waits in the reader until you ask for it.")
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
            let row = Row::new(categories.name(category).to_owned())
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
                .accessibility_label(format!("Show {}", category.label())),
            )
        });
        let on_server = self
            .switch_row(
                "categories-on-server",
                "Write categories to the server",
                categories.on_server,
                true,
                |settings, on| settings.categories.on_server = on,
                cx,
            )
            .note("Adds a keyword to mail Merle sorts from now on, for your other mail apps.");
        Group::new("Categories")
            .note(
                "Merle sorts Inbox mail on this computer and learns from what you move. Mail of a category you \
                 turn off is listed in Primary.",
            )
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
            .aria_label(format!("Name of {}", category.label()));
        labelled(
            "Name",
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
        let name = input.read(cx).value().to_string();
        let id = category_name_id(category);
        let mut refused = Ok(());
        let rename = |settings: &mut Settings| refused = settings.categories.rename(category, &name);
        let saved = self.save(id.clone(), rename, cx);
        if let (true, Err(refused)) = (saved, refused) {
            self.report(id, Err(refused.to_string()), cx);
        }
        if !saved {
            let settings = self.mail.read(cx).settings();
            let kept = settings.categories.name(category).to_owned();
            input.update(cx, |input, cx| input.set_value(kept, window, cx));
        }
    }

    /// How each account tells junk from good mail. A POP3 account has no junk filter, and says so.
    fn junk(&self, cx: &Context<Self>) -> Option<Group> {
        let accounts = self.mail.read(cx).accounts();
        if accounts.is_empty() {
            return None;
        }
        let (filtered, unfiltered): (Vec<_>, Vec<_>) = accounts
            .iter()
            .partition(|state| matches!(state.account.protocol, Protocol::Imap));
        let learns = format!(
            "Merle learns from what you mark, after {LEARN_FROM} messages of each kind. It never moves mail from \
             people you wrote to."
        );
        let group = Group::new("Junk mail");
        let group = match filtered.as_slice() {
            [] => group,
            [state] => group.note(learns).child(self.junk_rows(state, cx)),
            several => group
                .note(format!(
                    "{learns} Trust a server's verdict only if that server filters junk: a sender can fake the \
                     headers."
                ))
                .child(self.junk_table(several, cx)),
        };
        Some(group.children((!unfiltered.is_empty()).then(|| {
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

    /// The junk switches of the only account that has them.
    fn junk_rows(&self, state: &AccountState, cx: &Context<Self>) -> Div {
        let [moves, trusts] = self.junk_switches(state, cx);
        let row = |name: &'static str, (id, switch): (SharedString, AnyElement)| {
            Row::new(name).control(switch).failed(self.failed(&id, cx))
        };
        rows(
            [
                row("Move junk out of the Inbox", moves),
                row("Trust the server's verdict", trusts)
                    .note("Only if your mail server filters junk itself: a sender can fake the headers."),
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
            .accessibility_label(format!("Move junk for {}", state.label()));
        let trust = self
            .toggle(
                trusts.clone(),
                junk.trusts_server(id),
                true,
                move |settings, on| settings.junk.trust_server(id, on),
                cx,
            )
            .accessibility_label(format!("Trust the server for {}", state.label()));
        [
            (moves, filter.into_any_element()),
            (trusts, trust.into_any_element()),
        ]
    }

    fn junk_table(&self, accounts: &[&AccountState], cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let cells = |cells: [AnyElement; 2]| {
            h_flex().gap(space.md).children(cells.map(|cell| {
                h_flex()
                    .w(theme::accounts::junk_column())
                    .justify_end()
                    .child(cell)
            }))
        };
        let titles = ["Move junk", "Trust the server"].map(|title| muted_line(title, cx).into_any_element());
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
        u64::MAX => "Never".into(),
        bytes => format!("Over {} MB", bytes / MIB).into(),
    }
}

/// What Merle files under `category`.
fn takes(category: Category) -> &'static str {
    match category {
        Category::Primary => "Everything no other category takes",
        Category::Updates => "Receipts, bookings, codes and notices",
        Category::Promotions => "Offers and newsletters",
        Category::Social => "Mail from social networks",
        Category::Forums => "Mailing lists you can answer",
        Category::Own(_) => "What its rules say",
    }
}

fn category_name_id(category: Category) -> SharedString {
    format!("category-name-{}", category.key()).into()
}
