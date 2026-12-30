//! The editor of the tabs over the Inbox (docs/DESIGN.md, "Inbox tabs"): a row for each, one of them
//! open, and beside it the mail that one would take. It stands in the reader's place. Settings › Inbox
//! has the same rows, and opening one there goes to the editor.

mod rule_field;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use engine::{Categories, Category, MailboxId, Settings, TabRefused, TabRule, Uid};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::list::{List, ListEvent, ListState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, DragMoveEvent, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window, actions,
    div, prelude::FluentBuilder as _,
};
use jiff::tz::TimeZone;
use mail_store::{TakenBy, ThreadRow};

use crate::components::{Hint, Hinted as _, error_line, muted_line, page_field, small_button};
use crate::format;
use crate::mail::{Mail, MailEvent, TabsHold};
use crate::reasons::said;
use crate::settings::controls::{open_button, rows, saved_stamp};
use crate::settings::{SAVED_FOR, category_label, category_name};
use crate::texts::listed;
use crate::theme::{self, StyledText as _, TextRole};
use crate::thread_list::{self, Previewed, Rows, ThreadList};
use rule_field::{Kind, RuleField, RuleFieldEvent};

/// How long typing pauses before the mail beside the rules follows it.
const PAUSE: Duration = Duration::from_millis(150);

actions!(
    tab_editor,
    [
        /// Moves the tab whose row has the focus one up.
        MoveTabUp,
        /// Moves the tab whose row has the focus one down.
        MoveTabDown
    ]
);

pub(crate) const KEY_CONTEXT: &str = "TabEditor";
const ROW_KEY_CONTEXT: &str = "TabRow";

pub(crate) fn init(cx: &mut App) {
    let row = Some("TabRow && !Input");
    cx.bind_keys([
        KeyBinding::new("alt-up", MoveTabUp, row),
        KeyBinding::new("alt-down", MoveTabDown, row),
    ]);
}

pub(crate) enum TabEditorEvent {
    Done,
    /// In Settings: a row to open in the editor, or with `None` a new tab.
    Edit(Option<Category>),
    Saved,
    /// A tab to delete, and its name.
    Delete(Category, SharedString),
    /// A message beside the editor to open.
    Read(MailboxId, Uid),
}

/// A row carried to another place by its grip.
struct DraggedTab {
    category: Category,
    name: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        div()
            .px(space.md)
            .py(space.sm)
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_role(TextRole::Label)
            .text_color(theme.popover_foreground)
            .child(self.name.clone())
    }
}

struct OpenTab {
    category: Category,
    /// Just made and not named: it goes again unless it gets a name or a rule.
    fresh: bool,
    name: Entity<InputState>,
    /// The name in the field when one couldn't be the tab's, and why. It stands until another is typed.
    refused: Option<(SharedString, SharedString)>,
    /// One for each [`Kind`] of rule, none for a built-in tab.
    fields: Vec<Entity<RuleField>>,
    _events: Vec<Subscription>,
}

impl OpenTab {
    /// Why the last name couldn't be the tab's, until another is typed.
    fn refused(&self, cx: &App) -> Option<&SharedString> {
        let (name, why) = self.refused.as_ref()?;
        (*name == self.name.read(cx).value()).then_some(why)
    }

    /// The rules as they stand, with those being typed.
    fn rules(&self, cx: &App) -> Vec<TabRule> {
        let fields = self.fields.iter().map(|field| field.read(cx));
        fields
            .flat_map(|field| field.rules().cloned().chain(field.typed_rule(cx)))
            .collect()
    }

    /// Whether closing it would delete it again.
    fn untouched(&self, cx: &App) -> bool {
        self.fresh && self.name.read(cx).value().trim().is_empty() && self.rules(cx).is_empty()
    }
}

