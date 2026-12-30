//! The mail window beside Appearance's choices (docs/DESIGN.md, "Settings"): made-up letters in the
//! rows, header and toolbar the mail itself is drawn with, smaller. It is a picture, so nothing in it
//! listens, takes the focus or has a role for a screen reader.

use engine::{Category, DEFAULT_LIST_WIDTH, Density, Settings};
use gpui_kit::assets::IconName;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId,
    InteractiveElement as _, IntoElement, LayoutId, ParentElement as _, Pixels, RenderOnce, SharedString,
    Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use jiff::civil::Date;

use super::inbox::category_label;
use crate::commands::WINDOW_KEY_CONTEXT;
use crate::components::{MessageRow, ReaderHeader, Signature, ToolbarButton, Trust, mark};
use crate::demo::{LETTERS, LETTERS_READ, Letter, OPEN_LETTER};
use crate::format;
use crate::inbox::{Archive, Delete, Junk, MoveTo, Snooze, ToggleRead, toolbar_rule};
use crate::inbox_tabs::{tab_name, tab_underline};
use crate::theme::{self, StyledText as _, TextRole};
use crate::thread_list::day_heading;

/// The mail window as `settings` have it: over the choices in a `narrow` window, and otherwise off the
/// sheet's right and bottom edges.
pub(super) fn mail_picture(settings: &Settings, narrow: bool, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let corner = match narrow {
        true => theme.radius_lg,
        false => theme::sheet_radius(),
    } - theme::hairline();
    let content = MailWindow {
        density: settings.density,
        show_keys: settings.show_keys,
        corner,
    };
    div()
        .id("mail-picture")
        .test_support()
        .overflow_hidden()
        .bg(theme.sidebar)
        .border_color(theme.border)
        .map(|frame| match narrow {
            true => frame
                .w_full()
                .h(theme::mail_picture_band_height())
                .rounded(theme.radius_lg)
                .border_1(),
            false => {
                let (left, top) = theme::mail_picture_place();
                frame
                    .absolute()
                    .left(left)
                    .top(top)
                    .right_0()
                    .bottom_0()
                    .rounded_tl(theme.radius_lg)
                    .rounded_br(corner)
                    .border_t_1()
                    .border_l_1()
            }
        })
        .child(Smaller(content.into_any_element()))
}

/// Draws what it holds at [`theme::mail_picture_scale`], by a rem of that size.
struct Smaller(AnyElement);

impl Smaller {
    fn draw<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        draw: impl FnOnce(&mut AnyElement, &mut Window, &mut App) -> R,
    ) -> R {
        let rem = window.rem_size() * theme::mail_picture_scale();
        window.with_rem_size(Some(rem), |window| draw(&mut self.0, window, cx))
    }
}

impl Element for Smaller {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.draw(window, cx, AnyElement::request_layout), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.draw(window, cx, |content, window, cx| {
            content.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.draw(window, cx, AnyElement::paint);
    }
}

#[derive(IntoElement)]
struct MailWindow {
    density: Density,
    show_keys: bool,
    /// The radius of the corner at its bottom right, in the pixels of what it stands on.
    corner: Pixels,
}

impl RenderOnce for MailWindow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = theme::drawn_at(window, cx);
        let rail = theme::rail_width() * scale;
        let gutter = theme::list_gutter() * scale;
        let list = theme::message_list_width(DEFAULT_LIST_WIDTH).to_pixels(window.rem_size());
        let top_bar = h_flex()
            .flex_none()
            .h(theme::header_height())
            .child(h_flex().flex_none().justify_center().w(rail).child(mark(
                theme::top_bar_mark_size(),
                cx.theme().radius * scale,
                cx,
            )))
            .child(self.search(window, cx).ml(gutter).w(list - gutter * 2.));
        v_flex()
            .size_full()
            .text_role(TextRole::List)
            .text_color(cx.theme().foreground)
            .child(top_bar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(sidebar(window, cx).w(rail))
                    .child(self.list(gutter, window, cx).w(list))
                    .child(reader(window, cx).ml(gutter).rounded_br(self.corner)),
            )
    }
}

