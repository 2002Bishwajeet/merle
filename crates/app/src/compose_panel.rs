//! The panel a new message is written in (docs/DESIGN.md, "Compose"): it floats over the window, so
//! the message beside it stays readable. Here are its place and size, its top strip, which drags it to
//! the other corner, and Large, the same message over a scrim in the middle of the window.

use std::rc::Rc;

use engine::{AccountId, Address, Answer, ComposeCorner, ComposePlace, LocalDraft, MessageId};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, Context, DragMoveEvent, Empty,
    Entity, FontWeight, Global, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, container_query, div, ease_out_quint, point, prelude::FluentBuilder as _,
    size,
};

use crate::components::{Hint, Hinted as _};
use crate::compose::{self, Close, Compose};
use crate::inbox::{Inbox, MoveCompose};
use crate::inbox_tabs::{fit, more_button, more_width};
use crate::theme::{self, StyledText as _, TextRole, label_width};

/// A new message in the panel's strip.
#[derive(Debug, Clone)]
pub(crate) struct OpenDraft {
    pub(crate) id: u64,
    pub(crate) account: AccountId,
    /// As of when it was last in front.
    pub(crate) name: SharedString,
    /// Whom it was opened to, while nobody has written in it, so the store doesn't have it.
    pub(crate) blank: Option<Vec<Address>>,
    /// The user turned Encrypt or Sign on or off, so recipients no longer decide.
    pub(crate) protection_chosen: bool,
    pub(crate) answers: Option<(MessageId, Answer)>,
    /// A reply or forward nobody has written in, as it was opened: its quote can't be made again from
    /// its recipients.
    pub(crate) untouched: Option<Rc<LocalDraft>>,
}

impl OpenDraft {
    /// A new message to nobody yet, which nobody has written in.
    pub(crate) fn is_new(&self) -> bool {
        self.answers.is_none() && self.blank.as_ref().is_some_and(Vec::is_empty)
    }
}

/// The new messages, and the replies moved out from under their message, in the order they were opened:
/// tabs in its strip, or folded under the list. Only the one in front has an editor. They stay open while
/// the window is closed, until Merle quits.
#[derive(Debug, Default)]
pub(crate) struct OpenDrafts {
    drafts: Vec<OpenDraft>,
    /// The one in front, or the last that was.
    front: Option<u64>,
}

impl Global for OpenDrafts {}

impl OpenDrafts {
    pub(crate) fn all(&self) -> &[OpenDraft] {
        &self.drafts
    }

    pub(crate) fn get(&self, id: u64) -> Option<&OpenDraft> {
        self.drafts.iter().find(|draft| draft.id == id)
    }

    /// Puts `draft` in front, at its place or after the others. What it was if it was among them.
    pub(crate) fn bring(&mut self, draft: OpenDraft) -> Option<OpenDraft> {
        self.front = Some(draft.id);
        let was = self.get(draft.id).cloned();
        if !self.note(&draft) {
            self.drafts.push(draft);
        }
        was
    }

    /// Takes over the name and state of `draft`, if it is among them.
    pub(crate) fn note(&mut self, draft: &OpenDraft) -> bool {
        let known = self.drafts.iter_mut().find(|open| open.id == draft.id);
        known.map(|open| open.clone_from(draft)).is_some()
    }

    /// Takes draft `id` out, and says which one was beside it.
    pub(crate) fn remove(&mut self, id: u64) -> Option<u64> {
        let at = self.drafts.iter().position(|draft| draft.id == id)?;
        self.drafts.remove(at);
        let beside = self.drafts.get(at).or(self.drafts.last())?;
        Some(beside.id)
    }

    pub(crate) fn retain(&mut self, stays: impl FnMut(&OpenDraft) -> bool) {
        self.drafts.retain(stays);
    }

    /// The draft after `id`, or with `forward` false the one before it, round from one end to the other.
    pub(crate) fn beside(&self, id: u64, forward: bool) -> Option<u64> {
        let at = self.drafts.iter().position(|draft| draft.id == id)?;
        let steps = if forward { 1 } else { self.drafts.len() - 1 };
        let beside = &self.drafts[(at + steps) % self.drafts.len()];
        Some(beside.id)
    }

    /// The two drafts the folded strip shows, the last one in front among them, and the others.
    fn folded(&self) -> (Vec<&OpenDraft>, Vec<&OpenDraft>) {
        let last = self.drafts.iter().position(|draft| Some(draft.id) == self.front);
        let last = last.unwrap_or_default();
        let firsts = if last < 2 { 2 } else { 1 };
        let (shown, others): (Vec<_>, Vec<_>) = self
            .drafts
            .iter()
            .enumerate()
            .partition(|&(at, _)| at < firsts || at == last);
        let drafts = |these: Vec<(usize, _)>| these.into_iter().map(|(_, draft)| draft).collect();
        (drafts(shown), drafts(others))
    }
}

/// What the user asks of the strip of the draft in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StripEvent {
    /// The panel folds away, its drafts kept.
    Fold,
    /// This draft comes to the front.
    Show(u64),
    /// The draft after this one comes to the front, or the one before.
    Step { forward: bool },
    /// The reply under its message moves to the panel.
    PopOut,
}

/// Where an open message stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stands {
    /// In the panel, in this bottom corner of the window. A window of one pane has only the right one,
    /// and shows this one again once it is wider.
    Panel(ComposeCorner),
    /// In the middle over the scrim. From there it goes back to the panel in this corner.
    Large(ComposeCorner),
    /// In the sheet, in place of the message read.
    Reader,
}

impl Stands {
    /// Where the panel of a message that stands so is in `window`, if it has one.
    fn place(self, window: &Window) -> Option<Bounds<Pixels>> {
        let (viewport, rem_size) = (window.viewport_size(), window.rem_size());
        let one_pane = theme::one_pane(window);
        let (most, inset) = match self {
            Stands::Panel(corner) => (
                theme::compose_panel_size(corner, one_pane),
                theme::compose_panel_inset(corner, one_pane),
            ),
            Stands::Large(_) => (theme::compose_large_size(), theme::compose_large_inset()),
            Stands::Reader => return None,
        };
        let panel = size(
            most.width
                .to_pixels(rem_size)
                .min(viewport.width - inset.width * 2.),
            most.height
                .to_pixels(rem_size)
                .min(viewport.height - inset.height * 2.),
        );
        let spare = size(viewport.width - panel.width, viewport.height - panel.height);
        let origin = match self {
            Stands::Large(_) => point(spare.width / 2., spare.height / 2.),
            Stands::Panel(ComposeCorner::Left) if !one_pane => {
                point(inset.width, spare.height - inset.height)
            }
            _ => point(spare.width - inset.width, spare.height - inset.height),
        };
        Some(Bounds::new(origin, panel))
    }
}

/// The panel is being dragged by its strip.
struct MovePanel;

/// Where the pointer has hold of the panel, and where it has dragged it.
#[derive(Debug, Default)]
pub(crate) struct DraggedPanel {
    /// The pointer's place in the panel when it was pressed.
    held: Point<Pixels>,
    /// The panel's top left corner, until it is let go.
    origin: Option<Point<Pixels>>,
}

impl DraggedPanel {
    /// The panel is back where it stands.
    pub(crate) fn stop(&mut self) {
        self.origin = None;
    }
}

/// How the panel gets to its place, or leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Motion {
    Still,
    /// Opened with the pointer.
    Rises,
    /// Folded with the pointer: on its way out, it takes nothing.
    Sinks,
}

/// Draws `compose` over `shell`, at `place`.
pub(crate) fn over<E: ParentElement>(
    shell: E,
    compose: &Entity<Compose>,
    place: Bounds<Pixels>,
    motion: Motion,
    cx: &Context<Inbox>,
) -> E {
    let theme = cx.theme();
    let message = compose.read(cx);
    let sinks = motion == Motion::Sinks;
    let scrim = (message.is_large() && !sinks).then(|| {
        div()
            .id("compose-scrim")
            .absolute()
            .inset_0()
            .bg(theme::scrim(theme))
            .occlude()
    });
    let panel = div()
        .id(if sinks { "compose-sinks" } else { "compose-panel" })
        .test_support()
        .role(Role::Dialog)
        .aria_label(message.name(cx))
        .absolute()
        .left(place.left())
        .top(place.top())
        .w(place.size.width)
        .h(place.size.height)
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .rounded(theme::sheet_radius())
        .shadow(theme::floating_shadow(theme))
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, _| {
                this.panel_dragged.held = event.position - place.origin;
            }),
        )
        .on_drag_move(cx.listener(Inbox::drag_panel))
        .capture_any_mouse_up(cx.listener(|this, _, window, cx| this.let_go_of_panel(window, cx)))
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| this.let_go_of_panel(window, cx)),
        )
        .child(compose.clone())
        .when(sinks, |panel| panel.child(div().absolute().inset_0().occlude()));
    let panel = if motion == Motion::Still {
        panel.into_any_element()
    } else {
        let (rise, duration) = theme::compose_panel_rise();
        let top = place.top();
        panel
            .with_animation(
                (if sinks { "sinks" } else { "rises" }, message.draft_id()),
                Animation::new(duration).with_easing(ease_out_quint()),
                move |panel, done| {
                    let shown = if sinks { 1. - done } else { done };
                    panel.opacity(shown).top(top + rise * (1. - shown))
                },
            )
            .into_any_element()
    };
    shell.children(scrim).child(panel)
}