/// The mail of the tabs being looked up. Letting go of it ends that.
struct Looking {
    wanted: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Looking {
    fn drop(&mut self) {
        self.wanted.store(false, Ordering::Relaxed);
    }
}

pub(crate) struct TabEditor {
    mail: Entity<Mail>,
    focus: FocusHandle,
    /// It stands in Settings, where no row opens in place.
    in_settings: bool,
    rows: HashMap<Category, FocusHandle>,
    rules: HashMap<Category, Vec<TabRule>>,
    open: Option<OpenTab>,
    held: TabsHold,
    /// The mail the open tab would hold.
    list: Entity<ListState<ThreadList>>,
    looking: Option<Looking>,
    /// Mail changed since the look under way began.
    look_again: bool,
    saved: Option<Task<()>>,
    /// The control whose last change wasn't saved, and why.
    failed: Option<(SharedString, SharedString)>,
    /// The gap between rows a dragged one would land in: before the row there.
    landing: Option<usize>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<TabEditorEvent> for TabEditor {}

impl Focusable for TabEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TabEditor {
    pub(crate) fn new(mail: Entity<Mail>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list = ThreadList::new(
            mail.clone(),
            |_, menu, _| menu,
            |_, _| Vec::new(),
            |_, _, _, _| {},
        );
        let list = cx.new(|cx| ListState::new(list, window, cx));
        let changes = cx.subscribe(&mail, |this, _, event: &MailEvent, cx| {
            if matches!(event, MailEvent::Changed) {
                this.read_rules(cx);
                match this.looking {
                    Some(_) => this.look_again = true,
                    None => this.look(Duration::ZERO, cx),
                }
            }
        });
        let picks = cx.subscribe(&list, |_, list, event: &ListEvent, cx| {
            if let ListEvent::Confirm(path) = event {
                let row = list.update(cx, |list, cx| {
                    let at = list.delegate().index(*path);
                    list.delegate_mut().row(at, cx).cloned()
                });
                if let Some(row) = row
                    && let Some(uid) = row.uid
                {
                    cx.emit(TabEditorEvent::Read(row.mailbox, uid));
                }
            }
        });
        cx.on_release(|editor, cx| {
            editor.finish(cx);
        })
        .detach();
        let quitting = cx.on_app_quit(|editor, cx| {
            editor.finish(cx);
            editor.mail.update(cx, |mail, _| mail.finish_discarding())
        });
        let mut editor = Self {
            mail,
            focus: cx.focus_handle(),
            in_settings: false,
            rows: HashMap::new(),
            rules: HashMap::new(),
            open: None,
            held: TabsHold::default(),
            list,
            looking: None,
            look_again: false,
            saved: None,
            failed: None,
            landing: None,
            _subscriptions: [changes, picks, quitting],
        };
        editor.read_rules(cx);
        editor.look(Duration::ZERO, cx);
        editor
    }

    /// The rows alone, for Settings.
    pub(crate) fn in_settings(mail: Entity<Mail>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            in_settings: true,
            ..Self::new(mail, window, cx)
        }
    }

    /// Whether the mail beside the rules is what they take now.
    pub(crate) fn settled(&self) -> bool {
        self.looking.is_none()
    }

    /// The tab whose row is open.
    pub(crate) fn opened(&self) -> Option<Category> {
        self.open.as_ref().map(|open| open.category)
    }

