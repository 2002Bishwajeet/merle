//! What every settings view is built from (docs/DESIGN.md, "Settings"): groups of rows in one column,
//! the controls that save themselves, inline forms and fingerprints. The `gallery` shows each part.

use std::cell::Cell;
use std::rc::Rc;

use engine::{Settings, is_valid_email};
use gpui_kit::assets::IconName;
use gpui_kit::base::{self, SelectableText};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, ThemeStyled as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, Axis, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems, RenderOnce, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity, Window,
    canvas, div, point, prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use crate::components::{address_line, error_line, muted_line, small_button};
use crate::theme::{self, StyledText as _, TextRole};

/// What picking the choice at an index does.
pub(crate) type Choose = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// What opening or closing a row does.
type Toggle = Box<dyn Fn(bool, &ClickEvent, &mut Window, &mut App)>;

impl SettingsScreen {
    /// A 28×16 switch for a setting, `cta` when on, that saves itself.
    pub(super) fn toggle(
        &self,
        id: impl Into<SharedString>,
        on: bool,
        enabled: bool,
        set: impl Fn(&mut Settings, bool) + 'static,
        cx: &Context<Self>,
    ) -> Switch {
        let id = id.into();
        Switch::new(id.clone())
            .small()
            .checked(on)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.save(id.clone(), |settings| set(settings, on), cx);
            }))
    }

    /// A row with a [`toggle`](Self::toggle), and under it why the last change of it wasn't saved.
    pub(super) fn switch_row(
        &self,
        id: impl Into<SharedString>,
        name: impl Into<SharedString>,
        on: bool,
        enabled: bool,
        set: impl Fn(&mut Settings, bool) + 'static,
        cx: &Context<Self>,
    ) -> Row {
        let (id, name) = (id.into(), name.into());
        let failed = self.failed(&id, cx);
        Row::new(name.clone())
            .disabled(!enabled)
            .control(self.toggle(id, on, enabled, set, cx).accessibility_label(name))
            .failed(failed)
    }

    /// A group of [`radios`] for a setting that is `current`, one for each of `options`: a value, its
    /// key, its name and what it does.
    pub(super) fn radio_setting<T: Copy + PartialEq + 'static>(
        &self,
        (id, title): (&'static str, SharedString),
        current: T,
        options: &[(T, &'static str, SharedString, SharedString)],
        set: fn(&mut Settings, T),
        cx: &Context<Self>,
    ) -> Group {
        let choices = options
            .iter()
            .map(|(_, key, name, line)| Choice::new(format!("{id}-{key}"), name.clone(), line.clone()));
        let chosen = options.iter().position(|&(value, ..)| value == current);
        let values = options.iter().map(|&(value, ..)| value).collect();
        Group::new(title)
            .child(radios(id, choices, chosen, self.choose(id, values, set, cx), cx))
            .children(self.failed(id, cx))
    }

    /// A row for a setting that is `current`, with a menu of `options`: a value, its key and its
    /// name. Its button says `shown`.
    pub(super) fn menu_setting<T: Clone + PartialEq + 'static>(
        &self,
        (id, name): (impl Into<SharedString>, SharedString),
        (current, shown): (T, SharedString),
        options: &[(T, String, SharedString)],
        set: impl Fn(&mut Settings, T) + 'static,
        cx: &Context<Self>,
    ) -> Row {
        let id = id.into();
        let values = options.iter().map(|(value, ..)| value.clone()).collect();
        let choose = self.choose(id.clone(), values, set, cx);
        self.menu_row((id, name), (current, shown), options, choose, cx)
    }

    /// [`Self::menu_setting`] where `choose` decides what a pick does.
    pub(super) fn menu_row<T: PartialEq>(
        &self,
        (id, name): (SharedString, SharedString),
        (current, shown): (T, SharedString),
        options: &[(T, String, SharedString)],
        choose: Choose,
        cx: &Context<Self>,
    ) -> Row {
        let choices = options
            .iter()
            .map(|(_, key, name)| (format!("{id}-{key}").into(), name.clone()))
            .collect();
        let chosen = options.iter().position(|(value, ..)| *value == current);
        Row::new(name.clone())
            .failed(self.failed(&id, cx))
            .control(choice_menu(
                menu_button(id, &name, shown, cx),
                choices,
                chosen,
                choose,
            ))
    }

    /// Saves the one of `values` picked, for the control `id`.
    pub(super) fn choose<T: Clone + 'static>(
        &self,
        id: impl Into<SharedString>,
        values: Vec<T>,
        set: impl Fn(&mut Settings, T) + 'static,
        cx: &Context<Self>,
    ) -> Choose {
        let (this, id) = (cx.weak_entity(), id.into());
        Rc::new(move |at, _, cx| {
            if let Some(value) = values.get(at).cloned() {
                this.update(cx, |this, cx| {
                    this.save(id.clone(), |settings| set(settings, value), cx);
                })
                .ok();
            }
        })
    }

    /// Why the last change of the control `id` wasn't saved, to go under it.
    pub(super) fn failed(&self, id: &str, cx: &App) -> Option<AnyElement> {
        let (_, reason) = self.failed.as_ref().filter(|(control, _)| control == id)?;
        Some(failed_line(id, reason, cx))
    }
}

