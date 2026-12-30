//! Settings › Inbox: the tabs over the Inbox, whose photos show, whether pictures load, how junk is told from good
//! mail, and what waits before it is downloaded.

use engine::{Categories, Category, DEFAULT_MAX_BODY, LEARN_FROM, SenderPhotos};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, Div, IntoElement, ParentElement as _, Rems, SharedString, Styled as _, div,
};

use super::SettingsScreen;
use super::controls::{Choice, Group, Row, radios, reveal, rows};
use super::photo_sample::PhotoSample;
use crate::components::muted_line;
use crate::mail::AccountState;
use crate::theme;

const MIB: u64 = 1024 * 1024;
/// What a message is waited for over. The last never waits.
const SIZES: [u64; 4] = [10 * MIB, DEFAULT_MAX_BODY, 200 * MIB, u64::MAX];

impl SettingsScreen {
    pub(super) fn inbox(&self, cx: &Context<Self>) -> Vec<Group> {
        let mut groups = vec![self.tabs(cx), self.photos(cx), self.pictures(cx)];
        groups.extend(self.junk(cx));
        groups.push(Group::default().child(self.downloads(cx)));
        groups
    }

    /// Whose photo shows in place of their letter, beside three rows that show it. Each choice says what
    /// Gravatar learns.
    fn photos(&self, cx: &Context<Self>) -> Group {
        const ID: &str = "sender-photos";
        const CHOICES: [SenderPhotos; 3] = [
            SenderPhotos::KeysOnly,
            SenderPhotos::WrittenTo,
            SenderPhotos::Everyone,
        ];
        let space = cx.theme().spacing_tokens();
        let current = self.mail.read(cx).settings().sender_photos;
        let choices = CHOICES.map(|choice| {
            let (name, line) = match choice {
                SenderPhotos::KeysOnly => (text!("sender_photos.keys"), text!("sender_photos.keys_line")),
                SenderPhotos::WrittenTo => (
                    text!("sender_photos.written_to"),
                    text!("sender_photos.written_to_line"),
                ),
                SenderPhotos::Everyone => (
                    text!("sender_photos.everyone"),
                    text!("sender_photos.everyone_line"),
                ),
            };
            Choice::new(format!("{ID}-{}", choice.key()), name, line)
        });
        let chosen = CHOICES.iter().position(|&choice| choice == current);
        let choose = self.choose(
            ID,
            CHOICES.to_vec(),
            |settings, choice| settings.sender_photos = choice,
            cx,
        );
        let said = v_flex()
            .flex_1()
            .min_w(theme::photo_choices_min_width())
            .gap(space.md)
            // A radio's words run as far past the column as its disc takes.
            .child(div().pr(space.xxl).child(radios(ID, choices, chosen, choose, cx)))
            .children(self.failed(ID, cx))
            .child(muted_line(text!("sender_photos.note"), cx));
        Group::new(text!("sender_photos.title")).child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_start()
                .gap(space.xl)
                .child(said)
                .child(PhotoSample(current)),
        )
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
        .children(
            self.pictures_in_view
                .as_ref()
                .map(|in_view| reveal(&self.scroll, in_view, Rems::default(), cx)),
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

    /// The tabs over the Inbox, and whether the server is told of them.
    fn tabs(&self, cx: &Context<Self>) -> Group {
        let on_server = self
            .switch_row(
                "categories-on-server",
                text!("categories.on_server"),
                self.mail.read(cx).settings().categories.on_server,
                true,
                |settings, on| settings.categories.on_server = on,
                cx,
            )
            .note(text!("categories.on_server_note"));
        Group::new(text!("tabs.name"))
            .note(text!("tab_editor.note"))
            .children(self.tabs.clone())
            .child(on_server)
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
pub(crate) fn category_label(category: Category) -> SharedString {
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