    fn categories<'a>(&self, cx: &'a App) -> &'a Categories {
        &self.mail.read(cx).settings().categories
    }

    /// Every tab in order.
    fn tabs(&self, cx: &App) -> Vec<Category> {
        let tabs = self.categories(cx).tabs.iter();
        tabs.map(|tab| tab.category).collect()
    }

    fn read_rules(&mut self, cx: &mut Context<Self>) {
        let store = self.mail.read(cx).store();
        self.rules = self
            .tabs(cx)
            .into_iter()
            .map(|tab| (tab, store.tab_rules(tab).unwrap_or_default()))
            .collect();
        cx.notify();
    }

    fn focus_of(&mut self, tab: Category, cx: &App) -> FocusHandle {
        let row = self.rows.entry(tab);
        row.or_insert_with(|| cx.focus_handle()).clone()
    }

    /// Looks up the mail of the tabs again once `after` has passed, in place of a look under way.
    fn look(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.look_again = false;
        let open = self.open.as_ref().map(|open| (open.category, open.rules(cx)));
        let wanted = Arc::new(AtomicBool::new(true));
        let still = wanted.clone();
        let task = cx.spawn(async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let opened = open.as_ref().map(|&(category, _)| category);
            let held = this.update(cx, |this, cx| {
                let wanted = move || still.load(Ordering::Relaxed);
                this.mail.read(cx).tabs_hold(open, wanted, cx)
            });
            let Ok(held) = held else { return };
            let held = held.await;
            this.update(cx, |this, cx| this.show(opened, held, cx)).ok();
        });
        self.looking = Some(Looking { wanted, _task: task });
    }

    fn show(
        &mut self,
        opened: Option<Category>,
        held: Result<Option<TabsHold>, String>,
        cx: &mut Context<Self>,
    ) {
        self.looking = None;
        match held {
            Ok(Some(held)) => {
                let preview = held.preview.as_ref();
                let listed = preview.map_or(&[][..], |preview| &preview.threads);
                let dates = listed.iter().map(|&(_, date)| date);
                let days = thread_list::days(dates, &TimeZone::system());
                let threads = listed.iter().map(|&(thread, _)| thread).collect();
                let caught = preview.map_or_default(|preview| preview.caught.clone());
                self.list.update(cx, |list, cx| {
                    let rows = list.delegate_mut();
                    rows.set_rows(Rows::Threads(threads), days);
                    rows.previewed = opened.map(|tab| Previewed { tab, caught });
                    cx.notify();
                });
                self.held = held;
            }
            Ok(None) => {}
            Err(error) => log::warn!("the mail of the tabs wasn't looked up: {error}"),
        }
        if self.look_again {
            self.look(Duration::ZERO, cx);
        }
        cx.notify();
    }

    /// Makes a tab and opens it with the focus in its name, or goes back to one just made.
    pub(crate) fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(made) = self.open.as_ref().filter(|open| open.untouched(cx)) {
            made.name.update(cx, |name, cx| name.focus(window, cx));
            return;
        }
        self.finish(cx);
        let categories = self.categories(cx);
        let name = (1..)
            .map(|n| match n {
                1 => text!("tabs.new").to_string(),
                n => format!("{} {n}", text!("tabs.new")),
            })
            .find_map(|name| name_to_keep(categories, None, &name).ok())
            .unwrap_or_default();
        let added = self.mail.update(cx, |mail, cx| mail.add_tab(&name, cx));
        match added {
            Ok(tab) => self.open(tab, true, window, cx),
            Err(error) => {
                self.report("add-tab", Err(error), cx);
            }
        }
    }

    /// Opens the row of `tab`, closing the one that is open, with the focus in its name.
    pub(crate) fn edit(&mut self, tab: Category, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(cx);
        self.open(tab, false, window, cx);
    }

    fn open(&mut self, tab: Category, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let label = match tab {
            Category::Own(_) => text!("tabs.new"),
            built_in => category_label(built_in),
        };
        let shown = match fresh {
            true => SharedString::default(),
            false => category_name(self.categories(cx), tab),
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(label)
                .default_value(shown)
        });
        let mut events = vec![cx.subscribe_in(&name, window, Self::on_name)];
        let rules = self.rules.get(&tab).cloned().unwrap_or_default();
        let kinds: &[Kind] = match tab {
            Category::Own(_) => &Kind::ALL,
            _ => &[],
        };
        let fields = kinds
            .iter()
            .map(|&kind| cx.new(|cx| RuleField::new(kind, &rules, self.mail.clone(), window, cx)))
            .collect::<Vec<_>>();
        events.extend(fields.iter().map(|field| {
            cx.subscribe(field, |this, _, event: &RuleFieldEvent, cx| match event {
                RuleFieldEvent::Changed => this.save_rules(cx),
                RuleFieldEvent::Typed => {
                    this.look(PAUSE, cx);
                    cx.notify();
                }
            })
        }));
        name.update(cx, |name, cx| {
            name.select_all(window, cx);
            name.focus(window, cx);
        });
        self.failed = None;
        self.open = Some(OpenTab {
            category: tab,
            fresh,
            name,
            refused: None,
            fields,
            _events: events,
        });
        self.look(Duration::ZERO, cx);
        cx.notify();
    }

    /// Opens or closes the row of `tab`, which keeps the focus.
    fn toggle(&mut self, tab: Category, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_settings {
            return cx.emit(TabEditorEvent::Edit(Some(tab)));
        }
        self.finish(cx);
        if open {
            self.open(tab, false, window, cx);
        }
        self.focus_of(tab, cx).focus(window, cx);
        cx.notify();
    }

    /// Closes the open row, saving what is typed in it. A new tab without a name and rules is deleted: that
    /// is the one returned, still listed until its delete is done.
    pub(crate) fn finish(&mut self, cx: &mut App) -> Option<Category> {
        let open = self.open.as_ref()?;
        let (tab, own) = (open.category, matches!(open.category, Category::Own(_)));
        let rules = open.rules(cx);
        if own && self.rules.get(&tab) != Some(&rules) {
            let kept = self
                .mail
                .update(cx, |mail, cx| mail.set_tab_rules(tab, &rules, cx));
            if let Err(error) = kept {
                log::warn!("the rules of a tab weren't saved: {error}");
            }
        }
        if let Some(Err(error)) = self.keep_name(cx) {
            log::warn!("the name of a tab wasn't saved: {error}");
        }
        let unnamed = self.open.take().is_some_and(|open| open.fresh);
        let discarded = (unnamed && rules.is_empty()).then_some(tab);
        if let Some(tab) = discarded {
            self.mail.update(cx, |mail, cx| mail.discard_tab(tab, cx));
        }
        self.list.update(cx, |list, _| {
            list.delegate_mut().set_rows(Rows::Nothing, Vec::new());
        });
        self.held.preview = None;
        discarded
    }

    fn on_name(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let refused = self.open.as_ref().and_then(|open| {
                    let typed = open.name.read(cx).value();
                    let named = name_to_keep(self.categories(cx), Some(open.category), &typed);
                    let refused = named.err().filter(|_| !typed.trim().is_empty())?;
                    Some((typed, not_saved(&said(refused))))
                });
                if let (Some(open), Some(refused)) = (&mut self.open, refused) {
                    open.refused = Some(refused);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => self.save_name(window, cx),
            InputEvent::Focus => {}
        }
    }

    /// Calls the open tab what is typed, unless that is its name already.
    fn keep_name(&mut self, cx: &mut App) -> Option<Result<(), String>> {
        let open = self.open.as_ref()?;
        let (tab, typed) = (open.category, open.name.read(cx).value());
        let typed = typed.trim();
        let kept = category_name(self.categories(cx), tab);
        if typed == if open.fresh { "" } else { &kept } {
            return None;
        }
        let mut named = Ok(());
        let rename = |settings: &mut Settings| {
            named = name_to_keep(&settings.categories, Some(tab), typed).and_then(|name| {
                let tabs = &mut settings.categories.tabs;
                let renamed = tabs.iter_mut().find(|kept| kept.category == tab);
                renamed.ok_or(TabRefused::Deleted)?.name = name;
                Ok(())
            });
        };
        let saved = self.mail.update(cx, |mail, cx| mail.change_settings(rename, cx));
        let kept = saved.map_err(said).and(named.map_err(said));
        if let (Ok(()), Some(open)) = (&kept, &mut self.open) {
            open.fresh = false;
        }
        Some(kept)
    }

    fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.keep_name(cx) {
            Some(Ok(())) => self.stamp(cx),
            Some(Err(error)) => {
                let categories = self.categories(cx).clone();
                if let Some(open) = &mut self.open {
                    let kept = match open.fresh {
                        true => SharedString::default(),
                        false => category_name(&categories, open.category),
                    };
                    open.refused = Some((kept.clone(), not_saved(&error)));
                    open.name.update(cx, |name, cx| name.set_value(kept, window, cx));
                }
                cx.notify();
            }
            None => {}
        }
    }

    fn save_rules(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let (tab, fields) = (open.category, open.fields.clone());
        let rules: Vec<TabRule> = fields
            .iter()
            .flat_map(|field| field.read(cx).rules().cloned())
            .collect();
        let saved = self
            .mail
            .update(cx, |mail, cx| mail.set_tab_rules(tab, &rules, cx));
        match saved {
            Ok(()) => {
                self.rules.insert(tab, rules);
                self.stamp(cx);
            }
            Err(error) => {
                let kept = self.rules.get(&tab).cloned().unwrap_or_default();
                let changed = fields.iter().position(|field| {
                    let field = field.read(cx);
                    field.rules().count() != kept.iter().filter(|rule| field.takes(rule)).count()
                });
                for (at, field) in fields.iter().enumerate() {
                    let refused = (changed == Some(at)).then(|| not_saved(&error));
                    field.update(cx, |field, cx| field.show(&kept, refused, cx));
                }
            }
        }
        self.look(Duration::ZERO, cx);
        cx.notify();
    }

    /// Stamps the editor "Saved", or says under the control `id` why it isn't.
    fn report(&mut self, id: impl Into<SharedString>, saved: Result<(), String>, cx: &mut Context<Self>) {
        match saved {
            Ok(()) => self.stamp(cx),
            Err(error) => {
                self.saved = None;
                self.failed = Some((id.into(), not_saved(&error)));
                cx.notify();
            }
        }
    }

    fn stamp(&mut self, cx: &mut Context<Self>) {
        self.failed = None;
        self.saved = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            this.update(cx, |this, cx| {
                this.saved = None;
                cx.notify();
            })
            .ok();
        }));
        cx.emit(TabEditorEvent::Saved);
        cx.notify();
    }

    fn set(&mut self, id: SharedString, change: impl FnOnce(&mut Categories), cx: &mut Context<Self>) {
        let saved = self.mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| change(&mut settings.categories), cx)
        });
        self.report(id, saved.map_err(said), cx);
    }

    /// Puts `tab` in the gap before the row at `gap`, or with `gap` past the last one at the end.
    fn move_to(&mut self, tab: Category, gap: usize, cx: &mut Context<Self>) {
        let Some(from) = self.tabs(cx).iter().position(|&other| other == tab) else {
            return;
        };
        let place = if from < gap { gap - 1 } else { gap };
        if from == 0 || place == 0 || place == from {
            return;
        }
        let moved = self.mail.update(cx, |mail, cx| mail.move_tab(tab, place, cx));
        self.report(row_id(tab), moved, cx);
    }

    fn step(&mut self, tab: Category, down: bool, cx: &mut Context<Self>) {
        let tabs = self.tabs(cx);
        if let Some(at) = tabs.iter().position(|&other| other == tab) {
            match down {
                true if at + 1 < tabs.len() => self.move_to(tab, at + 2, cx),
                false if at > 0 => self.move_to(tab, at - 1, cx),
                _ => {}
            }
        }
    }

    fn confirm_delete(&mut self, tab: Category, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        self.focus.focus(window, cx);
        let name = category_name(self.categories(cx), tab);
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, tab_name) = (this.clone(), name.clone());
            alert
                .title(text!("tab_editor.delete_named", tab = name))
                .description(text!("tab_editor.delete_note"))
                .ok_text(text!("tab_editor.delete_ok"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| this.delete(tab, tab_name.clone(), cx))
                        .ok();
                    true
                })
        });
    }

    fn delete(&mut self, tab: Category, name: SharedString, cx: &mut Context<Self>) {
        let discarded = self.finish(cx);
        if discarded != Some(tab) && self.tabs(cx).contains(&tab) {
            cx.emit(TabEditorEvent::Delete(tab, name));
        }
    }
}

