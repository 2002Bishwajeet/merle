//! The tabs over an Inbox's list (docs/DESIGN.md, "Inbox tabs"): the built-in categories and the
//! user's own in the user's order, those without room behind "n more", and a menu on each.

use engine::{Category, MailboxRole};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{
    ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem, ShowContextMenu,
};
use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeStyled as _, WindowExt as _, h_flex};
use gpui_kit::{
    App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _,
    Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    WeakEntity, Window, actions, div, prelude::FluentBuilder as _,
};

use crate::components::{Hint, Hinted as _};
use crate::format;
use crate::inbox::{Inbox, Listing, Place};
use crate::reasons::said;
use crate::settings::category_name;
use crate::theme::{self, StyledText as _, TextRole};

actions!(
    inbox_tabs,
    [
        /// Opens the page where tabs are renamed, hidden and shown.
        EditTabs,
        /// Shows the next tab, or from the last one the first.
        NextTab,
        /// Shows the tab before, or from the first one the last.
        PreviousTab
    ]
);

const KEY_CONTEXT: &str = "InboxTabs";
/// A tab's menu draws inside the strip and has the same keys.
const NO_MENU_CONTEXT: &str = "InboxTabs && !PopupMenu";

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", PreviousTab, Some(NO_MENU_CONTEXT)),
        KeyBinding::new("right", NextTab, Some(NO_MENU_CONTEXT)),
        KeyBinding::new("menu", ShowContextMenu, Some(NO_MENU_CONTEXT)),
    ]);
}

/// A tab as the strip draws it.
#[derive(Clone)]
struct TabLabel {
    category: Category,
    name: SharedString,
    width: Pixels,
    /// The name is longer than the tab.
    cut: bool,
}

impl TabLabel {
    /// Takes the room the name needs while its tab is shown, so no tab moves when another is.
    fn new(category: Category, name: SharedString, window: &Window) -> Self {
        let whole = label_width(name.clone(), FontWeight::SEMIBOLD, window);
        let rem_size = window.rem_size();
        let widest = theme::category_tab_max_width().to_pixels(rem_size);
        Self {
            category,
            name,
            width: whole.min(widest) + theme::tab_padding().to_pixels(rem_size) * 2.,
            cut: whole > widest,
        }
    }
}

fn label_width(text: SharedString, weight: FontWeight, window: &Window) -> Pixels {
    let mut style = window.text_style();
    style.font_weight = weight;
    let run = style.to_run(text.len());
    let size = TextRole::Label.size().to_pixels(window.rem_size());
    let line = window.text_system().layout_line(text, size, &[run], None);
    line.width.ceil()
}

/// The width of "n more" for some of `tabs` tabs.
fn more_width(tabs: usize, space: Pixels, window: &Window) -> Pixels {
    let widest = plural!("tabs.more", tabs).replace(|c: char| c.is_ascii_digit(), "0");
    let rem_size = window.rem_size();
    let arrow = theme::tab_arrow_size().to_pixels(rem_size);
    let padding = theme::tab_padding().to_pixels(rem_size);
    label_width(widest.into(), FontWeight::MEDIUM, window) + space + arrow + padding * 2.
}

/// The room for tabs and "n more" in a list column `column` wide, before the button that adds a tab.
fn room(column: Pixels, rem_size: Pixels) -> Pixels {
    column + theme::tab_padding().to_pixels(rem_size)
        - theme::list_text_inset().to_pixels(rem_size)
        - theme::control_height().to_pixels(rem_size)
        - theme::list_gutter()
}

/// The tabs, by their place in `widths`, that fit in `room`, and those that go into "n more", which is
/// `more` wide and there only when it holds some. The tab at `active` is always among the first, after
/// or in place of the last one that fits.
fn fit(widths: &[Pixels], active: usize, room: Pixels, more: Pixels) -> (Vec<usize>, Vec<usize>) {
    let all = 0..widths.len();
    let needed = widths.iter().fold(Pixels::ZERO, |sum, &width| sum + width);
    if needed <= room {
        return (all.collect(), Vec::new());
    }
    let mut left = room - more - widths[active];
    let first_out = all
        .clone()
        .filter(|&tab| tab != active)
        .find(|&tab| {
            left -= widths[tab];
            left < Pixels::ZERO
        })
        .unwrap_or(widths.len());
    all.partition(|&tab| tab == active || tab < first_out)
}