impl MailWindow {
    fn search(&self, window: &Window, cx: &App) -> Div {
        let theme = cx.theme();
        let space = theme::spacing(window, cx);
        h_flex()
            .flex_none()
            .h(theme::control_height())
            .px(space.md)
            .gap(space.sm)
            .rounded(theme::field_radius() * theme::drawn_at(window, cx))
            .bg(theme.muted)
            .text_color(theme.muted_foreground)
            .child(Icon::new(IconName::Search).small())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(text!("search.placeholder")),
            )
            .when(self.show_keys, |field| field.child(Kbd::label("/")))
    }

    fn list(&self, gutter: Pixels, window: &Window, cx: &App) -> Div {
        let theme = cx.theme();
        let space = theme::spacing(window, cx);
        let unread = LETTERS
            .iter()
            .flat_map(|(_, letters)| *letters)
            .filter(|letter| letter.unread)
            .count();
        let header = h_flex()
            .flex_none()
            .items_start()
            .h(theme::list_header_height())
            .pt(space.md)
            .pl(theme::list_text_inset())
            .pr(space.lg)
            .child(
                v_flex()
                    .flex_1()
                    .child(div().text_role(TextRole::PaneTitle).child(text!("mailbox.inbox")))
                    .child(
                        div()
                            .text_role(TextRole::Chrome)
                            .text_color(theme.muted_foreground)
                            .child(text!(
                                "list.count_updated",
                                count = plural!("list.unread", unread),
                                at = "08:52"
                            )),
                    ),
            )
            .child(
                h_flex()
                    .h(TextRole::PaneTitle.line_height())
                    .child(Icon::new(IconName::Ellipsis)),
            );
        let days = LETTERS.iter().scan(0, |first, (day, letters)| {
            let from = *first;
            *first += letters.len();
            Some((from, *day, *letters))
        });
        v_flex()
            .flex_none()
            .child(header)
            .child(tabs(gutter, window, cx))
            .children(days.map(|(from, day, letters)| {
                v_flex()
                    .flex_none()
                    .px(gutter)
                    .child(day_heading(heading(day), space.sm, theme))
                    .children(letters.iter().zip(from..).map(|(letter, at)| {
                        div()
                            .id(("picture-letter", at))
                            .test_support()
                            .child(self.row(letter).cursor(at == 0))
                    }))
            }))
    }

    fn row(&self, letter: &Letter) -> MessageRow {
        MessageRow::new(letter.sender, letter.subject, letter.time)
            .address(letter.address)
            .snippet(letter.snippet)
            .count(letter.count)
            .unread(letter.unread)
            .flagged(letter.flagged)
            .density(self.density)
    }
}

/// The sidebar as its icons, with the Inbox shown.
fn sidebar(window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let space = theme::spacing(window, cx);
    let scale = theme::drawn_at(window, cx);
    let button = |height| {
        h_flex()
            .flex_none()
            .justify_center()
            .w(theme::sidebar_row_height())
            .h(height)
    };
    let compose = button(theme::form_control_height())
        .rounded(theme::field_radius() * scale)
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_color(theme.primary)
        .child(Icon::new(IconName::SquarePen));
    let mailboxes = [
        IconName::Inbox,
        IconName::AlarmClock,
        IconName::CalendarClock,
        IconName::Send,
        IconName::FilePen,
        IconName::Archive,
        IconName::OctagonAlert,
        IconName::Trash,
    ];
    v_flex()
        .flex_none()
        .items_center()
        .pt(space.sm)
        .text_color(theme.muted_foreground)
        .child(compose.mb(space.md + space.lg))
        .children(mailboxes.into_iter().enumerate().map(|(at, icon)| {
            button(theme::sidebar_row_height())
                .when(at == 0, |row| {
                    row.rounded(theme.radius * scale)
                        .bg(theme::selected_fill(theme))
                        .text_color(theme.primary)
                })
                .child(Icon::new(icon))
        }))
}

/// A day of [`LETTERS`] as the list heads it.
fn heading(day: Date) -> String {
    format::day_seen(day, Some(LETTERS_READ))
}