/// Why the last change of the control `id` wasn't saved.
pub(crate) fn failed_line(id: &str, reason: &SharedString, cx: &App) -> AnyElement {
    error_line(reason.clone(), cx)
        .id(SharedString::from(format!("failed/{id}")))
        .test_support()
        .aria_label(reason.clone())
        .into_any_element()
}

/// A view's title, with "Saved" beside it for a while after a change.
pub(crate) fn view_title(title: SharedString, saved: bool, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .gap(theme.spacing_tokens().md)
        .child(
            div()
                .id("settings-title")
                .test_support()
                .aria_label(title.clone())
                .text_role(TextRole::ViewTitle)
                .child(title),
        )
        .children(saved.then(|| saved_stamp(cx)))
}

/// What a view says for a while after a control of it saved.
pub(crate) fn saved_stamp(cx: &App) -> impl IntoElement + use<> {
    done("settings-saved", text!("settings.saved"), cx)
}

/// `word` in `ok`, for something just done.
pub(super) fn done(id: &'static str, word: SharedString, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .test_support()
        .aria_label(word.clone())
        .text_role(TextRole::Chrome)
        .text_color(cx.theme().success)
        .child(word)
}

/// A part of a settings view: its title at 16/500 and a `mute` note, both when it has them, over its
/// content, with a control beside them at the end.
#[derive(IntoElement, Default)]
pub(crate) struct Group {
    title: Option<SharedString>,
    note: Option<SharedString>,
    aside: Option<AnyElement>,
    children: Vec<AnyElement>,
}

impl Group {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: Some(title.into()),
            ..Self::default()
        }
    }

    pub(crate) fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Puts `aside` at the end of the line with the title.
    pub(crate) fn aside(mut self, aside: impl IntoElement) -> Self {
        self.aside = Some(aside.into_any_element());
        self
    }

    pub(crate) fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    pub(crate) fn children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.children
            .extend(children.into_iter().map(IntoElement::into_any_element));
        self
    }
}

impl RenderOnce for Group {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let headed = self.title.is_some() || self.note.is_some();
        v_flex()
            .w_full()
            .gap(space.md)
            .when(headed, |group| {
                group.child(
                    h_flex()
                        .items_end()
                        .gap(space.lg)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(space.xs)
                                .children(
                                    self.title
                                        .map(|title| div().text_role(TextRole::SectionTitle).child(title)),
                                )
                                .children(self.note.map(|note| {
                                    muted_line(note, cx).max_w(theme::accounts::settings_note_width())
                                })),
                        )
                        .children(self.aside),
                )
            })
            .child(v_flex().w_full().gap(space.lg).children(self.children))
    }
}

/// `rows` one under another, split by 1 px `line` rules.
pub(crate) fn rows(rows: impl IntoIterator<Item = impl IntoElement>, cx: &App) -> Div {
    let line = cx.theme().border;
    v_flex()
        .w_full()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .w_full()
                .when(index > 0, |ruled| ruled.border_t_1().border_color(line))
                .child(row)
        }))
}