impl Inbox {
    /// Whether the mail of `place` is sorted under tabs: it is an Inbox, or all of them.
    pub(crate) fn has_tabs(&self, place: Place) -> bool {
        match place {
            Place::Unified(role) => role == MailboxRole::Inbox,
            Place::Mailbox(mailbox) => self.is_inbox(mailbox),
        }
    }

    /// The categories with a tab over the list of `place`: none outside an Inbox, or when only
    /// Primary is on.
    pub(crate) fn categories(&self, place: Place, cx: &App) -> Vec<Category> {
        let shown = self.mail().read(cx).settings().categories.shown();
        match self.has_tabs(place) && shown.len() > 1 {
            true => shown,
            false => Vec::new(),
        }
    }

    pub(crate) fn shown_category(&self, place: Place, cx: &App) -> Option<Category> {
        let categories = self.categories(place, cx);
        let chosen = categories.iter().find(|&&category| category == self.category);
        chosen.or(categories.first()).copied()
    }

    /// Lists the mail of `category` in the Inbox shown.
    pub(crate) fn show_category(&mut self, category: Category, window: &mut Window, cx: &mut Context<Self>) {
        self.category = category;
        self.show_local(None, window, cx);
    }

    /// Shows the tab after the one shown, or before it, round from one end to the other, and keeps the
    /// focus on the tabs.
    fn step_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Listing::Place(place, Some(shown)) = self.listing else {
            return;
        };
        let categories = self.categories(place, cx);
        let Some(at) = categories.iter().position(|&category| category == shown) else {
            return;
        };
        let steps = match forward {
            true => 1,
            false => categories.len() - 1,
        };
        self.show_category(categories[(at + steps) % categories.len()], window, cx);
        self.tabs_focus.focus(window, cx);
    }

    /// Takes the tab of `category` off the strip, which lists its mail in Primary.
    fn hide_tab(&mut self, category: Category, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = self.mail().update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.categories.turn_on(category, false), cx)
        });
        if let Err(error) = hidden {
            window.push_notification(format!("That didn't work: {}", said(error)), cx);
        } else if self.category == category {
            self.show_category(Category::Primary, window, cx);
        } else {
            self.focus_main(window, cx);
        }
    }

    /// The tabs over an Inbox's list in a column `column` wide, unless only Primary is on.
    pub(crate) fn render_tabs(
        &self,
        column: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let Listing::Place(place, Some(shown)) = self.listing else {
            return None;
        };
        let categories = self.categories(place, cx);
        let active = categories.iter().position(|&category| category == shown)?;
        let names = &self.mail().read(cx).settings().categories;
        let labels: Vec<_> = categories
            .into_iter()
            .map(|category| TabLabel::new(category, category_name(names, category), window))
            .collect();
        let widths: Vec<_> = labels.iter().map(|label| label.width).collect();
        let space = cx.theme().spacing_tokens();
        let more = more_width(widths.len(), space.xs, window);
        let (strip, rest) = fit(&widths, active, room(column, window.rem_size()), more);
        let rest: Vec<_> = rest.into_iter().map(|tab| labels[tab].clone()).collect();
        let tabs: Vec<_> = strip
            .into_iter()
            .map(|tab| self.render_tab(&labels[tab], tab == active, window, cx))
            .collect();
        let list = h_flex()
            .id("inbox-tabs")
            .test_support()
            .role(Role::TabList)
            .aria_label(text!("tabs.name"))
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(true, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.step_tab(false, window, cx);
            }))
            .h_full()
            .min_w_0()
            .children(tabs);
        let add = Button::new("new-tab")
            .ghost()
            .size(theme::tab_button_size())
            .icon(Icon::new(IconName::Plus))
            .accessibility_label(text!("tabs.new"))
            .hint(Hint::new(text!("tabs.new")), cx)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(EditTabs), cx));
        Some(
            h_flex()
                .flex_shrink_0()
                .h(theme::tab_strip_height())
                .pl(theme::list_text_inset() - theme::tab_padding())
                .pr(theme::list_gutter())
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(list)
                        .children((!rest.is_empty()).then(|| more_button(rest, place, cx))),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .justify_center()
                        .w(theme::control_height())
                        .child(add),
                ),
        )
    }

    fn render_tab(
        &self,
        label: &TabLabel,
        active: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let category = label.category;
        let focused = self.tabs_focus.is_focused(window) && window.last_input_was_keyboard();
        let inbox = cx.weak_entity();
        h_flex()
            .id(SharedString::from(format!("category-{}", category.key())))
            .test_support()
            .role(Role::Tab)
            .aria_label(label.name.clone())
            .aria_selected(active)
            .relative()
            .h_full()
            .w(label.width)
            .min_w_0()
            .px(theme::tab_padding())
            .rounded(theme.radius)
            .text_color(theme.muted_foreground)
            .hover(|tab| tab.text_color(theme.foreground))
            .when(active, |tab| {
                tab.track_focus(&self.tabs_focus)
                    .text_color(theme.foreground)
                    .child(tab_underline(theme))
                    .when(focused, |tab| tab.focus_ring_style(window, cx))
            })
            .when(label.cut, |tab| tab.tooltip(Hint::new(label.name.clone()).view()))
            // Styled here and not on the tab, whose menu would take the weight on.
            .child(tab_name(label.name.clone(), active).min_w_0().truncate())
            // A press leaves the focus where it is, as on a button.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, window, cx| this.show_category(category, window, cx)))
            .context_menu(move |menu, _, _| tab_menu(menu, category, inbox.clone()))
    }
}