/// The top strip of the new `message`: its name, or a tab for each open draft, then Minimise, Large or the
/// way back from it, and Close, which with several drafts stands on the tab. In the reader's place there is
/// no Large. What of it is no button and no tab drags the panel, where there is another corner.
pub(crate) fn strip(
    message: &Compose,
    window: &Window,
    cx: &mut Context<Compose>,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let large = message.is_large();
    let drags = matches!(message.stands(), Stands::Panel(_)) && !theme::one_pane(window);
    let button = |id: &'static str, icon: IconName, label: SharedString| {
        Button::new(id)
            .ghost()
            .size(theme::control_height())
            .icon(Icon::new(icon))
            .accessibility_label(label)
    };
    let by_escape = |text: SharedString, escape: bool| {
        let hint = Hint::new(text);
        if escape {
            hint.key(&Close, compose::KEY_CONTEXT)
        } else {
            hint
        }
    };
    let (icon, resize) = if large {
        (IconName::Minimize2, text!("compose.back_to_panel"))
    } else {
        (IconName::Maximize2, text!("compose.large"))
    };
    let minimise = text!("compose.minimise");
    let several = message.tabs().len() > 1;
    let strip = h_flex()
        .id("compose-strip")
        .test_support()
        .flex_none()
        .h(theme::compose_strip_height())
        .pl(if several { space.xl - space.md } else { space.xl })
        .pr(space.lg)
        .gap(space.xs)
        .bg(theme.muted)
        .rounded_t(theme::sheet_radius() - theme::hairline())
        // A press goes on in the field the message was left in, so typing does too once the panel is let go.
        .on_any_mouse_down(cx.listener(|this, _, window, cx| {
            this.focus_where_left(window, cx);
            window.prevent_default();
        }))
        .when(drags, |strip| {
            strip
                .cursor_grab()
                .on_drag(MovePanel, |_, _, _, cx| cx.new(|_| Empty))
        });
    let fold = button("compose-minimise", IconName::Minus, minimise.clone())
        .hint(by_escape(minimise, !large), cx)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(StripEvent::Fold)));
    let resize = message.floats().then(|| {
        button("compose-large", icon, resize.clone())
            .hint(by_escape(resize, large), cx)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_large(window, cx)))
    });
    let close = (!several).then(|| close_button(theme::control_height(), cx));
    let buttons = h_flex()
        .flex_none()
        .gap(space.xs)
        .occlude()
        .child(fold)
        .children(resize)
        .children(close);
    if several {
        let this = cx.weak_entity();
        let tabs = container_query(move |room, window, cx| {
            this.update(cx, |this, cx| tabs(this, room.width, window, cx))
                .unwrap_or_else(|_| div().into_any_element())
        });
        return strip.child(tabs.flex_1().min_w_0()).child(buttons);
    }
    let name = message.name(cx);
    strip
        .child(
            div()
                .id("compose-name")
                .test_support()
                .aria_label(name.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_role(TextRole::Label)
                .child(name),
        )
        .child(buttons)
}

fn close_button(size: gpui_kit::Rems, cx: &mut Context<Compose>) -> Button {
    let close = text!("compose.close");
    Button::new("compose-close")
        .ghost()
        .size(size)
        .icon(Icon::new(IconName::Close))
        .accessibility_label(close.clone())
        .hint(Hint::new(close), cx)
        .on_click(cx.listener(|this, _, window, cx| this.ask_close(window, cx)))
}

/// A tab for each open draft that has one in `room`, the one of `message` with its Close, and the others
/// behind "n more".
fn tabs(message: &Compose, room: Pixels, window: &Window, cx: &mut Context<Compose>) -> AnyElement {
    let space = cx.theme().spacing_tokens();
    let rem_size = window.rem_size();
    let widest = theme::compose_tab_max_width().to_pixels(rem_size);
    let close = theme::tab_button_size();
    let front = message.draft_id();
    let drafts: Vec<_> = message
        .tabs()
        .iter()
        .map(|draft| {
            let name = match draft.id == front {
                true => message.name(cx),
                false => draft.name.clone(),
            };
            (draft.id, name)
        })
        .collect();
    let whole: Vec<_> = drafts
        .iter()
        .map(|(id, name)| {
            let weight = match *id == front {
                true => FontWeight::SEMIBOLD,
                false => FontWeight::MEDIUM,
            };
            label_width(name.clone(), weight, window)
        })
        .collect();
    let widths: Vec<_> = drafts
        .iter()
        .zip(&whole)
        .map(|((id, _), &whole)| {
            let beside = if *id == front {
                space.xs * 2. + close.to_pixels(rem_size)
            } else {
                space.md
            };
            whole.min(widest) + space.md + beside
        })
        .collect();
    let at = drafts.iter().position(|&(id, _)| id == front).unwrap_or_default();
    let more = more_width(drafts.len(), space.xs, window);
    let (shown, others) = fit(&widths, at, room, more);
    let others: Vec<_> = others.into_iter().map(|tab| drafts[tab].clone()).collect();
    let height = theme::compose_tab_height();
    let tabs: Vec<_> = shown
        .into_iter()
        .map(|tab| {
            let (id, name) = drafts[tab].clone();
            let theme = cx.theme();
            if tab != at {
                return draft_button(("compose-tab", id), name, whole[tab] > widest, cx)
                    .role(Role::Tab)
                    .occlude()
                    .h(height)
                    .w(widths[tab])
                    .px(space.md)
                    .text_color(theme.muted_foreground)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(StripEvent::Show(id))))
                    .into_any_element();
            }
            h_flex()
                .id(("compose-tab", id))
                .test_support()
                .role(Role::Tab)
                .aria_label(name.clone())
                .aria_selected(true)
                .occlude()
                .h(height)
                .w(widths[tab])
                .min_w_0()
                .pl(space.md)
                .pr(space.xs)
                .gap(space.xs)
                .bg(theme.background)
                .rounded_t(theme.radius)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_role(TextRole::Label)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(close_button(close, cx))
                .into_any_element()
        })
        .collect();
    let this = cx.weak_entity();
    let more = (!others.is_empty()).then(|| {
        div().h(height).flex().items_center().occlude().child(more_drafts(
            "compose-more",
            others,
            move |id, _, cx| {
                this.update(cx, |_, cx| cx.emit(StripEvent::Show(id))).ok();
            },
            cx,
        ))
    });
    h_flex()
        .id("compose-tabs")
        .test_support()
        .role(Role::TabList)
        .aria_label(text!("compose.open_drafts"))
        .size_full()
        .items_end()
        .children(tabs)
        .children(more)
        .into_any_element()
}

/// A button with the `name` of a draft, which its tooltip has whole when it is `cut`.
fn draft_button(id: (&'static str, u64), name: SharedString, cut: bool, cx: &App) -> Button {
    let button = Button::new(id).ghost().accessibility_label(name.clone()).child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_role(TextRole::Label)
            .child(name.clone()),
    );
    if cut {
        button.hint(Hint::new(name), cx)
    } else {
        button
    }
}

/// "n more", over a menu of the `drafts` without room, each with its name. `show` brings one to the front.
fn more_drafts(
    id: &'static str,
    drafts: Vec<(u64, SharedString)>,
    show: impl Fn(u64, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let spoken = plural!("compose.more_drafts", drafts.len());
    more_button(id, drafts.len(), spoken, cx)
        .dropdown_menu(move |menu, _, _| {
            drafts.iter().fold(menu.scrollable(true), |menu, (id, name)| {
                let (id, name, spoken) = (*id, name.clone(), name.clone());
                let show = show.clone();
                menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .id(("more-draft", id))
                            .test_support()
                            .max_w(theme::folded_drafts_width())
                            .truncate()
                            .child(name.clone())
                    })
                    .accessibility_label(spoken)
                    .on_click(move |_, window, cx| show(id, window, cx)),
                )
            })
        })
        .into_any_element()
}

/// Cuts names of these `widths` to share `room`: a long one gets what a short one leaves.
fn share(widths: &[Pixels], room: Pixels) -> Vec<Pixels> {
    let count = u16::try_from(widths.len()).unwrap_or(u16::MAX).max(1);
    let each = (room / f32::from(count)).max(Pixels::ZERO);
    let spare = widths.iter().fold(Pixels::ZERO, |spare, &width| {
        spare + (each - width).max(Pixels::ZERO)
    });
    widths
        .iter()
        .map(|&width| width.min(each + spare).floor())
        .collect()
}

impl Inbox {
    /// Where a new message opens: as chosen in Settings, or in its panel where one pane is shown, or where
    /// something else stands in the reader's place.
    pub(crate) fn opens_at(&self, window: &Window, cx: &App) -> Stands {
        let corner = self.panel_corner(cx);
        match self.mail().read(cx).settings().compose_place {
            _ if theme::one_pane(window) => Stands::Panel(corner),
            ComposePlace::Large => Stands::Large(corner),
            ComposePlace::InReader if self.shows_mail() => Stands::Reader,
            _ => Stands::Panel(corner),
        }
    }

    /// The corner a panel opens in.
    pub(crate) fn panel_corner(&self, cx: &App) -> ComposeCorner {
        let settings = self.mail().read(cx).settings();
        match settings.compose_place {
            ComposePlace::Beside => ComposeCorner::Left,
            ComposePlace::RightCorner => ComposeCorner::Right,
            ComposePlace::Large | ComposePlace::InReader => settings.compose_corner,
        }
    }

    /// Where the panel of the message that `stands` so is drawn, under the pointer while that drags it.
    pub(crate) fn place_panel(&self, stands: Stands, window: &Window) -> Option<Bounds<Pixels>> {
        let place = stands.place(window)?;
        let origin = self.panel_dragged.origin.unwrap_or(place.origin);
        Some(Bounds::new(origin, place.size))
    }

    /// Has the panel follow the pointer, inside the window.
    fn drag_panel(&mut self, event: &DragMoveEvent<MovePanel>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.panel_place else {
            return;
        };
        let viewport = window.viewport_size();
        let within = |at: Pixels, spare: Pixels| at.min(spare).max(Pixels::ZERO);
        let to = event.event.position - self.panel_dragged.held;
        self.panel_dragged.origin = Some(point(
            within(to.x, viewport.width - place.size.width),
            within(to.y, viewport.height - place.size.height),
        ));
        cx.notify();
    }

    /// Lets go of the panel, which goes to the corner nearer to it.
    fn let_go_of_panel(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (Some(origin), Some(place)) = (self.panel_dragged.origin.take(), self.panel_place) else {
            return;
        };
        let middle = origin.x + place.size.width / 2.;
        let corner = match middle < window.viewport_size().width / 2. {
            true => ComposeCorner::Left,
            false => ComposeCorner::Right,
        };
        self.move_panel(corner, cx);
    }

    /// The corner the panel can go to: none in Large, nor where one pane is shown.
    pub(crate) fn other_corner(&self, cx: &App) -> Option<ComposeCorner> {
        let panel = self.panel(cx).filter(|_| !self.one_pane)?;
        match panel.read(cx).stands() {
            Stands::Panel(ComposeCorner::Left) => Some(ComposeCorner::Right),
            Stands::Panel(ComposeCorner::Right) => Some(ComposeCorner::Left),
            Stands::Large(_) | Stands::Reader => None,
        }
    }

    pub(crate) fn move_compose(&mut self, _: &MoveCompose, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(corner) = self.other_corner(cx) {
            self.move_panel(corner, cx);
        }
    }

    /// Takes the panel to `corner`, where it opens from now on.
    fn move_panel(&mut self, corner: ComposeCorner, cx: &mut Context<Self>) {
        if let Some(panel) = self.panel(cx).cloned() {
            panel.update(cx, |panel, _| panel.stand(Stands::Panel(corner)));
        }
        let place = match corner {
            ComposeCorner::Left => ComposePlace::Beside,
            ComposeCorner::Right => ComposePlace::RightCorner,
        };
        let saved = self.mail().clone().update(cx, |mail, cx| {
            mail.change_settings(
                |settings| {
                    settings.compose_corner = corner;
                    if matches!(
                        settings.compose_place,
                        ComposePlace::Beside | ComposePlace::RightCorner
                    ) {
                        settings.compose_place = place;
                    }
                },
                cx,
            )
        });
        if let Err(error) = saved {
            log::warn!("can't save the corner of the compose panel: {error}");
        }
        cx.notify();
    }