/// What the tab `tab`, or with `None` a new one, is kept as when the user calls it `typed`, unless
/// another tab shows that name.
fn name_to_keep(categories: &Categories, tab: Option<Category>, typed: &str) -> Result<String, TabRefused> {
    let typed = typed.trim();
    // The name a tab comes with is kept in English, and shown in the language in use.
    let kept = match tab {
        Some(tab) if category_label(tab) == typed => tab.label(),
        _ => typed,
    };
    let will_show = match tab {
        Some(tab) if tab.label() == kept => category_label(tab),
        _ => kept.to_owned().into(),
    };
    let mut shown = categories.clone();
    for other in &mut shown.tabs {
        other.name = category_name(categories, other.category).into();
    }
    shown.free_name(tab, &will_show)?;
    Ok(kept.to_owned())
}

fn not_saved(error: &str) -> SharedString {
    text!("settings.not_saved", error = error)
}

fn row_id(tab: Category) -> SharedString {
    format!("category-row-{}", tab.key()).into()
}

fn name_id(tab: Category) -> SharedString {
    format!("category-name-{}", tab.key()).into()
}

fn eye_id(tab: Category) -> SharedString {
    format!("category-on-{}", tab.key()).into()
}

/// What a row that a rule of the tab `previewed` takes says of that: the rule, or for one a tab above
/// takes first that tab and its rule.
pub(crate) fn caught_by(
    taken: &TakenBy,
    previewed: Category,
    row: &ThreadRow,
    categories: &Categories,
) -> SharedString {
    let rule = taken.rule.as_ref().map(|rule| match rule {
        TabRule::From(from) => {
            let sender = row
                .from
                .iter()
                .find(|sender| sender.email.eq_ignore_ascii_case(from));
            let name = sender.and_then(|sender| sender.name.as_deref());
            let first = name.and_then(|name| name.split_whitespace().next());
            SharedString::from(first.unwrap_or(from).to_owned())
        }
        TabRule::Subject(words) => words.clone().into(),
        TabRule::List(_) => text!("tab_editor.list"),
    });
    match rule {
        Some(rule) if taken.tab == previewed => rule,
        Some(rule) => text!(
            "tab_editor.above",
            tab = category_name(categories, taken.tab),
            rule = rule
        ),
        None => category_name(categories, taken.tab),
    }
}