/// A row of a settings view, at least 56 px: its name over what it does, and its control at the end.
/// One that [`opens`](Self::opens) ends in a chevron and shows its body under it while it is open.
#[derive(IntoElement)]
pub(crate) struct Row {
    lead: Option<AnyElement>,
    name: SharedString,
    beside: Option<SharedString>,
    note: Option<AnyElement>,
    state: Option<Standing>,
    control: Option<AnyElement>,
    cells: Option<AnyElement>,
    failed: Option<AnyElement>,
    disabled: bool,
    height: Rems,
    spoken: Option<SharedString>,
    opens: Option<Opens>,
}

/// How it stands with what a row is about, in words beside its chevron.
pub(crate) struct Standing {
    pub(crate) icon: Option<IconName>,
    pub(crate) words: SharedString,
    /// Whether it asks something of the user, so the words are in `ink` rather than `mute`.
    pub(crate) needs: bool,
}

struct Opens {
    id: SharedString,
    focus: Option<FocusHandle>,
    body: Option<AnyElement>,
    on_toggle: Toggle,
}

impl Row {
    pub(crate) fn new(name: impl Into<SharedString>) -> Self {
        Self {
            lead: None,
            name: name.into(),
            beside: None,
            note: None,
            state: None,
            control: None,
            cells: None,
            failed: None,
            disabled: false,
            height: theme::settings_row_height(),
            spoken: None,
            opens: None,
        }
    }

    /// Its least height, unless it has the usual one.
    pub(crate) fn height(mut self, height: Rems) -> Self {
        self.height = height;
        self
    }

    /// What a screen reader says for the button of a row that [`opens`](Self::opens), in place of the name
    /// alone.
    pub(crate) fn spoken(mut self, spoken: impl Into<SharedString>) -> Self {
        self.spoken = Some(spoken.into());
        self
    }

    /// Whose row it is, drawn before its name.
    pub(crate) fn lead(mut self, lead: impl IntoElement) -> Self {
        self.lead = Some(lead.into_any_element());
        self
    }

    /// The address of the person the row is named after, in `mute` on the line of the name.
    pub(crate) fn beside(mut self, address: Option<SharedString>) -> Self {
        self.beside = address;
        self
    }

    pub(crate) fn note(mut self, note: impl IntoElement) -> Self {
        self.note = Some(note.into_any_element());
        self
    }

    pub(crate) fn state(mut self, state: Standing) -> Self {
        self.state = Some(state);
        self
    }

    pub(crate) fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }

    /// Makes it a row of a table: its columns after the name. A click on them opens the row too.
    pub(crate) fn cells(mut self, cells: impl IntoElement) -> Self {
        self.cells = Some(cells.into_any_element());
        self.height(theme::agents_row_height())
    }

    /// Why the last change wasn't saved, from [`SettingsScreen::failed`].
    pub(crate) fn failed(mut self, failed: Option<AnyElement>) -> Self {
        self.failed = failed;
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Has a click, Return and Space ask `on_toggle` to open or close the row, whose button is `id`.
    /// It is open while it has a `body`.
    pub(crate) fn opens(
        mut self,
        id: impl Into<SharedString>,
        body: Option<impl IntoElement>,
        on_toggle: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.opens = Some(Opens {
            id: id.into(),
            focus: None,
            body: body.map(IntoElement::into_any_element),
            on_toggle: Box::new(on_toggle),
        });
        self
    }

    /// Gives the button of a row that [`opens`](Self::opens) the focus `focus`, to come back to it.
    pub(crate) fn focus(mut self, focus: Option<&FocusHandle>) -> Self {
        if let Some(opens) = &mut self.opens {
            opens.focus = focus.cloned();
        }
        self
    }
}