/// The name on a tab, heavier on the one shown.
pub(crate) fn tab_name(name: SharedString, shown: bool) -> Div {
    div()
        .text_role(TextRole::Label)
        .when(shown, |label| label.font_weight(FontWeight::SEMIBOLD))
        .child(name)
}

/// The line under the tab shown, which is placed at the foot of its tab.
pub(crate) fn tab_underline(theme: &Theme) -> Div {
    div()
        .absolute()
        .bottom_0()
        .left(theme::tab_padding())
        .right(theme::tab_padding())
        .h(theme::tab_underline())
        .bg(theme.primary)
}

fn tab_menu(menu: PopupMenu, category: Category, inbox: WeakEntity<Inbox>) -> PopupMenu {
    let edit = |label: SharedString| PopupMenuItem::new(label).action(Box::new(EditTabs));
    menu.item(edit(text!("tabs.rename")))
        .when(category != Category::Primary, |menu| {
            menu.item(
                PopupMenuItem::new(text!("tabs.hide")).on_click(move |_, window, cx| {
                    inbox
                        .update(cx, |inbox, cx| inbox.hide_tab(category, window, cx))
                        .ok();
                }),
            )
        })
        .item(edit(text!("tabs.all")))
}

/// "n more", over a menu of `tabs`, which have no room in the strip over `place`.
fn more_button(tabs: Vec<TabLabel>, place: Place, cx: &mut Context<Inbox>) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let inbox = cx.weak_entity();
    let label = plural!("tabs.more", tabs.len());
    Button::new("more-tabs")
        .ghost()
        .h(theme::tab_button_size())
        .px(theme::tab_padding())
        .text_color(theme.muted_foreground)
        .accessibility_label(plural!("tabs.without_room", tabs.len()))
        .child(
            h_flex()
                .gap(theme.spacing_tokens().xs)
                .text_role(TextRole::Label)
                .child(label)
                .child(Icon::new(IconName::ChevronDown).size(theme::tab_arrow_size())),
        )
        .dropdown_menu(move |menu, _, cx| {
            tabs.iter()
                .fold(menu.scrollable(true), |menu, tab| {
                    let unread = inbox.upgrade().map_or(0, |inbox| {
                        let inbox = inbox.read(cx);
                        let mail = inbox.mail().read(cx);
                        let listed = mail.settings().categories.listed_in(tab.category);
                        let mailboxes = inbox.listed_mailboxes(place).into_iter();
                        mailboxes.map(|mailbox| mail.unread_filed(mailbox, &listed)).sum()
                    });
                    menu.item(more_item(tab, unread, inbox.clone()))
                })
                .separator()
                .item(PopupMenuItem::new(text!("tabs.edit")).action(Box::new(EditTabs)))
        })
}