    /// The drafts folded away, in a strip under what stands in a column `column` wide.
    pub(crate) fn render_folded(
        &self,
        column: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !self.folded(cx) {
            return None;
        }
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (shown, others) = self.open_drafts.folded();
        let others: Vec<_> = others
            .into_iter()
            .map(|draft| (draft.id, draft.name.clone()))
            .collect();
        let whole: Vec<_> = shown
            .iter()
            .map(|draft| label_width(draft.name.clone(), FontWeight::MEDIUM, window))
            .collect();
        let gutter = theme::list_gutter();
        let around = space.md * 2. + space.xs * 2.;
        let taken = shown.iter().fold(theme::hairline() * 2., |taken, _| {
            taken + around + theme::hairline()
        }) + match others.is_empty() {
            true => Pixels::ZERO,
            false => more_width(others.len(), space.xs, window) + space.xs * 2. + theme::hairline(),
        };
        let widest = theme::folded_drafts_width()
            .to_pixels(window.rem_size())
            .min(column - gutter * 2.);
        let names = share(&whole, widest - taken);
        let segment = || h_flex().h_full().px(space.xs).border_color(theme.border);
        let segments: Vec<_> = shown
            .iter()
            .enumerate()
            .map(|(at, draft)| {
                let id = draft.id;
                let button = draft_button(
                    ("folded-draft", id),
                    draft.name.clone(),
                    names[at] < whole[at],
                    cx,
                )
                .h(theme::control_height())
                .w(names[at] + space.md * 2.)
                .px(space.md)
                .when(at == 0, |button| button.track_focus(&self.first_folded))
                .on_click(cx.listener(move |this, _, window, cx| this.show_draft(id, window, cx)));
                segment().when(at > 0, gpui_kit::Styled::border_l_1).child(button)
            })
            .collect();
        let this = cx.weak_entity();
        let more = (!others.is_empty()).then(|| {
            segment().border_l_1().child(more_drafts(
                "folded-more",
                others,
                move |id, window, cx| {
                    this.update(cx, |this, cx| this.show_draft(id, window, cx)).ok();
                },
                cx,
            ))
        });
        Some(
            h_flex().flex_none().px(gutter).pb(space.sm).child(
                h_flex()
                    .id("folded-drafts")
                    .test_support()
                    .role(Role::Group)
                    .aria_label(text!("compose.open_drafts"))
                    .track_focus(&self.folded_focus)
                    .h(theme::compose_strip_height())
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
                    .shadow(theme::floating_shadow(theme))
                    .children(segments)
                    .children(more),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use engine::{AccountId, LocalDraft, MailboxRole, MessageId, ReplyPlace, Settings};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
    use gpui_kit::{
        AnyWindowHandle, ClipboardItem, ElementId, Focusable as _, Point, ScrollDelta, Size, TestAppContext,
        WindowBounds, WindowOptions, px,
    };
    use mail_store::Store;

    use super::*;
    use crate::inbox::{COPY_KEY, ImportMail, Inbox, LocalView, OpenSettings, Place};
    use crate::keys;
    use crate::mail::{Mail, MailEvent};

    /// A page taller than any window here, whose first line can be dragged across.
    const PAGE: &str = "From: Nora <nora@example.net>\r\nSubject: Lisbon\r\nContent-Type: text/html\r\n\r\n\
        <p style=\"margin:0;font-size:20px;line-height:24px\">Hello there world</p><div style=\"height:3000px\"></div>\r\n";

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn area(width: f32, height: f32) -> Size<Pixels> {
        size(px(width), px(height))
    }

    struct Opened {
        _directory: tempfile::TempDir,
        window: AnyWindowHandle,
        inbox: Entity<Inbox>,
    }

    impl Opened {
        /// The main window, `width` by `height`, on a demo account and what `seed` adds to it.
        async fn new(
            cx: &mut TestAppContext,
            (width, height): (f32, f32),
            seed: impl FnOnce(&mut Store),
        ) -> Self {
            cx.update(|cx| {
                gpui_kit::init(cx);
                crate::init(cx);
            });
            let directory = tempfile::tempdir().unwrap();
            let profile = crate::Profile::scratch(directory.path());
            let mut store = Store::open(&profile.database, &profile.key).unwrap();
            crate::demo::seed(&mut store, 3).unwrap();
            seed(&mut store);
            drop(store);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            Self::window(cx, directory, mail, (width, height)).await
        }

        /// A main window on `mail`, whose profile is in `directory`.
        async fn window(
            cx: &mut TestAppContext,
            directory: tempfile::TempDir,
            mail: Entity<Mail>,
            (width, height): (f32, f32),
        ) -> Self {
            let bounds = Bounds::new(Point::default(), area(width, height));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..WindowOptions::default()
            };
            let opening = cx.update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| Inbox::new(mail, window, cx))
                })
            });
            let (window, inbox) = opening.await.expect("open the inbox window");
            let opened = Self {
                _directory: directory,
                window,
                inbox,
            };
            opened.settle(cx);
            opened
        }

        fn settle(&self, cx: &mut TestAppContext) {
            for _ in 0..4 {
                cx.run_until_parked();
                self.act(cx, Window::render_frame);
            }
        }

        fn act<R>(&self, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
            let done = cx
                .update_window(self.window, |_, window, cx| act(window, cx))
                .unwrap();
            cx.run_until_parked();
            done
        }

        fn press(&self, cx: &mut TestAppContext, keys: &[&str]) {
            for key in keys {
                self.act(cx, |window, cx| window.press(key, cx));
            }
        }

        fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
            self.act(cx, |window, cx| window.click(id, cx));
        }

        fn write(&self, cx: &mut TestAppContext, text: &str) {
            self.act(cx, |window, cx| window.input(text, cx));
        }

        fn draft(&self, cx: &mut TestAppContext) -> Option<LocalDraft> {
            cx.update(|cx| Some(self.inbox.read(cx).compose()?.read(cx).draft(cx)))
        }

        fn text(&self, cx: &mut TestAppContext) -> Option<String> {
            self.draft(cx).map(|draft| draft.text.as_str().to_owned())
        }

        fn shown(&self, cx: &mut TestAppContext) -> Option<MessageId> {
            cx.update(|cx| {
                let inbox = self.inbox.read(cx);
                inbox.reader().read(cx).shown().map(|(_, message)| message)
            })
        }

        fn bounds(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> Option<Bounds<Pixels>> {
            self.act(cx, |window, cx| {
                window.render_frame(cx);
                window.try_find(id).map(|found| found.bounds())
            })
        }

        fn is_open(&self, cx: &mut TestAppContext) -> bool {
            self.bounds(cx, "compose-panel").is_some()
        }

        /// How far the panel stands from the left and the top of the window, and its width.
        fn stands(&self, cx: &mut TestAppContext) -> Option<[f32; 3]> {
            self.settle(cx);
            let place = self.bounds(cx, "compose-panel")?;
            Some([place.left(), place.top(), place.size.width].map(f32::from))
        }

        fn settings(&self, cx: &mut TestAppContext) -> Settings {
            cx.update(|cx| self.inbox.read(cx).mail().read(cx).store().settings().unwrap())
        }

        fn set(&self, cx: &mut TestAppContext, change: impl FnOnce(&mut Settings)) {
            cx.update(|cx| {
                let mail = self.inbox.read(cx).mail().clone();
                mail.update(cx, |mail, cx| mail.change_settings(change, cx))
                    .unwrap();
            });
        }

        /// Presses `C`, outside the message being written, and writes `subject` and `text` where they say
        /// something. The draft's id.
        fn compose(&self, cx: &mut TestAppContext, subject: &str, text: &str) -> u64 {
            if self.focus(cx) == "panel" {
                self.press(cx, &["f6"]);
            }
            self.press(cx, &["c"]);
            for (field, typed) in [("compose-subject", subject), ("compose-body", text)] {
                if !typed.is_empty() {
                    self.click(cx, field);
                    self.write(cx, typed);
                }
            }
            self.settle(cx);
            self.draft(cx).expect("a new message is open").id
        }

        /// The drafts open, in the order of their tabs.
        fn open(&self, cx: &mut TestAppContext) -> Vec<u64> {
            let ids = |drafts: &[OpenDraft]| drafts.iter().map(|draft| draft.id).collect();
            cx.update(|cx| ids(self.inbox.read(cx).open_drafts.all()))
        }

        /// The draft in front, if the panel is open.
        fn front(&self, cx: &mut TestAppContext) -> Option<u64> {
            self.draft(cx).map(|draft| draft.id)
        }

        /// Those of `drafts` with a tab, or a button in the folded strip, called `kind`.
        fn seen(&self, cx: &mut TestAppContext, kind: &'static str, drafts: &[u64]) -> Vec<u64> {
            let seen = |&&id: &&u64| self.bounds(cx, (kind, id)).is_some();
            drafts.iter().filter(seen).copied().collect()
        }

        fn kept(&self, cx: &mut TestAppContext, id: u64) -> Option<String> {
            let draft = cx.update(|cx| self.inbox.read(cx).mail().read(cx).store().draft(id).unwrap());
            draft.map(|draft| draft.text.as_str().to_owned())
        }

        /// Opens the first draft listed in Drafts.
        fn open_from_drafts(&self, cx: &mut TestAppContext) {
            self.act(cx, |window, cx| {
                self.inbox.update(cx, |inbox, cx| {
                    let store = inbox.mail().read(cx).store();
                    let mailboxes = store.mailboxes(AccountId(1)).unwrap();
                    let mut drafts = mailboxes
                        .iter()
                        .filter(|(_, mailbox)| mailbox.role == Some(MailboxRole::Drafts));
                    let drafts = drafts.next().expect("the account has Drafts").0;
                    inbox.select(Place::Mailbox(drafts), window, cx);
                    inbox.focus_main(window, cx);
                });
            });
            self.settle(cx);
            self.press(cx, &["down", "enter"]);
        }

        /// Which pane has the focus.
        fn focus(&self, cx: &mut TestAppContext) -> &'static str {
            self.act(cx, |window, cx| {
                let inbox = self.inbox.read(cx);
                let panel = inbox.compose().map(|open| open.focus_handle(cx));
                let reader = inbox.reader().focus_handle(cx);
                if panel.is_some_and(|panel| panel.contains_focused(window, cx)) {
                    "panel"
                } else if reader.contains_focused(window, cx) {
                    "reader"
                } else if inbox.folded_focus.contains_focused(window, cx) {
                    "strip"
                } else {
                    "list"
                }
            })
        }
    }

    const PASTE_KEY: &str = keys::command!("v");

    const SIZES: [(f32, f32); 3] = [(1280., 800.), (1000., 700.), (900., 700.)];

    #[gpui_kit::test]
    async fn the_message_beside_the_panel_scrolls_copies_and_changes_while_the_draft_stays(
        cx: &mut TestAppContext,
    ) {
        let opened = Opened::new(cx, SIZES[0], |store| {
            crate::demo::deliver(store, PAGE.as_bytes()).unwrap().unwrap();
        })
        .await;
        let message = opened.shown(cx).expect("the newest message is shown");
        opened.press(cx, &["c"]);
        opened.click(cx, "compose-body");
        opened.write(cx, "Hello Nora");
        opened.settle(cx);
        let page =
            |cx: &mut TestAppContext| opened.act(cx, |window, _| window.find(("page", message.0)).bounds());
        let before = page(cx);
        opened.act(cx, |window, cx| {
            window.drag(before.origin + at(1., 12.), before.origin + at(300., 12.), cx);
        });
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("before".into())));
        opened.press(cx, &[COPY_KEY]);
        let copied = cx
            .update(|cx| cx.read_from_clipboard())
            .and_then(|item| item.text());
        opened.act(cx, |window, cx| {
            let down = ScrollDelta::Pixels(at(0., -200.));
            window.scroll(("message-body", message.0), down, cx);
        });
        let scrolled = f32::from((before.top() - page(cx).top()).round());
        opened.press(cx, &["f6", "f6", "j"]);
        assert_eq!((copied.as_deref(), scrolled), (Some("Hello there world"), 200.));
        assert_ne!(
            opened.shown(cx),
            Some(message),
            "J in the list opens the next message"
        );
        assert_eq!(
            (opened.is_open(cx), opened.text(cx).as_deref()),
            (true, Some("Hello Nora"))
        );
    }

    #[gpui_kit::test]
    async fn c_and_the_compose_button_open_it_in_to_and_tab_stays_in_it(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        for by_key in [true, false] {
            match by_key {
                true => opened.press(cx, &["c"]),
                false => opened.click(cx, "sidebar-compose"),
            }
            opened.write(cx, "ada@example.org");
            let to = opened.draft(cx).expect("a new message is open").to;
            let to: Vec<_> = to.iter().map(|address| address.email.as_str()).collect();
            assert_eq!(
                (opened.is_open(cx), to),
                (true, vec!["ada@example.org"]),
                "by key: {by_key}"
            );
            for (key, times) in [("tab", 24), ("shift-tab", 24)] {
                for step in 0..times {
                    opened.press(cx, &[key]);
                    assert_eq!(opened.focus(cx), "panel", "{key} {step}");
                }
            }
            opened.click(cx, "compose-close");
        }
    }

    /// A window of `size` whose newest message is a page.
    async fn with_page(cx: &mut TestAppContext, size: (f32, f32)) -> Opened {
        Opened::new(cx, size, |store| {
            crate::demo::deliver(store, PAGE.as_bytes()).unwrap().unwrap();
        })
        .await
    }

    /// [`with_page`] with a reply open under it.
    async fn replying(cx: &mut TestAppContext, size: (f32, f32)) -> Opened {
        let opened = with_page(cx, size).await;
        opened.press(cx, &["enter", "r"]);
        opened.settle(cx);
        assert!(
            opened.bounds(cx, "compose-original").is_some(),
            "under its message"
        );
        opened
    }

    /// Takes the focus to the list, whose keys act on it then.
    fn to_list(opened: &Opened, cx: &mut TestAppContext) {
        opened.act(cx, |window, cx| {
            opened.inbox.update(cx, |inbox, cx| inbox.focus_main(window, cx));
        });
    }

    #[gpui_kit::test]
    async fn a_reply_popped_out_keeps_its_text_caret_and_undo(cx: &mut TestAppContext) {
        let opened = replying(cx, SIZES[0]).await;
        opened.write(cx, "Hello world");
        opened.press(cx, &["left"; 5]);
        let id = opened.front(cx);
        opened.click(cx, "compose-pop-out");
        opened.settle(cx);
        assert_eq!(
            (opened.is_open(cx), opened.bounds(cx, "compose-original")),
            (true, None)
        );
        assert_eq!(opened.focus(cx), "panel");
        let text = opened.bounds(cx, "compose-body").expect("the text");
        assert!(text.size.height >= px(80.), "the quote leaves it room: {text:?}");
        opened.write(cx, "big ");
        let typed = opened.text(cx);
        opened.press(cx, &[keys::UNDO]);
        assert_eq!(
            (opened.front(cx), typed.as_deref(), opened.text(cx).as_deref()),
            (id, Some("Hello big world"), Some("Hello world"))
        );
    }

    #[gpui_kit::test]
    async fn another_message_takes_the_reply_to_the_folded_strip_where_it_stays(cx: &mut TestAppContext) {
        for typed in ["Later", ""] {
            let opened = replying(cx, SIZES[0]).await;
            opened.write(cx, typed);
            let id = opened.front(cx).expect("a reply is open");
            let original = opened.shown(cx);
            let quoted = opened.draft(cx).map(|draft| draft.quoted);
            to_list(&opened, cx);
            opened.press(cx, &["j"]);
            opened.settle(cx);
            assert_ne!(opened.shown(cx), original);
            assert_eq!(
                (opened.front(cx), opened.seen(cx, "folded-draft", &[id])),
                (None, vec![id]),
                "{typed:?}"
            );
            opened.press(cx, &["k"]);
            opened.settle(cx);
            assert_eq!(
                (opened.shown(cx), opened.front(cx), opened.open(cx)),
                (original, None, vec![id]),
                "back at its message, {typed:?}"
            );
            opened.click(cx, ("folded-draft", id));
            opened.settle(cx);
            assert_eq!(
                (opened.is_open(cx), opened.text(cx).as_deref()),
                (true, Some(typed))
            );
            assert_eq!(opened.draft(cx).map(|draft| draft.quoted), quoted);
        }
    }

    #[gpui_kit::test]
    async fn reply_opens_the_unfinished_answer_wherever_it_is(cx: &mut TestAppContext) {
        let opened = replying(cx, SIZES[0]).await;
        opened.write(cx, "Soon");
        let id = opened.front(cx).expect("a reply is open");
        let reply = |cx: &mut TestAppContext| {
            to_list(&opened, cx);
            opened.press(cx, &["r"]);
            opened.settle(cx);
            (opened.front(cx), opened.text(cx), opened.open(cx))
        };
        let soon = Some("Soon".to_owned());
        assert_eq!(reply(cx), (Some(id), soon.clone(), vec![]), "under its message");
        opened.click(cx, "compose-pop-out");
        assert_eq!(reply(cx), (Some(id), soon.clone(), vec![id]), "in the panel");
        opened.click(cx, "compose-minimise");
        opened.settle(cx);
        assert_eq!(opened.front(cx), None);
        assert_eq!(reply(cx), (Some(id), soon.clone(), vec![id]), "folded");
        let new = opened.compose(cx, "Lunch", "");
        assert_eq!(reply(cx), (Some(id), soon, vec![id, new]), "behind another tab");
    }

    #[gpui_kit::test]
    async fn the_quote_is_left_out_only_under_its_message_and_always_in_the_draft(cx: &mut TestAppContext) {
        let opened = replying(cx, SIZES[0]).await;
        let under = (
            opened.bounds(cx, "compose-quote").is_some(),
            opened.draft(cx).map(|draft| draft.quoted),
        );
        opened.click(cx, "compose-pop-out");
        opened.settle(cx);
        let popped = (
            opened.bounds(cx, "compose-quote").is_some(),
            opened.draft(cx).map(|draft| draft.quoted),
        );
        assert!(under.1.as_ref().is_some_and(|quoted| !quoted.is_empty()));
        assert_eq!((under.0, popped.0, popped.1), (false, true, under.1));
    }

    #[gpui_kit::test]
    async fn with_replies_in_the_panel_they_open_there_at_once(cx: &mut TestAppContext) {
        let opened = with_page(cx, SIZES[0]).await;
        opened.set(cx, |settings| settings.reply_place = ReplyPlace::Panel);
        opened.press(cx, &["r"]);
        opened.settle(cx);
        let answers = opened.draft(cx).and_then(|draft| draft.answers);
        assert!(answers.is_some());
        assert_eq!(
            (opened.is_open(cx), opened.bounds(cx, "compose-original")),
            (true, None)
        );
    }

    #[gpui_kit::test]
    async fn a_window_700_px_high_keeps_200_px_of_the_message_over_the_reply(cx: &mut TestAppContext) {
        for size in [SIZES[1], SIZES[2], (1000., 600.)] {
            let opened = replying(cx, size).await;
            let message = opened.bounds(cx, "compose-original").expect("the message");
            assert!(message.size.height >= px(200.), "{size:?}: {message:?}");
            let reply = px(size.1) - message.bottom();
            assert!(reply >= px(300.), "{size:?}: {reply:?}");
        }
        let opened = replying(cx, (1000., 450.)).await;
        let send = opened.bounds(cx, "compose-send").expect("Send");
        assert!(send.bottom() <= px(450.), "in the window: {send:?}");
    }

    #[gpui_kit::test]
    async fn an_original_removed_under_the_writer_moves_the_reply_to_the_panel(cx: &mut TestAppContext) {
        let opened = replying(cx, SIZES[0]).await;
        opened.write(cx, "Hello ");
        let original = opened.shown(cx).expect("the original");
        opened.act(cx, |_, cx| {
            let mail = opened.inbox.read(cx).mail().clone();
            mail.update(cx, |mail, cx| {
                mail.store_mut().remove_message(original).unwrap();
                cx.emit(MailEvent::Changed);
            });
        });
        opened.settle(cx);
        assert_ne!(opened.shown(cx), Some(original));
        opened.write(cx, "Nora");
        assert_eq!(
            (opened.is_open(cx), opened.focus(cx), opened.text(cx).as_deref()),
            (true, "panel", Some("Hello Nora"))
        );
    }

    #[gpui_kit::test]
    async fn f6_goes_to_the_list_the_reader_and_back(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        opened.click(cx, "compose-subject");
        let mut focus = vec![opened.focus(cx)];
        for _ in 0..3 {
            opened.press(cx, &["f6"]);
            focus.push(opened.focus(cx));
        }
        opened.write(cx, "Lisbon");
        let subject = opened.draft(cx).map(|draft| draft.subject);
        assert_eq!(
            (focus, subject.as_deref()),
            (vec!["panel", "list", "reader", "panel"], Some("Lisbon")),
            "back in the field it left"
        );
    }

    #[gpui_kit::test]
    async fn f6_goes_to_the_folded_drafts_beside_an_answer_and_the_tab_editor(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |store| {
            crate::demo::deliver(store, PAGE.as_bytes()).unwrap().unwrap();
        })
        .await;
        opened.compose(cx, "Lunch", "At noon");
        let round = |cx: &mut TestAppContext| {
            [(); 4].map(|()| {
                opened.press(cx, &["f6"]);
                opened.focus(cx)
            })
        };
        opened.press(cx, &["escape", "r"]);
        opened.settle(cx);
        let answers = opened.draft(cx).and_then(|draft| draft.answers);
        assert!(answers.is_some(), "an answer is open over the folded draft");
        assert_eq!(opened.focus(cx), "panel", "in the answer");
        assert_eq!(round(cx), ["strip", "list", "reader", "panel"]);
        opened.act(cx, |window, cx| {
            window.dispatch_action(Box::new(crate::inbox_tabs::EditTabs), cx);
        });
        opened.settle(cx);
        assert_eq!(
            round(cx),
            ["strip", "list", "strip", "list"],
            "it hides the answer"
        );
    }

    #[gpui_kit::test]
    async fn the_lists_keys_are_letters_in_its_fields(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let message = opened.shown(cx);
        opened.press(cx, &["c"]);
        for field in ["compose-subject", "compose-body"] {
            opened.click(cx, field);
            opened.press(cx, &["j", "k", "e"]);
        }
        let draft = opened.draft(cx).expect("still open");
        assert_eq!((draft.subject.as_str(), draft.text.as_str()), ("jke", "jke"));
        assert_eq!(opened.shown(cx), message);
    }

    #[gpui_kit::test]
    async fn esc_and_close_keep_typing_of_the_last_second(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        for by_escape in [false, true] {
            opened.press(cx, &["c"]);
            opened.click(cx, "compose-body");
            opened.write(cx, "See you at nine");
            cx.executor().advance_clock(Duration::from_millis(900));
            let written = opened.draft(cx).expect("open");
            match by_escape {
                true => opened.press(cx, &["escape"]),
                false => opened.click(cx, "compose-close"),
            }
            assert!(!opened.is_open(cx), "by Esc: {by_escape}");
            let kept = cx.update(|cx| {
                let mail = opened.inbox.read(cx).mail().read(cx);
                mail.store().draft(written.id).unwrap()
            });
            assert_eq!(kept.map(|draft| draft.text), Some("See you at nine".into()));
        }
    }

    #[gpui_kit::test]
    async fn large_and_back_keep_the_text_the_caret_the_scroll_position_and_undo(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        opened.click(cx, "compose-body");
        let line = "A line of the message long enough to wrap in the panel and to wrap elsewhere in Large. ";
        let text = [line, line, line, "\n"].concat().repeat(20);
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())));
        opened.press(cx, &[PASTE_KEY]);
        opened.write(cx, "The end.");
        opened.settle(cx);
        let body = cx.update(|cx| {
            opened
                .inbox
                .read(cx)
                .compose()
                .expect("open")
                .read(cx)
                .body()
                .clone()
        });
        let stands = |cx: &mut TestAppContext| {
            opened.settle(cx);
            cx.update(|cx| {
                let body = body.read(cx);
                (body.value(), body.selected_range(), body.scroll_offset())
            })
        };
        // The caret in view at the end, then scrolled out of it.
        for scroll in [0., 400.] {
            opened.act(cx, |window, cx| {
                window.scroll("compose-body", ScrollDelta::Pixels(at(0., scroll)), cx);
            });
            let before = stands(cx);
            assert!(before.2.y < Pixels::ZERO, "scrolled: {:?}", before.2);
            opened.click(cx, "compose-large");
            let large = stands(cx);
            assert_eq!((&large.0, &large.1), (&before.0, &before.1));
            let place = opened.bounds(cx, "compose-panel").expect("open");
            assert_eq!(place.size, area(880., 700.));
            opened.press(cx, &["escape"]);
            assert_eq!(stands(cx), before);
            let place = opened
                .bounds(cx, "compose-panel")
                .expect("Esc goes back to the panel");
            assert_eq!(place.size, area(600., 472.));
        }
        // Undo takes back a word at a time, whatever was done to the panel since.
        for left in ["The ", ""] {
            opened.press(cx, &[keys::UNDO]);
            assert_eq!(opened.text(cx), Some(format!("{text}{left}")));
        }
    }

    #[gpui_kit::test]
    async fn going_to_a_mailbox_takes_large_back_to_the_panel(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        opened.click(cx, "compose-body");
        opened.write(cx, "Hello Nora");
        opened.click(cx, "compose-large");
        opened.act(cx, |window, cx| {
            opened.inbox.update(cx, |inbox, cx| {
                inbox.show_local(Some(LocalView::Snoozed), window, cx);
            });
        });
        let place = opened.bounds(cx, "compose-panel").expect("open");
        assert_eq!(
            (place.size, opened.focus(cx), opened.text(cx).as_deref()),
            (area(600., 472.), "list", Some("Hello Nora"))
        );
    }

    #[gpui_kit::test]
    async fn importing_mail_takes_large_back_to_the_panel(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        opened.click(cx, "compose-subject");
        opened.write(cx, "Lisbon");
        opened.click(cx, "compose-large");
        opened.act(cx, |window, cx| {
            window.dispatch_action(Box::new(ImportMail), cx);
        });
        assert!(opened.bounds(cx, "import-dialog").is_some());
        opened.press(cx, &["escape"]);
        opened.settle(cx);
        assert!(opened.act(cx, |window, cx| !window.has_active_dialog(cx)));
        let place = opened.bounds(cx, "compose-panel").expect("open");
        let subject = opened.draft(cx).map(|draft| draft.subject);
        assert_eq!(
            (place.size, opened.focus(cx), subject.as_deref()),
            (area(600., 472.), "list", Some("Lisbon")),
            "the list has the focus only while nothing covers it"
        );
    }

    #[gpui_kit::test]
    async fn an_awaited_inbox_arrives_without_taking_the_focus_from_what_is_written(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        opened.click(cx, "compose-body");
        opened.write(cx, "Hello Nora");
        opened.click(cx, "compose-large");
        let inbox = opened.act(cx, |window, cx| {
            opened.inbox.update(cx, |inbox, cx| {
                inbox.show_inbox_of(AccountId(2), window, cx);
                inbox.mail().clone().update(cx, |mail, cx| {
                    let account = crate::demo::seed(mail.store_mut(), 3).unwrap();
                    assert_eq!(account, AccountId(2), "the account awaited");
                    mail.reload(cx);
                    let mailboxes = mail.store().mailboxes(account).unwrap();
                    let mut inboxes = mailboxes
                        .iter()
                        .filter(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox));
                    inboxes.next().map(|&(id, _)| id)
                })
            })
        });
        opened.press(cx, &["e"]);
        let listed = cx.update(|cx| opened.inbox.read(cx).current_mailbox());
        let place = opened.bounds(cx, "compose-panel").expect("open");
        assert!(inbox.is_some());
        assert_eq!(
            (listed, place.size, opened.text(cx).as_deref()),
            (inbox, area(880., 700.), Some("Hello Norae"))
        );
    }

    #[gpui_kit::test]
    async fn it_stands_inside_every_window_and_follows_one_made_smaller(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        let stands = |cx: &mut TestAppContext, (width, height): (f32, f32)| {
            cx.simulate_window_resize(opened.window, area(width, height));
            let place = opened.bounds(cx, "compose-panel").expect("open");
            let sides = [
                place.left(),
                place.top(),
                px(width) - place.right(),
                px(height) - place.bottom(),
            ];
            (
                sides.map(f32::from),
                f32::from(place.size.width),
                f32::from(place.size.height),
            )
        };
        let panels = [SIZES[0], SIZES[1], SIZES[2], (500., 400.)].map(|size| stands(cx, size));
        assert_eq!(
            panels,
            [
                ([16., 320., 664., 8.], 600., 472.),
                ([16., 220., 384., 8.], 600., 472.),
                ([324., 244., 16., 16.], 560., 440.),
                ([16., 16., 16., 16.], 468., 368.),
            ]
        );
        opened.click(cx, "compose-large");
        let larges = SIZES.map(|size| stands(cx, size));
        assert_eq!(
            larges,
            [
                ([200., 50., 200., 50.], 880., 700.),
                ([60., 16., 60., 16.], 880., 668.),
                ([16., 16., 16., 16.], 868., 668.),
            ]
        );
    }

    #[gpui_kit::test]
    async fn it_stays_and_works_over_settings_the_account_page_and_an_approval_card(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        opened.click(cx, "compose-body");
        let write_on = |cx: &mut TestAppContext, over: &'static str, word: &str| {
            opened.settle(cx);
            assert!(opened.bounds(cx, over).is_some(), "{over} is on the sheet");
            opened.click(cx, "compose-body");
            opened.write(cx, word);
        };
        opened.click(cx, "compose-large");
        opened.act(cx, |window, cx| {
            window.dispatch_action(Box::new(OpenSettings), cx);
        });
        let place = opened.bounds(cx, "compose-panel").expect("open");
        assert_eq!(place.size, area(600., 472.), "Large would hide Settings");
        write_on(cx, "settings-title", "one ");
        opened.act(cx, |window, cx| {
            window.dispatch_action(Box::new(crate::inbox::AddAccount), cx);
        });
        write_on(cx, "account-page", "two ");
        opened.act(cx, |window, cx| {
            opened.inbox.update(cx, |inbox, cx| inbox.edit_tabs(window, cx));
        });
        write_on(cx, "tab-editor", "three ");
        let send = opened.act(cx, |window, cx| {
            opened.inbox.update(cx, |inbox, cx| {
                inbox.focus_main(window, cx);
                inbox.mail().clone().update(cx, |mail, cx| {
                    let long = "<p>A line of the agent's text.</p>".repeat(200);
                    let send = crate::agents::ask_for_demo_send_quoting(mail.store_mut(), &long).unwrap();
                    mail.check_agents(cx);
                    send
                })
            })
        });
        opened.press(cx, &["escape", "escape"]);
        write_on(cx, "approve-agent-send", "four");
        assert_eq!(opened.text(cx).as_deref(), Some("one two three four"));

        // At 1000 px the panel lies over part of the card, whose email must be seen whole.
        let approvable = |cx: &mut TestAppContext| {
            opened.settle(cx);
            opened.act(cx, |window, _| {
                window.find("approve-agent-send").disabled() != Some(true)
            })
        };
        let read = |cx: &mut TestAppContext| {
            // The email first, then the card around it.
            for _ in 0..2 {
                opened.act(cx, |window, cx| {
                    let to_the_end = ScrollDelta::Pixels(at(0., -99999.));
                    window.scroll(("message-body", send), to_the_end, cx);
                });
                opened.settle(cx);
            }
            approvable(cx)
        };
        let beside = (approvable(cx), read(cx));
        cx.simulate_window_resize(opened.window, area(SIZES[1].0, SIZES[1].1));
        let under = read(cx);
        opened.click(cx, "compose-close");
        let closed = (approvable(cx), read(cx));
        assert_eq!(
            (beside, under, closed),
            ((false, true), false, (false, true)),
            "what was scrolled past under the panel wasn't seen"
        );
    }

    #[gpui_kit::test]
    async fn send_closes_it_with_one_toast_whose_undo_opens_the_same_draft_in_it(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        opened.write(cx, "ada@example.org");
        opened.click(cx, "compose-subject");
        opened.write(cx, "Lunch on Friday");
        opened.click(cx, "compose-body");
        opened.write(cx, "At noon?");
        let written = opened.draft(cx).expect("open");
        opened.press(cx, &[keys::SEND]);
        opened.settle(cx);
        let toasts = opened.act(cx, |window, cx| window.notifications(cx).len());
        assert_eq!((opened.is_open(cx), toasts), (false, 1));
        cx.executor().advance_clock(Duration::from_millis(500));
        opened.click(cx, "undo");
        let back = opened.draft(cx).expect("Undo opens the draft");
        assert_eq!(
            (opened.is_open(cx), back.id, back.subject, back.text),
            (true, written.id, written.subject, written.text)
        );
    }

    #[gpui_kit::test]
    async fn it_rises_under_the_pointer_and_is_just_there_after_a_key_or_with_reduced_motion(
        cx: &mut TestAppContext,
    ) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let risen = |cx: &mut TestAppContext, open: &dyn Fn(&mut TestAppContext)| {
            open(cx);
            let first = opened.bounds(cx, "compose-panel").expect("open").top();
            cx.executor().advance_clock(Duration::from_millis(200));
            let last = opened.bounds(cx, "compose-panel").expect("open").top();
            opened.press(cx, &["escape"]);
            (first > last, f32::from(last))
        };
        let by_pointer = |cx: &mut TestAppContext| opened.click(cx, "sidebar-compose");
        let pointer = risen(cx, &by_pointer);
        let key = risen(cx, &|cx| opened.press(cx, &["c"]));
        cx.update(|cx| cx.set_reduce_motion(true));
        let reduced = risen(cx, &by_pointer);
        assert_eq!(
            [pointer, key, reduced],
            [(true, 320.), (false, 320.), (false, 320.)]
        );
    }

    #[gpui_kit::test]
    async fn c_with_a_draft_open_adds_a_tab_and_goes_to_an_untouched_new_message(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let first = opened.compose(cx, "Lisbon", "");
        let second = opened.compose(cx, "", "");
        assert_eq!(
            opened.seen(cx, "compose-tab", &[first, second]),
            [first, second],
            "a tab for each"
        );
        for leave in ["f6", "escape"] {
            opened.press(cx, &[leave, "c"]);
            assert_eq!(
                (opened.front(cx), opened.open(cx)),
                (Some(second), vec![first, second]),
                "after {leave}"
            );
        }
        assert_eq!(opened.kept(cx, second), None, "nothing of it is kept");
        opened.write(cx, "ada@example.org");
        let to = opened.draft(cx).expect("open").to;
        assert_eq!(to.len(), 1, "back in its To");
    }

    #[gpui_kit::test]
    async fn a_draft_already_in_the_strip_is_gone_to_from_drafts_and_by_undo(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let first = opened.compose(cx, "Lisbon", "See you there");
        let second = opened.compose(cx, "", "");
        for panel_open in [true, false] {
            if !panel_open {
                opened.press(cx, &["escape"]);
            }
            opened.open_from_drafts(cx);
            assert_eq!(
                (opened.front(cx), opened.open(cx), opened.focus(cx)),
                (Some(first), vec![first, second], "panel"),
                "from Drafts, over the panel: {panel_open}"
            );
        }
        opened.click(cx, ("compose-tab", second));
        opened.write(cx, "ada@example.org");
        opened.click(cx, "compose-subject");
        opened.write(cx, "Lunch");
        opened.click(cx, "compose-body");
        opened.write(cx, "At noon?");
        opened.press(cx, &[keys::SEND]);
        opened.settle(cx);
        assert_eq!((opened.front(cx), opened.open(cx)), (None, vec![first]));
        cx.executor().advance_clock(Duration::from_millis(500));
        let undo = opened.bounds(cx, "undo").expect("a toast offers it");
        let strip = opened.bounds(cx, "folded-drafts").expect("folded");
        assert!(undo.bottom() < strip.top(), "{undo:?} over {strip:?}");
        opened.act(cx, |window, cx| {
            window.dispatch_action(Box::new(crate::inbox::UndoLast), cx);
        });
        assert_eq!(
            (opened.front(cx), opened.open(cx), opened.text(cx).as_deref()),
            (Some(second), vec![first, second], Some("At noon?")),
            "taken back beside the other"
        );
    }

    #[gpui_kit::test]
    async fn switching_drafts_loses_no_typing_and_keeps_one_editor_with_its_caret_at_the_end(
        cx: &mut TestAppContext,
    ) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let editor = |cx: &mut TestAppContext| {
            cx.update(|cx| opened.inbox.read(cx).compose().expect("open").downgrade())
        };
        let long = "A line of a long message.\n".repeat(60);
        let first = opened.compose(cx, "Lisbon", "");
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(long.clone())));
        opened.click(cx, "compose-body");
        opened.press(cx, &[PASTE_KEY]);
        opened.write(cx, "The end");
        let before = editor(cx);
        let second = opened.compose(cx, "Lunch", "At noon");
        assert!(before.upgrade().is_none(), "the editor of the first is gone");
        opened.click(cx, "compose-large");

        opened.click(cx, ("compose-tab", first));
        opened.settle(cx);
        let place = opened.bounds(cx, "compose-panel").expect("open");
        assert_eq!(place.size, area(880., 700.), "Large stays so");
        let scrolled = cx.update(|cx| {
            let open = opened.inbox.read(cx).compose().expect("open").read(cx);
            open.body().read(cx).scroll_offset().y
        });
        assert!(scrolled < Pixels::ZERO, "the caret is in view");
        opened.write(cx, ".");
        opened.click(cx, ("compose-tab", second));
        opened.write(cx, "?");
        assert_eq!(opened.text(cx).as_deref(), Some("At noon?"));
        assert_eq!(opened.kept(cx, first), Some(format!("{long}The end.")));
        assert_eq!(opened.open(cx), [first, second]);
    }

    #[gpui_kit::test]
    async fn switching_folding_and_closing_keep_the_draft_off_the_ui_thread(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        for subject in ["Lisbon", "Lunch", "Tickets"] {
            opened.compose(cx, subject, subject);
        }
        for leave in ["ctrl-tab", "close", "escape"] {
            opened.write(cx, " later");
            let (left, typed) = (opened.front(cx).expect("open"), opened.text(cx));
            cx.update_window(opened.window, |_, window, cx| match leave {
                "close" => window.click("compose-close", cx),
                key => window.press(key, cx),
            })
            .unwrap();
            // Nothing off the UI thread has run yet.
            assert_eq!(opened.front(cx), Some(left), "{leave}: open until it is kept");
            assert_ne!(opened.kept(cx, left), typed, "{leave}");
            cx.run_until_parked();
            assert_ne!(opened.front(cx), Some(left), "{leave}");
            assert_eq!(opened.kept(cx, left), typed, "{leave}");
        }
    }

    #[gpui_kit::test]
    async fn closing_a_tab_reads_its_neighbour_off_the_ui_thread(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.compose(cx, "Lisbon", "At noon");
        let second = opened.compose(cx, "Lunch", "At one");
        // Read back from the store, the one in front has nothing to keep and closes at once.
        opened.press(cx, &["ctrl-tab"]);
        cx.update_window(opened.window, |_, window, cx| {
            window.click("compose-close", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(opened.front(cx), None, "not read yet");
        let strip = cx.update(|cx| opened.inbox.read(cx).folded(cx));
        assert!(
            !strip,
            "the panel's place is held, the drafts don't fold meanwhile"
        );
        cx.run_until_parked();
        assert_eq!(opened.open(cx), [second]);
        assert_eq!((opened.front(cx), opened.focus(cx)), (Some(second), "panel"));
        let rises = cx.update(|cx| opened.inbox.read(cx).panel_rises);
        assert!(!rises, "the panel was there already");
    }

    #[gpui_kit::test]
    async fn what_is_opened_while_the_neighbour_is_read_stays_in_front(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let first = opened.compose(cx, "Lisbon", "At noon");
        let second = opened.compose(cx, "Lunch", "At one");
        opened.press(cx, &["ctrl-tab"]);
        cx.update_window(opened.window, |_, window, cx| window.click("compose-close", cx))
            .unwrap();
        cx.update_window(opened.window, |_, window, cx| {
            window.render_frame(cx);
            window.press("c", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let front = opened.front(cx).expect("a new message is open");
        assert!(
            ![first, second].contains(&front),
            "the neighbour isn't put over it"
        );
        assert_eq!(opened.open(cx), [second, front]);
    }

    #[gpui_kit::test]
    async fn typing_while_the_draft_is_kept_for_a_switch_is_kept_too(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let first = opened.compose(cx, "Lisbon", "At noon");
        let second = opened.compose(cx, "Lunch", "At one");
        cx.update_window(opened.window, |_, window, cx| window.press("ctrl-tab", cx))
            .unwrap();
        cx.update_window(opened.window, |_, window, cx| window.input(" sharp", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(opened.front(cx), Some(first));
        assert_eq!(opened.kept(cx, second).as_deref(), Some("At one sharp"));
    }

    #[gpui_kit::test]
    async fn ctrl_tab_goes_through_the_drafts_and_closing_one_goes_to_its_neighbour(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let drafts = ["Lisbon", "Lunch", "Tickets"].map(|subject| opened.compose(cx, subject, subject));
        let [first, second, third] = drafts;
        opened.click(cx, "compose-body");
        let mut fronts = Vec::new();
        for key in [
            "ctrl-tab",
            "ctrl-tab",
            "ctrl-shift-tab",
            "ctrl-shift-tab",
            "ctrl-shift-tab",
        ] {
            opened.press(cx, &[key]);
            fronts.push(opened.front(cx).expect("open"));
        }
        assert_eq!(fronts, [first, second, first, third, second]);
        for (beside, left) in [(Some(third), vec![first, third]), (Some(first), vec![first])] {
            opened.click(cx, "compose-close");
            assert_eq!(
                (opened.front(cx), opened.open(cx), opened.focus(cx)),
                (beside, left, "panel")
            );
        }
        opened.press(cx, &["ctrl-tab"]);
        assert_eq!(opened.front(cx), Some(first), "alone, it stays");
        opened.click(cx, "compose-close");
        assert_eq!((opened.is_open(cx), opened.focus(cx)), (false, "list"));
        assert_eq!(opened.bounds(cx, "folded-drafts"), None);
        let kept = drafts.map(|id| opened.kept(cx, id));
        let written = ["Lisbon", "Lunch", "Tickets"].map(|text| Some(text.to_owned()));
        assert_eq!(kept, written);
    }

    #[gpui_kit::test]
    async fn esc_and_the_button_fold_it_to_two_drafts_and_n_more_and_c_still_writes(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let drafts = ["Lisbon", "Lunch", "Tickets"].map(|subject| opened.compose(cx, subject, subject));
        let [first, second, third] = drafts;
        for by_escape in [true, false] {
            match by_escape {
                true => opened.press(cx, &["escape"]),
                false => opened.click(cx, "compose-minimise"),
            }
            opened.settle(cx);
            let sinks = opened.bounds(cx, "compose-sinks").is_some();
            cx.executor().advance_clock(Duration::from_millis(200));
            assert_eq!(
                (sinks, opened.bounds(cx, "compose-sinks").is_some()),
                (!by_escape, false),
                "under the pointer it sinks away"
            );
            assert_eq!(
                (opened.is_open(cx), opened.focus(cx)),
                (false, "list"),
                "by Esc: {by_escape}"
            );
            assert_eq!(
                opened.seen(cx, "folded-draft", &drafts),
                [first, third],
                "the last in front among them"
            );
            let more = opened.act(cx, |window, _| {
                window.find("folded-more").label().map(str::to_owned)
            });
            assert_eq!(more.as_deref(), Some("1 more draft"));
            opened.click(cx, ("folded-draft", third));
            assert_eq!(opened.front(cx), Some(third), "a click opens one");
        }
        opened.press(cx, &["escape", "f6", "f6", "enter"]);
        assert_eq!(
            (opened.front(cx), opened.focus(cx)),
            (Some(first), "panel"),
            "Return opens the one F6 went to"
        );
        opened.press(cx, &["escape"]);
        opened.click(cx, "folded-more");
        opened.settle(cx);
        let other = if opened.bounds(cx, ("more-draft", second)).is_some() {
            second
        } else {
            third
        };
        opened.click(cx, ("more-draft", other));
        assert_eq!((opened.front(cx), opened.focus(cx)), (Some(other), "panel"));
        opened.press(cx, &["escape", "c"]);
        let fourth = opened.front(cx).expect("C writes a new one");
        assert_eq!(opened.open(cx), [first, second, third, fourth]);
    }

    #[gpui_kit::test]
    async fn esc_goes_back_to_the_reader_or_the_list_as_c_left_it(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        // The focus is said to come and go only in the active window.
        opened.act(cx, |window, _| window.activate_window());
        for (there, left) in [(&["f6"][..], "reader"), (&["f6", "f6"], "list")] {
            opened.press(cx, there);
            assert_eq!(opened.focus(cx), left);
            opened.press(cx, &["c"]);
            assert_eq!(opened.focus(cx), "panel", "from the {left}");
            opened.press(cx, &["escape"]);
            assert_eq!((opened.is_open(cx), opened.focus(cx)), (false, left));
        }
    }

    #[gpui_kit::test]
    async fn a_draft_brought_back_follows_its_recipients_keys_until_the_user_chose(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let to_self = |cx: &mut TestAppContext| {
            let from = opened.draft(cx).expect("open").from;
            opened.act(cx, |window, cx| {
                let open = opened.inbox.read(cx).compose().expect("open").clone();
                open.update(cx, |open, cx| open.edit_recipients(window, cx));
            });
            opened.write(cx, &from.email);
            from
        };
        let encrypts = |cx: &mut TestAppContext| opened.draft(cx).expect("open").encrypt;
        let fold = |cx: &mut TestAppContext| {
            opened.click(cx, "compose-body");
            opened.press(cx, &["escape"]);
            opened.settle(cx);
        };

        let before_the_key = opened.compose(cx, "Lunch", "");
        let from = to_self(cx);
        assert!(!encrypts(cx), "there is no key yet");
        fold(cx);
        cx.update(|cx| {
            let mail = opened.inbox.read(cx).mail().clone();
            mail.update(cx, |mail, cx| {
                mail.generate_key(&from).unwrap();
                mail.change_settings(|settings| settings.auto_encrypt = true, cx)
                    .unwrap();
            });
        });
        opened.click(cx, ("folded-draft", before_the_key));
        assert!(encrypts(cx), "the key came while it was folded");

        let after_the_key = opened.compose(cx, "Lisbon", "");
        fold(cx);
        opened.click(cx, ("folded-draft", after_the_key));
        to_self(cx);
        assert!(encrypts(cx), "the recipient came after it was folded");
        opened.click(cx, "compose-encrypt");
        assert!(!encrypts(cx));
        fold(cx);
        opened.click(cx, ("folded-draft", after_the_key));
        assert!(!encrypts(cx), "the user turned it off");
    }

    #[gpui_kit::test]
    async fn the_list_ends_above_the_folded_drafts_and_its_last_row_can_be_chosen(cx: &mut TestAppContext) {
        for size in [SIZES[0], SIZES[1]] {
            let opened = Opened::new(cx, size, |store| {
                for number in 0..30 {
                    let raw =
                        format!("From: Nora <nora@example.net>\r\nSubject: Letter {number}\r\n\r\nHello\r\n");
                    crate::demo::deliver(store, raw.as_bytes()).unwrap().unwrap();
                }
            })
            .await;
            opened.compose(cx, "Lisbon", "");
            opened.press(cx, &["escape"]);
            // Up from the first row goes round to the last.
            opened.press(cx, &["k"]);
            opened.settle(cx);
            let last = opened.shown(cx).expect("the last message is chosen");
            let strip = opened.bounds(cx, "folded-drafts").expect("folded");
            let row = opened.bounds(cx, ("message", last.0)).expect("the row is listed");
            assert!(row.bottom() <= strip.top(), "{size:?}: {row:?} over {strip:?}");
            assert!(strip.bottom() < px(size.1), "{strip:?}");
            opened.press(cx, &["k"]);
            assert_ne!(opened.shown(cx), Some(last));
            opened.click(cx, ("message", last.0));
            opened.settle(cx);
            assert_eq!(opened.shown(cx), Some(last), "{size:?}");
        }
    }

    #[gpui_kit::test]
    async fn a_draft_sent_discarded_or_deleted_elsewhere_leaves_the_strip(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let elsewhere = |cx: &mut TestAppContext, act: fn(&mut Mail, u64, &mut Context<Mail>), id: u64| {
            opened.act(cx, |_, cx| {
                let mail = opened.inbox.read(cx).mail().clone();
                mail.update(cx, |mail, cx| act(mail, id, cx));
            });
            opened.settle(cx);
        };
        let discard = |mail: &mut Mail, id: u64, cx: &mut Context<Mail>| {
            mail.discard_draft(AccountId(1), id, cx);
        };
        let send = |mail: &mut Mail, id: u64, cx: &mut Context<Mail>| {
            let draft = mail.store().draft(id).unwrap().expect("kept");
            mail.send(draft, cx).unwrap();
        };
        let drafts = ["Lisbon", "Lunch", "Tickets", "Dinner", "Keys"]
            .map(|subject| opened.compose(cx, subject, subject));
        let [first, second, third, fourth, fifth] = drafts;
        elsewhere(cx, discard, first);
        elsewhere(cx, send, second);
        assert_eq!(
            (opened.front(cx), opened.open(cx)),
            (Some(fifth), vec![third, fourth, fifth]),
            "the one in front stays"
        );
        opened.press(cx, &["escape"]);
        elsewhere(cx, discard, fifth);
        assert_eq!(opened.open(cx), [third, fourth]);
        assert_eq!(
            opened.seen(cx, "folded-draft", &drafts),
            [third, fourth],
            "folded, they go too"
        );

        opened.click(cx, ("folded-draft", third));
        opened.press(cx, &[keys::DISCARD]);
        opened.settle(cx);
        opened.press(cx, &["enter"]);
        opened.settle(cx);
        assert_eq!(
            (opened.front(cx), opened.open(cx)),
            (Some(fourth), vec![fourth]),
            "discarded here, its neighbour comes to the front"
        );
        elsewhere(cx, discard, fourth);
        assert_eq!((opened.is_open(cx), opened.open(cx)), (false, vec![]));
    }

    #[gpui_kit::test]
    async fn the_open_drafts_wait_folded_for_the_next_window(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let first = opened.compose(cx, "Lisbon", "See you there");
        let second = opened.compose(cx, "Lunch", "At noon");
        let mail = cx.update(|cx| opened.inbox.read(cx).mail().clone());
        let Opened {
            _directory: directory,
            window,
            inbox,
        } = opened;
        drop(inbox);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        let again = Opened::window(cx, directory, mail, SIZES[0]).await;
        assert_eq!(again.seen(cx, "folded-draft", &[first, second]), [first, second]);
        again.click(cx, ("folded-draft", second));
        assert_eq!(again.text(cx).as_deref(), Some("At noon"));
    }

    #[gpui_kit::test]
    async fn ten_drafts_with_long_subjects_or_none_fit_in_every_window(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let long = "The minutes of the harbour committee, with every correction asked for since the spring";
        let subjects = [long, "", "Lisbon", long, "", "Tickets", long, "", "Rent", long];
        let drafts = subjects.map(|subject| opened.compose(cx, subject, "Hello"));
        let within =
            |cx: &mut TestAppContext, strip: &'static str, kind: &'static str, more: &'static str| {
                let strip = opened.bounds(cx, strip).expect("the strip is there");
                let mut right = strip.left();
                let shown = opened.seen(cx, kind, &drafts);
                let mut parts: Vec<_> = shown
                    .iter()
                    .map(|&id| opened.bounds(cx, (kind, id)).expect("seen"))
                    .collect();
                parts.push(opened.bounds(cx, more).expect("the others are behind it"));
                for part in parts {
                    assert!(part.left() >= right, "{part:?} starts before {right:?}");
                    assert!(part.size.width > area(24., 24.).width, "{part:?} can be hit");
                    right = part.right();
                }
                assert!(right <= strip.right(), "{right:?} in {strip:?}");
                opened.click(cx, more);
                opened.settle(cx);
                let listed = opened.seen(cx, "more-draft", &drafts);
                opened.press(cx, &["escape"]);
                opened.settle(cx);
                assert_eq!(shown.len() + listed.len(), drafts.len());
                shown
            };
        for (width, height) in SIZES.into_iter().chain([(500., 400.)]) {
            cx.simulate_window_resize(opened.window, area(width, height));
            opened.settle(cx);
            let tabs = within(cx, "compose-tabs", "compose-tab", "compose-more");
            assert!(tabs.contains(&drafts[9]), "the one in front has its tab");
            let panel = opened.bounds(cx, "compose-panel").expect("open");
            let large = opened.bounds(cx, "compose-large").expect("in the strip");
            assert!(large.right() < panel.right(), "{large:?} in {panel:?}");
            opened.press(cx, &["escape"]);
            opened.settle(cx);
            let strip = opened.bounds(cx, "folded-drafts").expect("folded");
            assert!(
                strip.left() >= Pixels::ZERO && strip.right() <= px(width),
                "{strip:?}"
            );
            let shown = within(cx, "folded-drafts", "folded-draft", "folded-more");
            assert_eq!(shown, [drafts[0], drafts[9]]);
            opened.click(cx, ("folded-draft", drafts[9]));
        }
    }

    /// Where the panel stands at 1280×800, as [`Opened::stands`] says it.
    const LEFT: Option<[f32; 3]> = Some([16., 320., 600.]);
    const RIGHT: Option<[f32; 3]> = Some([724., 312., 540.]);
    const LARGE: Option<[f32; 3]> = Some([200., 50., 880.]);

    #[gpui_kit::test]
    async fn the_strip_drags_the_panel_to_the_nearer_corner_where_it_opens_after_a_restart(
        cx: &mut TestAppContext,
    ) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.compose(cx, "Lisbon", "At noon");
        let drag = |cx: &mut TestAppContext, to: Point<Pixels>| {
            let strip = opened.bounds(cx, "compose-strip").expect("open");
            opened.act(cx, |window, cx| window.drag(strip.center(), to, cx));
            opened.stands(cx)
        };
        assert_eq!(drag(cx, at(600., 100.)), LEFT, "the left corner is still nearer");
        assert_eq!(drag(cx, at(700., 500.)), RIGHT);
        opened.write(cx, "!");
        assert_eq!(
            opened.text(cx).as_deref(),
            Some("At noon!"),
            "typing goes on where it was"
        );
        opened.compose(cx, "Lunch", "");
        assert_eq!(opened.stands(cx), RIGHT, "the next one opens there");

        let Opened {
            _directory: directory,
            window,
            inbox,
        } = opened;
        drop(inbox);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        let profile = crate::Profile::scratch(directory.path());
        let mail = cx.update(|cx| {
            cx.set_global(OpenDrafts::default());
            Mail::open(profile, cx).unwrap()
        });
        let again = Opened::window(cx, directory, mail, SIZES[0]).await;
        again.compose(cx, "", "");
        assert_eq!(again.stands(cx), RIGHT, "over a restart");
        assert_eq!(again.settings(cx).compose_place, ComposePlace::RightCorner);
        let strip = again.bounds(cx, "compose-strip").expect("open").center();
        again.act(cx, |window, cx| {
            window.drag(strip, strip - at(600., 0.), cx);
        });
        assert_eq!(again.stands(cx), LEFT, "and back");
        assert_eq!(again.settings(cx).compose_place, ComposePlace::Beside);
    }

    #[gpui_kit::test]
    async fn esc_puts_a_dragged_panel_back_and_no_click_button_or_tab_drags_it(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        let first = opened.compose(cx, "Lisbon", "See you there");
        let second = opened.compose(cx, "Lunch", "At noon");
        let before = opened.settings(cx);
        let strip = opened.bounds(cx, "compose-strip").expect("open").center();
        let carry = |cx: &mut TestAppContext, by: f32| {
            opened.act(cx, |window, cx| {
                window.pointer_move(strip + at(by, 0.), Some(MouseButton::Left), cx);
            });
            opened.stands(cx).expect("open")[0]
        };
        opened.act(cx, |window, cx| window.pointer_down(strip, MouseButton::Left, cx));
        carry(cx, 10.);
        assert_eq!(
            [carry(cx, 100.), carry(cx, 640.), carry(cx, 900.)],
            [116., 656., 680.],
            "it follows the pointer from where it was taken, inside the window"
        );
        opened.press(cx, &["escape"]);
        assert_eq!(opened.stands(cx), LEFT);
        carry(cx, 800.);
        opened.act(cx, |window, cx| {
            window.pointer_up(strip + at(800., 0.), MouseButton::Left, cx);
        });
        assert_eq!(
            (opened.stands(cx), opened.front(cx)),
            (LEFT, Some(second)),
            "the drag has ended, and the panel is open"
        );

        opened.press(cx, &["f6"]);
        let beside = opened.focus(cx);
        opened.click(cx, "compose-strip");
        assert_eq!(
            (opened.stands(cx), beside, opened.focus(cx)),
            (LEFT, "list", "panel"),
            "a click is no drag, and goes back to the message"
        );
        let parts: [ElementId; 4] = [
            "compose-minimise".into(),
            "compose-large".into(),
            ("compose-tab", first).into(),
            ("compose-tab", second).into(),
        ];
        for part in parts {
            let from = opened.bounds(cx, part.clone()).expect("in the strip").center();
            opened.act(cx, |window, cx| window.drag(from, at(1000., 400.), cx));
            assert_eq!(
                (opened.stands(cx), opened.front(cx)),
                (LEFT, Some(second)),
                "{part:?}"
            );
        }
        assert_eq!(opened.settings(cx), before, "nothing was chosen");
    }

    #[gpui_kit::test]
    async fn the_palette_moves_the_panel_to_the_other_corner(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.press(cx, &["c"]);
        for (corner, stands) in [(ComposeCorner::Right, RIGHT), (ComposeCorner::Left, LEFT)] {
            opened.press(cx, &[keys::PALETTE]);
            opened.write(cx, "other corner");
            opened.press(cx, &["enter"]);
            assert_eq!(
                (opened.stands(cx), opened.settings(cx).compose_corner),
                (stands, corner)
            );
        }
    }

    #[gpui_kit::test]
    async fn the_next_message_opens_where_the_tile_says_and_an_open_one_stays(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[0], |_| {}).await;
        opened.compose(cx, "Lisbon", "");
        let compose_settings =
            ElementId::NamedChild(std::sync::Arc::new("settings/Compose".into()), "0-0".into());
        for (tile, before, next) in [
            ("compose-place-right_corner", LEFT, RIGHT),
            ("compose-place-beside", RIGHT, LEFT),
            ("compose-place-large", LEFT, LARGE),
            ("compose-place-in_reader", LEFT, None),
            ("compose-place-beside", None, LEFT),
        ] {
            opened.act(cx, |window, cx| {
                window.dispatch_action(Box::new(OpenSettings), cx);
            });
            // The panel covers the row from its middle down.
            opened.act(cx, |window, cx| {
                window.click_at(compose_settings.clone(), at(8., 4.), cx);
            });
            opened.click(cx, tile);
            assert_eq!(opened.stands(cx), before, "{tile}: the open one stays");
            opened.click(cx, "settings-back");
            assert_eq!(opened.stands(cx), before, "{tile}: and does once Settings close");
            opened.compose(cx, "Lunch", "");
            assert_eq!(opened.stands(cx), next, "{tile}");
        }
    }

    #[gpui_kit::test]
    async fn in_the_reader_a_new_message_has_the_same_fields_and_folds_to_the_same_strip(
        cx: &mut TestAppContext,
    ) {
        let opened = Opened::new(cx, SIZES[0], |store| {
            crate::demo::deliver(store, PAGE.as_bytes()).unwrap().unwrap();
        })
        .await;
        let parts = |cx: &mut TestAppContext| {
            [
                "compose-strip",
                "compose-name",
                "compose-to",
                "compose-show-cc",
                "compose-subject",
                "compose-body",
                "compose-send",
                "compose-attach",
                "compose-formatting",
                "compose-encrypt",
                "compose-discard",
                "compose-minimise",
                "compose-close",
            ]
            .map(|part| opened.bounds(cx, part).is_some())
        };
        let message = opened.shown(cx).expect("the newest message is shown");
        let read = |cx: &mut TestAppContext| opened.bounds(cx, ("message-body", message.0)).is_some();
        opened.press(cx, &["c"]);
        assert_eq!((parts(cx), read(cx)), ([true; 13], true), "in the panel");
        opened.press(cx, &["escape"]);
        opened.set(cx, |settings| settings.compose_place = ComposePlace::InReader);

        let first = opened.compose(cx, "Lisbon", "See you there");
        assert_eq!((parts(cx), read(cx)), ([true; 13], false), "in the reader");
        let sheet = opened.bounds(cx, "sheet").expect("beside the list");
        let pane = opened.bounds(cx, "compose").expect("open");
        assert!(
            sheet.contains(&pane.center()) && pane.size.width > sheet.size.width - theme::hairline() * 4.
        );
        assert!(!opened.is_open(cx), "there is no panel");

        opened.press(cx, &["escape"]);
        opened.settle(cx);
        assert_eq!(opened.seen(cx, "folded-draft", &[first]), [first]);
        assert_eq!((opened.front(cx), opened.focus(cx)), (None, "list"));
        opened.click(cx, ("folded-draft", first));
        assert_eq!(
            (opened.front(cx), opened.text(cx).as_deref(), opened.focus(cx)),
            (Some(first), Some("See you there"), "panel")
        );
        opened.press(cx, &["f6", "c"]);
        let second = opened.front(cx).expect("open");
        opened.settle(cx);
        assert_eq!(opened.seen(cx, "compose-tab", &[first, second]), [first, second]);
        opened.press(cx, &["ctrl-tab"]);
        assert_eq!((opened.front(cx), opened.is_open(cx)), (Some(first), false));

        opened.press(cx, &["f6", "j"]);
        assert_eq!(opened.front(cx), Some(first), "J only goes to the next message");
        opened.press(cx, &["enter"]);
        opened.settle(cx);
        assert_ne!(opened.shown(cx), Some(message));
        assert_eq!(
            opened.front(cx),
            None,
            "Enter opens it in place of the one written"
        );
        assert_eq!(
            opened.seen(cx, "folded-draft", &[first, second]),
            [first, second],
            "nothing is lost"
        );
    }

    #[gpui_kit::test]
    async fn one_pane_always_opens_it_at_the_bottom_right_and_keeps_the_choice(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, SIZES[2], |_| {}).await;
        for &place in ComposePlace::ALL {
            for &corner in ComposeCorner::ALL {
                opened.set(cx, |settings| {
                    (settings.compose_place, settings.compose_corner) = (place, corner);
                });
                let chosen = opened.settings(cx);
                opened.press(cx, &["c"]);
                assert_eq!(
                    opened.stands(cx),
                    Some([324., 244., 560.]),
                    "{place:?} {corner:?}"
                );
                let strip = opened.bounds(cx, "compose-strip").expect("open").center();
                opened.act(cx, |window, cx| window.drag(strip, at(100., 400.), cx));
                opened.act(cx, |window, cx| {
                    window.dispatch_action(Box::new(MoveCompose), cx);
                });
                assert_eq!(
                    opened.stands(cx),
                    Some([324., 244., 560.]),
                    "there is one corner only"
                );
                assert_eq!(opened.settings(cx), chosen);
                opened.press(cx, &["escape"]);
            }
        }
    }
}