impl RenderOnce for Row {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let table_row = self
            .opens
            .as_ref()
            .filter(|_| self.cells.is_some())
            .map(|opens| SharedString::from(format!("{}/line", opens.id)));
        let (button, body) = match self.opens {
            Some(opens) => {
                let spoken = self.spoken.unwrap_or_else(|| match &self.state {
                    Some(state) => format!("{}, {}", self.name, state.words).into(),
                    None => self.name.clone(),
                });
                let button = open_button(
                    (opens.id, opens.focus),
                    spoken,
                    opens.body.is_some(),
                    self.disabled,
                    opens.on_toggle,
                    window,
                    cx,
                );
                (Some(button), opens.body)
            }
            None => (None, None),
        };
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let chevron = button.is_some().then(|| {
            let icon = match body {
                Some(_) => IconName::ChevronUp,
                None => IconName::ChevronDown,
            };
            Icon::new(icon).flex_shrink_0().text_color(theme.muted_foreground)
        });
        let name = match is_valid_email(&self.name) {
            true => address_line(&self.name),
            false => div().truncate().child(self.name),
        };
        let state = self.state.map(|state| {
            h_flex()
                .flex_none()
                .gap(space.xs)
                .text_role(TextRole::List)
                .text_color(match state.needs {
                    true => theme.foreground,
                    false => theme.muted_foreground,
                })
                .children(state.icon.map(Icon::new))
                .child(
                    div()
                        .max_w(theme::accounts::row_state_width())
                        .truncate()
                        .child(state.words),
                )
        });
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap(space.sm)
                    .child(
                        name.min_w_0()
                            .text_role(TextRole::Label)
                            .when(self.disabled, |name| name.text_color(theme.muted_foreground)),
                    )
                    .children(self.beside.map(|address| {
                        address_line(&address)
                            .text_role(TextRole::List)
                            .text_color(theme.muted_foreground)
                    })),
            )
            .children(self.note.map(|note| {
                div()
                    .text_role(TextRole::Chrome)
                    .text_color(theme.muted_foreground)
                    .child(note)
            }))
            .children(self.failed);
        // The button lies under the words, so the control beside them isn't inside it.
        let line = div().relative().w_full().children(button).child(
            h_flex()
                .w_full()
                .min_h(self.height)
                .py(space.sm)
                .gap(space.lg)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(space.md)
                        .children(self.lead)
                        .child(words),
                )
                .children(self.cells)
                .children(state)
                .children(
                    self.control
                        .map(|control| div().flex_none().block_mouse_except_scroll().child(control)),
                )
                .children(chevron),
        );
        let line = match table_row {
            Some(id) => line.id(id).role(Role::Row).into_any_element(),
            None => line.into_any_element(),
        };
        v_flex()
            .w_full()
            .child(line)
            .children(body.map(|body| div().w_full().pb(space.lg).child(body)))
    }
}

/// The button a row that opens is, with a focus of its own unless it is given one, 8 px past its
/// text on both sides.
pub(crate) fn open_button(
    (id, focus): (SharedString, Option<FocusHandle>),
    name: SharedString,
    open: bool,
    disabled: bool,
    on_toggle: impl Fn(bool, &ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> base::AccordionTrigger {
    let focus = focus.unwrap_or_else(|| {
        let own = window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle());
        own.read(cx).clone()
    });
    let focus = focus.tab_stop(true);
    let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    base::AccordionTrigger::new(id)
        .open(open)
        .disabled(disabled)
        .on_change(on_toggle)
        .aria_label(name)
        .when(!disabled, |button| {
            button.track_focus(&focus).hover(|style| style.bg(theme.accent))
        })
        .absolute()
        .top_0()
        .bottom_0()
        .left(-space.sm)
        .right(-space.sm)
        .rounded(theme.radius)
        .when(keyboard, |button| button.focus_ring_style(window, cx))
}

/// One of the few things a setting can be: what it is and what that does.
pub(crate) struct Choice {
    id: SharedString,
    name: SharedString,
    line: SharedString,
    disabled: bool,
}

impl Choice {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        name: impl Into<SharedString>,
        line: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            line: line.into(),
            disabled: false,
        }
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// What a screen reader says for it.
    fn spoken(&self) -> String {
        match self.line.is_empty() {
            true => self.name.to_string(),
            false => format!("{}. {}", self.name, self.line),
        }
    }

    fn words(&self, name: TextRole, chosen: bool, cx: &App) -> Div {
        let theme = cx.theme();
        v_flex()
            .min_w_0()
            .child(
                div()
                    .text_role(name)
                    .when(chosen, |name| name.font_weight(FontWeight::SEMIBOLD))
                    .when(self.disabled, |name| name.text_color(theme.muted_foreground))
                    .child(self.name.clone()),
            )
            .children((!self.line.is_empty()).then(|| muted_line(self.line.clone(), cx)))
    }
}