/// What goes to `tab`, which has `rules`, in a few words.
fn takes(tab: Category, rules: &[TabRule]) -> SharedString {
    match tab {
        Category::Primary => return text!("categories.primary_takes"),
        Category::Updates => return text!("categories.updates_takes"),
        Category::Promotions => return text!("categories.promotions_takes"),
        Category::Social => return text!("categories.social_takes"),
        Category::Forums => return text!("categories.forums_takes"),
        Category::Own(_) => {}
    }
    let count = |wanted: fn(&TabRule) -> bool| rules.iter().filter(|rule| wanted(rule)).count();
    let senders = count(|rule| matches!(rule, TabRule::From(_)));
    let lists = count(|rule| matches!(rule, TabRule::List(_)));
    let subjects = rules.iter().filter_map(|rule| match rule {
        TabRule::Subject(words) => Some(text!("tab_editor.words", rule = words)),
        _ => None,
    });
    let parts = (senders > 0)
        .then(|| plural!("tab_editor.senders", senders))
        .into_iter()
        .chain(subjects)
        .chain((lists > 0).then(|| plural!("tab_editor.lists", lists)));
    listed(parts).unwrap_or_else(|| text!("tab_editor.no_rules_yet"))
}

impl TabEditor {
    /// How much of the Inbox the open tab would hold, or why that is nothing, once it is known.
    fn summary(&self, cx: &App) -> Option<SharedString> {
        let open = self.open.as_ref()?;
        let preview = self.held.preview.as_ref()?;
        let above = preview.above(open.category);
        let belong = preview.threads.len() - above;
        let ruleless = !open.fields.is_empty() && open.rules(cx).is_empty();
        Some(match (belong, above) {
            (0, 0) if ruleless => text!("tab_editor.no_rules"),
            (0, 0) => text!("tab_editor.no_match"),
            (belong, 0) => plural!("tab_editor.belong", belong),
            (belong, above) => {
                plural!("tab_editor.belong_above", belong, above = format::number(above))
            }
        })
    }