fn more_item(tab: &TabLabel, unread: usize, inbox: WeakEntity<Inbox>) -> PopupMenuItem {
    let (category, name) = (tab.category, tab.name.clone());
    let spoken = match unread {
        0 => name.clone(),
        unread => plural!("sidebar.unread", unread, mailbox = name),
    };
    PopupMenuItem::element(move |_, cx| {
        let theme = cx.theme();
        h_flex()
            .id(SharedString::from(format!("more-{}", category.key())))
            .test_support()
            .flex_1()
            .min_w_0()
            .justify_between()
            .gap(theme.spacing_tokens().lg)
            .child(div().min_w_0().truncate().child(name.clone()))
            .when(unread > 0, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_role(TextRole::Meta)
                        .text_color(theme.muted_foreground)
                        .child(format::number(unread)),
                )
            })
    })
    .accessibility_label(spoken)
    .on_click(move |_, window, cx| {
        inbox
            .update(cx, |inbox, cx| inbox.show_category(category, window, cx))
            .ok();
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::*;

    const MORE: f32 = 80.;
    /// Primary, Updates, Promotions, Social and Forums, about as wide as Inter draws them.
    const BUILT_IN: [f32; 5] = [70., 74., 96., 58., 68.];
    /// Names cut at 140 px.
    const LONG: [f32; 5] = [156.; 5];

    fn fitted(widths: &[f32], active: usize, column: f32) -> (Vec<usize>, Vec<usize>) {
        let widths: Vec<_> = widths.iter().map(|&width| px(width)).collect();
        fit(&widths, active, room(px(column), px(theme::REM_SIZE)), px(MORE))
    }

    #[test]
    fn tabs_that_fit_stay_in_order_and_the_active_one_is_always_among_them() {
        let twelve = [&BUILT_IN[..], &[60.; 7]].concat();
        let long = [LONG; 3].concat()[..12].to_vec();
        let cases: [(&[f32], usize, f32, &[usize]); 15] = [
            (&BUILT_IN, 0, 504., &[0, 1, 2, 3, 4]),
            (&BUILT_IN, 4, 504., &[0, 1, 2, 3, 4]),
            (&BUILT_IN, 0, 392., &[0, 1, 2]),
            (&BUILT_IN, 1, 392., &[0, 1, 2]),
            (&BUILT_IN, 3, 392., &[0, 1, 3]),
            (&BUILT_IN, 0, 308., &[0, 1]),
            (&BUILT_IN, 4, 308., &[0, 4]),
            (&twelve, 0, 504., &[0, 1, 2, 3]),
            (&twelve, 11, 504., &[0, 1, 2, 3, 11]),
            (&twelve, 11, 392., &[0, 1, 11]),
            (&twelve, 11, 308., &[0, 11]),
            (&LONG, 0, 504., &[0, 1]),
            (&LONG, 4, 392., &[4]),
            (&long, 11, 504., &[0, 11]),
            (&long, 5, 308., &[5]),
        ];
        for (widths, active, column, strip) in cases {
            let rest: Vec<_> = (0..widths.len()).filter(|tab| !strip.contains(tab)).collect();
            assert_eq!(
                fitted(widths, active, column),
                (strip.to_vec(), rest),
                "{active} of {} in {column} px",
                widths.len()
            );
        }
    }
}