/// Radios with a line under each that says what it does. Their focus ring stands 4 px clear of them.
pub(crate) fn radios(
    id: impl Into<SharedString>,
    choices: impl IntoIterator<Item = Choice>,
    chosen: Option<usize>,
    choose: Choose,
    cx: &App,
) -> RadioGroup {
    let space = cx.theme().spacing_tokens();
    RadioGroup::new(id.into())
        .selected_index(chosen)
        .on_click(move |at, window, cx| choose(*at, window, cx))
        .mx(-space.xs)
        .children(choices.into_iter().map(|choice| {
            Radio::new(choice.id.clone())
                .disabled(choice.disabled)
                .accessibility_label(choice.spoken())
                .gap_x(space.md)
                .px(space.xs)
                .py(space.xxs)
                .child(choice.words(TextRole::Label, false, cx))
        }))
}

/// A choice a picture explains, `picture` over its name; the chosen one has a 2 px `cta` ring.
#[derive(IntoElement)]
struct Tile {
    choice: Choice,
    picture: AnyElement,
    chosen: bool,
    /// Its place among all of them, counted from 0.
    place: (usize, usize),
    height: Rems,
    choose: Choose,
}

/// Picture tiles side by side.
pub(crate) fn tiles(
    id: &'static str,
    tiles: Vec<(Choice, AnyElement)>,
    chosen: Option<usize>,
    height: Rems,
    choose: &Choose,
    cx: &App,
) -> base::RadioGroup {
    let count = tiles.len();
    base::RadioGroup::new(id)
        .axis(Axis::Horizontal)
        .flex()
        .w_full()
        .gap(cx.theme().spacing_tokens().lg)
        .children(tiles.into_iter().enumerate().map(|(at, (choice, picture))| Tile {
            choice,
            picture,
            chosen: chosen == Some(at),
            place: (at, count),
            height,
            choose: choose.clone(),
        }))
}

impl RenderOnce for Tile {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            choice,
            picture,
            chosen,
            place: (at, count),
            height,
            choose,
        } = self;
        let focus = window
            .use_keyed_state(choice.id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
        let theme = cx.theme();
        let edge = div()
            .absolute()
            .inset_0()
            .rounded(theme.radius_lg)
            .map(|edge| match chosen {
                true => edge.border_2().border_color(theme.primary),
                false => edge.border_1().border_color(theme.border),
            })
            .when(!chosen && !choice.disabled, |edge| {
                edge.group_hover(choice.id.clone(), |edge| {
                    edge.border_color(theme.muted_foreground)
                })
            });
        let frame = div()
            .relative()
            .w_full()
            .h(height)
            .rounded(theme.radius_lg)
            .bg(theme.sidebar)
            .when(choice.disabled, |frame| frame.opacity(0.5))
            .when(keyboard, |frame| frame.focus_ring_style(window, cx))
            .child(picture)
            .child(edge);
        base::Radio::new(choice.id.clone())
            .checked(chosen)
            .disabled(choice.disabled)
            .track_focus(&focus)
            .set_position(at + 1, count)
            .accessibility_label(choice.spoken())
            .on_change(move |_, _, window, cx| choose(at, window, cx))
            .group(choice.id.clone())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(theme.spacing_tokens().sm)
            .child(frame)
            .child(choice.words(TextRole::List, chosen, cx))
    }
}

/// The 32 px button that shows what a setting `name` is; [`choice_menu`] gives it its menu.
pub(crate) fn menu_button(
    id: impl Into<SharedString>,
    name: &SharedString,
    value: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let value = value.into();
    small_button(id, value.clone(), cx)
        .dropdown_caret(true)
        .accessibility_label(format!("{name}: {value}"))
}