    /// The mail the open tab would hold, in place of the list beside the editor.
    pub(crate) fn render_preview(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let open = self.open.as_ref()?;
        let title = category_name(self.categories(cx), open.category);
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        Some(
            v_flex()
                .id("tab-preview")
                .test_support()
                .size_full()
                .child(
                    v_flex()
                        .flex_shrink_0()
                        .h(theme::list_header_height())
                        .pt(space.md)
                        .pl(theme::list_text_inset())
                        .pr(space.md)
                        .child(div().text_role(TextRole::PaneTitle).truncate().child(title))
                        .children(
                            self.summary(cx)
                                .map(|summary| summary_line(summary, cx).truncate()),
                        ),
                )
                .child(
                    div().flex_1().min_h_0().child(
                        List::new(&self.list)
                            .size_full()
                            .px(theme::list_gutter())
                            .pb(theme::list_gutter()),
                    ),
                ),
        )
    }

    /// The tabs in order, split by rules, and the button that adds one.
    fn render_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let tabs = self.tabs(cx);
        let count = tabs.len();
        let listed: Vec<_> = tabs
            .into_iter()
            .enumerate()
            .map(|(at, tab)| self.render_row(at, count, tab, window, cx))
            .collect();
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let line = theme.border;
        v_flex()
            .w_full()
            .child(
                rows(listed, cx)
                    .id("tab-rows")
                    .on_drop(cx.listener(|this, dragged: &DraggedTab, _, cx| {
                        if let Some(gap) = this.landing.take() {
                            this.move_to(dragged.category, gap, cx);
                        }
                    }))
                    .when(!self.in_settings, |rows| rows.border_t_1().border_color(line))
                    .border_b_1()
                    .border_color(line),
            )
            .child(
                h_flex().h(theme::tab_row_height()).child(
                    Button::new("add-tab")
                        .ghost()
                        .ml(theme::tab_grip_width() - theme::tab_padding())
                        .px(space.sm)
                        .icon(Icon::new(IconName::Plus))
                        .label(text!("tab_editor.add"))
                        .on_click(cx.listener(|this, _, window, cx| match this.in_settings {
                            true => cx.emit(TabEditorEvent::Edit(None)),
                            false => this.add(window, cx),
                        })),
                ),
            )
            .children(self.render_failed("add-tab", cx))
    }

    fn render_failed(&self, id: &str, cx: &App) -> Option<AnyElement> {
        let (_, reason) = self.failed.as_ref().filter(|(control, _)| control == id)?;
        Some(said_wrong(id, reason, cx))
    }

    fn render_row(
        &mut self,
        at: usize,
        count: usize,
        tab: Category,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = tab.key();
        let own_name = category_name(self.categories(cx), tab);
        let shown = self.categories(cx).is_on(tab);
        let rules = self.rules.get(&tab).map_or(&[][..], Vec::as_slice);
        let takes = takes(tab, rules);
        let is_open = self.opened() == Some(tab);
        // A row lands wherever it is let go over another, on its controls too.
        let dragging = cx.has_active_drag();
        let held = match self.held.preview.as_ref().filter(|_| is_open) {
            Some(preview) => preview.threads.len() - preview.above(tab),
            None => self.held.count(self.categories(cx), tab),
        };
        let focus = self.focus_of(tab, cx);
        let this = cx.weak_entity();
        let button = open_button(
            (row_id(tab), Some(focus)),
            format!("{own_name}, {}", format::number(held)).into(),
            is_open,
            false,
            move |open, _, window, cx| {
                this.update(cx, |this, cx| this.toggle(tab, open, window, cx))
                    .ok();
            },
            window,
            cx,
        );
        let body = is_open.then(|| self.render_open(window, cx)).flatten();
        let name = match &self.open {
            Some(open) if is_open => {
                let field = page_field(&open.name, false, open.refused(cx).is_some(), window, cx)
                    .aria_label(text!("categories.name_of", category = own_name));
                div()
                    .id(name_id(tab))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .when(!dragging, gpui_kit::InteractiveElement::block_mouse_except_scroll)
                    .child(field)
                    .into_any_element()
            }
            _ => {
                let theme = cx.theme();
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(theme.spacing_tokens().md)
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w_1_2()
                            .truncate()
                            .text_role(TextRole::Label)
                            .when(!shown, |name| name.text_color(theme.muted_foreground))
                            .child(own_name.clone()),
                    )
                    .child(muted_line(takes, cx).min_w_0().truncate())
                    .into_any_element()
            }
        };
        let eye = (tab != Category::Primary).then(|| self.render_eye(tab, &own_name, shown, cx));
        let grip = (tab != Category::Primary).then(|| render_grip(tab, &own_name, cx));
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let chevron = match is_open {
            true => IconName::ChevronUp,
            false => IconName::ChevronDown,
        };
        let head = div()
            .relative()
            .w_full()
            .key_context(ROW_KEY_CONTEXT)
            .on_action(cx.listener(move |this, _: &MoveTabUp, _, cx| this.step(tab, false, cx)))
            .on_action(cx.listener(move |this, _: &MoveTabDown, _, cx| this.step(tab, true, cx)))
            .child(button)
            .child(
                h_flex()
                    .w_full()
                    .h(theme::tab_row_height())
                    .gap(space.sm)
                    .child(
                        h_flex()
                            .flex_none()
                            .w(theme::tab_grip_width())
                            .mr(-space.sm)
                            .children(grip),
                    )
                    .child(name)
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-count-{key}")))
                            .test_support()
                            .aria_label(format::number(held))
                            .flex_none()
                            .pl(space.sm)
                            .text_role(TextRole::Meta)
                            .text_color(theme.muted_foreground)
                            .child(format::number(held)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .size(theme::tab_button_size())
                            .when(
                                eye.is_some() && !dragging,
                                gpui_kit::InteractiveElement::block_mouse_except_scroll,
                            )
                            .children(eye),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .size(theme::tab_button_size())
                            .justify_center()
                            .text_color(theme.muted_foreground)
                            .child(Icon::new(chevron)),
                    ),
            );
        let landing = |gap: usize| self.landing == Some(gap);
        let line = move || div().absolute().left_0().right_0().h(theme::tab_underline());
        div()
            .id(SharedString::from(format!("tab-line-{key}")))
            .test_support()
            .relative()
            .w_full()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                    let (bounds, pointer) = (event.bounds, event.event.position);
                    if bounds.contains(&pointer) {
                        let gap = if pointer.y < bounds.center().y { at } else { at + 1 };
                        // Nothing goes above Primary.
                        let gap = Some(gap.max(1));
                        if this.landing != gap {
                            this.landing = gap;
                            cx.notify();
                        }
                    }
                }),
            )
            .child(head)
            .children(self.render_failed(&row_id(tab), cx))
            .children(self.render_failed(&eye_id(tab), cx))
            .children(body)
            .when(landing(at), |row| row.child(line().top_0().bg(theme.primary)))
            .when(at + 1 == count && landing(count), |row| {
                row.child(line().bottom_0().bg(theme.primary))
            })
            .into_any_element()
    }

    fn render_eye(&self, tab: Category, name: &SharedString, shown: bool, cx: &Context<Self>) -> Button {
        let (icon, label) = match shown {
            true => (IconName::Eye, text!("tab_editor.hide", tab = name)),
            false => (IconName::EyeOff, text!("categories.show", category = name)),
        };
        let id = eye_id(tab);
        Button::new(id.clone())
            .ghost()
            .size(theme::tab_button_size())
            .icon(Icon::new(icon))
            .accessibility_label(label.clone())
            .hint(Hint::new(label), cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set(id.clone(), |categories| categories.turn_on(tab, !shown), cx);
            }))
    }

    /// What stands under the name of the open tab.
    fn render_open(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.open.as_ref()?;
        let tab = open.category;
        let own = !open.fields.is_empty();
        let learns = self
            .categories(cx)
            .tabs
            .iter()
            .any(|kept| kept.category == tab && kept.learn);
        let learn_id = SharedString::from(format!("learn-{}", tab.key()));
        let learn = {
            let id = learn_id.clone();
            Switch::new(learn_id.clone())
                .small()
                .checked(learns)
                .accessibility_label(text!("tab_editor.learn"))
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    let on = *on;
                    this.set(id.clone(), |categories| categories.learn(tab, on), cx);
                }))
        };
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let count = theme::one_pane(window)
            .then(|| self.summary(cx).map(|summary| summary_line(summary, cx)))
            .flatten();
        let refused = open.refused(cx);
        let refused = refused.map(|refused| said_wrong(&name_id(tab), refused, cx));
        let body = v_flex()
            .w_full()
            .pl(theme::tab_grip_width())
            .pt(space.sm)
            .pb(space.lg)
            .gap(space.lg)
            .when(refused.is_some() || count.is_some() || own, |body| {
                body.child(
                    v_flex()
                        .gap(space.sm)
                        .children(refused)
                        .children(count)
                        .children(own.then(|| muted_line(text!("tab_editor.any_of"), cx)))
                        .children(open.fields.iter().cloned()),
                )
            })
            .child(
                h_flex()
                    .items_start()
                    .gap(space.lg)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_role(TextRole::Label).child(text!("tab_editor.learn")))
                            .child(muted_line(text!("tab_editor.learn_note"), cx))
                            .children(self.render_failed(&learn_id, cx)),
                    )
                    .child(learn),
            )
            .children(own.then(|| {
                h_flex()
                    .flex_wrap()
                    .gap(space.sm)
                    .child(
                        Button::new("delete-tab")
                            .ghost()
                            .ml(-space.sm)
                            .px(space.sm)
                            .text_color(theme.danger)
                            .label(text!("tab_editor.delete"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_delete(tab, window, cx);
                            })),
                    )
                    .child(muted_line(text!("tab_editor.delete_note"), cx))
            }));
        Some(body.into_any_element())
    }
}