/// The tabs over the Inbox, by the names they come with.
fn tabs(gutter: Pixels, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let tab = |name: SharedString, shown| {
        h_flex()
            .relative()
            .h_full()
            .px(theme::tab_padding())
            .child(tab_name(name, shown))
    };
    let shown = tab(category_label(Category::Primary), true)
        .text_color(theme.foreground)
        .child(tab_underline(theme));
    let more = tab(plural!("tabs.more", 3), false)
        .gap(theme::spacing(window, cx).xs)
        .child(Icon::new(IconName::ChevronDown).size(theme::tab_arrow_size()));
    h_flex()
        .flex_none()
        .h(theme::tab_strip_height())
        .pl(theme::list_text_inset() - theme::tab_padding())
        .pr(gutter * 2.)
        .text_color(theme.muted_foreground)
        .child(shown)
        .child(tab(category_label(Category::Updates), false))
        .child(more)
        .child(h_flex().flex_1().justify_end().child(Icon::new(IconName::Plus)))
}

/// The sheet with the first letter open under its toolbar. What it holds keeps its width, so its lines
/// run on past the edge.
fn reader(window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let space = theme::spacing(window, cx);
    let scale = theme::drawn_at(window, cx);
    let button = |id, icon, label, action: &dyn gpui_kit::Action| {
        ToolbarButton::new(id, icon, label, action, WINDOW_KEY_CONTEXT).pictured()
    };
    let toolbar = h_flex()
        .flex_none()
        .h(theme::header_height())
        .px(theme::toolbar_inset() * scale)
        .gap(space.xs)
        .child(button(
            "archive",
            IconName::Archive,
            text!("action.archive"),
            &Archive,
        ))
        .child(button("delete", IconName::Trash, text!("action.delete"), &Delete))
        .child(button("junk", IconName::OctagonAlert, text!("action.junk"), &Junk).icon_only(true))
        .child(toolbar_rule(space.xs))
        .child(button(
            "snooze",
            IconName::AlarmClock,
            text!("action.snooze"),
            &Snooze,
        ))
        .child(button(
            "move",
            IconName::FolderInput,
            text!("toolbar.move"),
            &MoveTo,
        ))
        .child(toolbar_rule(space.xs))
        .child(button(
            "read",
            IconName::Mail,
            text!("toolbar.mark_unread"),
            &ToggleRead,
        ));
    let header = LETTERS[0].1.first().map(|letter| {
        ReaderHeader::new(letter.subject, letter.sender, letter.time)
            .address(letter.address)
            .recipients(text!("message.to", names = text!("message.me")))
            .trust(Trust {
                encrypted: true,
                signature: Signature::Verified(letter.sender.into()),
                subject_signed: true,
                ..Trust::default()
            })
    });
    v_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .bg(theme.background)
        .border_t_1()
        .border_l_1()
        .border_color(theme.border)
        .rounded_tl(theme::sheet_radius() * scale)
        .child(
            v_flex()
                .flex_none()
                .w(theme::reader_column_width())
                .child(toolbar)
                .child(
                    v_flex()
                        .px(theme::reader_inset())
                        .pt(space.lg + space.xs)
                        .gap(space.xl)
                        .children(header)
                        .child(
                            v_flex()
                                .max_w(theme::reader_text_width())
                                .gap(space.md)
                                .text_role(TextRole::Reader)
                                .children(OPEN_LETTER),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Context, Render, TestAppContext, WindowOptions};

    use super::*;
    use crate::texts::tests::in_russian;

    #[test]
    fn the_days_in_the_picture_are_in_the_language_in_use() {
        let headings = || LETTERS.map(|(day, _)| heading(day));
        assert_eq!(headings(), ["Today", "Yesterday", "Tuesday 22 December"]);
        in_russian();
        assert_eq!(headings(), ["Сегодня", "Вчера", "Вторник, 22\u{a0}декабря"]);
    }

    struct Picture(Settings);

    impl Render for Picture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(mail_picture(&self.0, false, cx))
        }
    }

    #[gpui_kit::test]
    async fn the_picture_is_whole_in_an_app_that_has_no_mail_store_or_network(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Picture(Settings::default()))
            })
        });
        let (window, _) = opening.await.expect("open a window with the picture alone");
        let letters: usize = LETTERS.iter().map(|(_, letters)| letters.len()).sum();
        let drawn = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (0..letters)
                    .filter(|at| window.try_find(("picture-letter", *at)).is_some())
                    .count()
            })
            .unwrap();
        assert_eq!(drawn, letters);
    }
}