/// `button` with a menu of `choices` (element id and label), the one at `chosen` ticked.
pub(crate) fn choice_menu(
    button: Button,
    choices: Vec<(SharedString, SharedString)>,
    chosen: Option<usize>,
    choose: Choose,
) -> impl IntoElement {
    button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
        choices.iter().enumerate().fold(menu, |menu, (at, (id, label))| {
            let (id, shown, choose) = (id.clone(), label.clone(), choose.clone());
            menu.item(
                PopupMenuItem::element(move |_, _| {
                    h_flex()
                        .id(id.clone())
                        .test_support()
                        .h(theme::accounts::menu_item_height())
                        .child(shown.clone())
                })
                .accessibility_label(label.clone())
                .checked(chosen == Some(at))
                .on_click(move |_, window, cx| choose(at, window, cx)),
            )
        })
    })
}

/// A link in a line of [`TextRole::Chrome`] to the page at `url`, which opens in the browser.
pub(super) fn link_out(id: &'static str, label: SharedString, url: &'static str, cx: &App) -> Button {
    let theme = cx.theme();
    Button::new(id)
        .link()
        .h(TextRole::Chrome.line_height())
        .text_color(theme.foreground)
        .accessibility_label(label.clone())
        .child(
            h_flex()
                .gap(theme.spacing_tokens().xs)
                .text_role(TextRole::Chrome)
                .child(div().underline().child(label))
                .child(Icon::new(IconName::ExternalLink).size(TextRole::Meta.size())),
        )
        .on_click(move |_, _, cx| cx.open_url(url))
}

/// One option of a segmented control: the chosen one on `selected` in `ink`, the others on
/// `sheet` in `mute`.
pub(crate) fn segment(id: impl Into<SharedString>, label: SharedString, chosen: bool, cx: &App) -> Button {
    let theme = cx.theme();
    let (fill, text) = if chosen {
        (theme::selected_fill(theme), theme.foreground)
    } else {
        (theme.background, theme.muted_foreground)
    };
    Button::new(id.into())
        .label(label)
        .selected(chosen)
        .bg(fill)
        .text_color(text)
}

/// A menu item's click handler that runs `action` on the settings view while it is open, with the
/// focus back in the view first, so a dialog `action` opens returns it there and Esc still leaves.
pub(super) fn on_screen(
    this: &WeakEntity<SettingsScreen>,
    action: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, window, cx| {
        this.update(cx, |this, cx| {
            this.focus.focus(window, cx);
            action(this, window, cx);
        })
        .ok();
    }
}