/// `reason` under the control `id`, whose last change wasn't saved.
fn said_wrong(id: &str, reason: &SharedString, cx: &App) -> AnyElement {
    error_line(reason.clone(), cx)
        .id(SharedString::from(format!("failed/{id}")))
        .test_support()
        .aria_label(reason.clone())
        .into_any_element()
}

fn summary_line(summary: SharedString, cx: &App) -> impl gpui_kit::Styled + IntoElement + use<> {
    div()
        .id("tab-summary")
        .test_support()
        .aria_label(summary.clone())
        .text_role(TextRole::Chrome)
        .text_color(cx.theme().muted_foreground)
        .child(summary)
}

/// What a tab's row is dragged to another place by.
fn render_grip(tab: Category, name: &SharedString, cx: &Context<TabEditor>) -> impl IntoElement + use<> {
    let dragged = DraggedTab {
        category: tab,
        name: name.clone(),
    };
    h_flex()
        .id(SharedString::from(format!("grip-{}", tab.key())))
        .test_support()
        .h(theme::tab_button_size())
        .cursor_grab()
        .text_color(cx.theme().muted_foreground)
        .when(
            !cx.has_active_drag(),
            gpui_kit::InteractiveElement::block_mouse_except_scroll,
        )
        .child(Icon::new(IconName::GripVertical).size(theme::tab_arrow_size()))
        .on_drag(dragged, move |dragged, _, _, cx| {
            let (category, name) = (dragged.category, dragged.name.clone());
            cx.new(|_| DraggedTab { category, name })
        })
}