/// Scrolls `view` once, when what this covers is first drawn, until all of it is in view with the
/// `head` over it.
pub(super) fn reveal(
    view: &ScrollHandle,
    in_view: &Rc<Cell<bool>>,
    head: Rems,
    cx: &App,
) -> impl IntoElement {
    let (view, in_view) = (view.clone(), in_view.clone());
    let margin = cx.theme().spacing_tokens().lg;
    canvas(
        move |covered, window, _| {
            if in_view.replace(true) {
                return;
            }
            let shown = view.bounds();
            let above = covered.top() - head.to_pixels(window.rem_size()) - shown.top();
            let below = covered.bottom() + margin - shown.bottom();
            let by = below.max(Pixels::ZERO).min(above);
            if by != Pixels::ZERO {
                view.set_offset(view.offset() - point(Pixels::ZERO, by));
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

/// `control` under its 14/500 label, 8 px above it.
pub(super) fn labelled(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .w_full()
        .gap(cx.theme().spacing_tokens().sm)
        .child(div().text_role(TextRole::Label).child(label.into()))
        .child(control)
}

/// The button that shows and hides what is under it, shown while `open`.
pub(super) fn fold_button(
    id: impl Into<SharedString>,
    label: SharedString,
    open: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let icon = match open {
        true => IconName::ChevronDown,
        false => IconName::ChevronRight,
    };
    h_flex().child(
        Button::new(id.into())
            .ghost()
            .ml(-space.sm)
            .px(space.sm)
            .icon(Icon::new(icon))
            .label(label)
            .text_color(theme.muted_foreground)
            .aria_expanded(open)
            .on_click(on_click),
    )
}

/// A field, `{id}-address`, and `{id}-add`, which adds what is typed in it.
pub(super) fn add_field(
    id: &str,
    field: &Entity<InputState>,
    on_add: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .gap(cx.theme().spacing_tokens().sm)
        .child(
            div()
                .id(SharedString::from(format!("{id}-address")))
                .test_support()
                .flex_1()
                .child(Input::new(field).min_h(theme::form_control_height())),
        )
        .child(
            Button::new(SharedString::from(format!("{id}-add")))
                .outline()
                .label(text!("agents.add"))
                .on_click(on_add),
        )
}

/// `text` with the button `id` that removes it, which a screen reader calls `remove`.
pub(super) fn removable_chip(
    id: String,
    text: &str,
    remove: SharedString,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    h_flex()
        .max_w_full()
        .h(theme::agents_chip_height())
        .pl(space.md)
        .pr(space.xs)
        .gap(space.xs)
        .rounded_full()
        .bg(theme.secondary)
        .text_role(TextRole::Chrome)
        .child(div().min_w_0().truncate().child(text.to_owned()))
        .child(
            Button::new(SharedString::from(id))
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::Close))
                .tooltip(text!("dialog.remove"))
                .accessibility_label(remove)
                .on_click(on_remove),
        )
}

/// The Cancel and confirm buttons that end an inline form.
pub(super) fn form_buttons(
    (id, confirm): (&'static str, SharedString),
    busy: Option<SharedString>,
    on_cancel: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
    on_confirm: impl Fn(&mut SettingsScreen, &mut Window, &mut Context<SettingsScreen>) + 'static,
    cx: &Context<SettingsScreen>,
) -> Div {
    let working = busy.is_some();
    h_flex()
        .justify_end()
        .gap(cx.theme().spacing_tokens().sm)
        .child(
            Button::new(SharedString::from(format!("cancel-{id}")))
                .ghost()
                .label(text!("dialog.cancel"))
                .disabled(working)
                .on_click(cx.listener(move |this, _, window, cx| on_cancel(this, window, cx))),
        )
        .child(
            Button::new(SharedString::from(format!("finish-{id}")))
                .primary()
                .label(busy.unwrap_or(confirm))
                .disabled(working)
                .on_click(cx.listener(move |this, _, window, cx| on_confirm(this, window, cx))),
        )
}

/// `text`, a fingerprint or key, in monospace.
pub(super) fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .child(text.into())
}

/// A fingerprint in monospace, grouped in fours, five groups to a line as OpenPGP tools show one.
pub(crate) fn fingerprint(fingerprint: &str, cx: &App) -> Div {
    v_flex().children(
        fingerprint_lines(fingerprint)
            .into_iter()
            .map(|line| mono(line, cx)),
    )
}

/// A key's `fingerprint` at 16/26, to read out and to select. `id` is the element's, and `name` what a
/// screen reader says before it.
pub(super) fn key_fingerprint(
    id: &'static str,
    name: Option<&SharedString>,
    fingerprint: &str,
    cx: &App,
) -> impl IntoElement + use<> {
    let spoken = text!("keys.fingerprint", fingerprint = spaced(fingerprint));
    h_flex().child(
        div()
            .id(id)
            .role(Role::Group)
            .aria_label(match name {
                Some(name) => format!("{name}. {spoken}").into(),
                None => spoken,
            })
            .test_support()
            .cursor_text()
            .font_family(cx.theme().mono_font_family.clone())
            .text_role(TextRole::Fingerprint)
            .child(SelectableText::new(
                SharedString::from(format!("{id}-text")),
                fingerprint_lines(fingerprint).join("\n"),
            )),
    )
}

/// The lines [`fingerprint`] shows one on.
fn fingerprint_lines(fingerprint: &str) -> Vec<String> {
    let spaced = spaced(fingerprint);
    let groups: Vec<&str> = spaced.split(' ').collect();
    groups.chunks(5).map(|line| line.join(" ")).collect()
}

/// A fingerprint in groups of four, as people read them out.
pub(super) fn spaced(fingerprint: &str) -> String {
    fingerprint
        .as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk))
        .collect::<Vec<_>>()
        .join(" ")
}