impl Render for TabEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The row was let go.
        if !cx.has_active_drag() {
            self.landing = None;
        }
        if self.in_settings {
            return self.render_rows(window, cx).into_any_element();
        }
        let rows = self.render_rows(window, cx);
        let saved = self.saved.is_some().then(|| saved_stamp(cx));
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        v_flex()
            .id("tab-editor")
            .test_support()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .justify_end()
                    .px(space.md)
                    .pt(space.sm)
                    .child(
                        small_button("tabs-done", text!("tab_editor.done"), cx)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(TabEditorEvent::Done))),
                    ),
            )
            .child(
                v_flex()
                    .id("tab-editor-scroll")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(theme::tab_editor_inset())
                    .pt(space.sm)
                    .pb(space.xl)
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(theme::tab_editor_width())
                            .gap(space.lg)
                            .child(
                                v_flex()
                                    .gap(space.xs)
                                    .child(
                                        h_flex()
                                            .gap(space.md)
                                            .child(
                                                div()
                                                    .id("tab-editor-title")
                                                    .test_support()
                                                    .text_role(TextRole::Subject)
                                                    .child(text!("tabs.name")),
                                            )
                                            .children(saved),
                                    )
                                    .child(
                                        div()
                                            .text_role(TextRole::List)
                                            .text_color(theme.muted_foreground)
                                            .child(text!("tab_editor.note")),
                                    ),
                            )
                            .child(rows),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
