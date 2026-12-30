//! The keyboard sheet `?` opens (docs/DESIGN.md, "Keys"): the keys of the command table under four
//! headings, and `Show keys on buttons` at its foot.

use std::collections::BTreeMap;

use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, Keystroke, Modifiers, ParentElement as _, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div, point,
};

use crate::commands::{COMPONENT_KEYS, Group, Listed, commands};
use crate::components::muted_line;
use crate::mail::Mail;
use crate::reasons::said;
use crate::settings::controls::{Row, failed_line};
use crate::texts;
use crate::theme::{self, StyledText as _, TextRole};

const SHOW_KEYS: &str = "sheet-show-keys";

/// The headings of each column.
const COLUMNS: [&[(Group, &str)]; 3] = [
    &[
        (Group::MoveAround, "keyboard.move_around"),
        (Group::Anywhere, "keyboard.anywhere"),
    ],
    &[(Group::WithMessage, "keyboard.with_message")],
    &[(Group::Write, "keyboard.write")],
];

struct SheetRow {
    listed: Listed,
    keys: Vec<Keystroke>,
}

/// The sheet's rows, each under its heading in its place.
fn rows() -> Vec<SheetRow> {
    let commands = commands().into_iter().filter_map(|command| {
        let key = command.keys.first()?.keystrokes()[0].inner().clone();
        Some((command.listed?, key))
    });
    let components = COMPONENT_KEYS.into_iter().map(|(listed, chord)| {
        let key = Keystroke::parse(chord).expect("the table's chords parse");
        (listed, key)
    });
    let mut rows = BTreeMap::new();
    for (listed, key) in commands.chain(components) {
        let row = rows
            .entry((listed.group, listed.place))
            .or_insert_with(|| SheetRow {
                listed,
                keys: Vec::new(),
            });
        row.keys.push(key);
    }
    rows.into_values().collect()
}

/// A chip for each modifier of `key` and one for the key itself.
fn chips(key: &Keystroke) -> impl Iterator<Item = Kbd> {
    let held = [
        (key.modifiers.control, "ctrl"),
        (key.modifiers.alt, "alt"),
        (key.modifiers.shift, "shift"),
        (key.modifiers.platform, "cmd"),
    ];
    let held = held.into_iter().filter(|&(held, _)| held).map(|(_, name)| name);
    held.chain([key.key.as_str()]).map(|name| {
        Kbd::new(Keystroke {
            modifiers: Modifiers::default(),
            key: name.to_owned(),
            key_char: None,
        })
    })
}

/// Opens the sheet over the window, unless a dialog is already there. Closing it gives the focus back.
pub(crate) fn open(mail: Entity<Mail>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let sheet = cx.new(|cx| KeyboardSheet::new(mail, cx));
    let focus = sheet.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let space = cx.theme().spacing_tokens();
        let room = window.viewport_size().width - theme::keyboard_sheet_margin() * 2.;
        let width = theme::keyboard_sheet_width().to_pixels(window.rem_size());
        dialog
            .title(text!("keyboard.title"))
            .w(width.min(room))
            .p(space.xl)
            .centered()
            .child(sheet.clone())
    });
    focus.focus(window, cx);
}

struct KeyboardSheet {
    mail: Entity<Mail>,
    rows: Vec<SheetRow>,
    /// So that the arrow keys scroll the columns.
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Why the switch's last change wasn't saved.
    failed: Option<SharedString>,
    _mail_changes: Subscription,
}

impl KeyboardSheet {
    fn new(mail: Entity<Mail>, cx: &mut Context<Self>) -> Self {
        let _mail_changes = cx.observe(&mail, |_, _, cx| cx.notify());
        Self {
            mail,
            rows: rows(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            failed: None,
            _mail_changes,
        }
    }

    fn scroll_by_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let line = theme::control_height().to_pixels(window.rem_size());
        let page = self.scroll.bounds().size.height;
        let by = match event.keystroke.key.as_str() {
            "up" => line,
            "down" => -line,
            "pageup" => page,
            "pagedown" => -page,
            _ => return,
        };
        let at = self.scroll.offset();
        let lowest = -self.scroll.max_offset().y;
        let y = (at.y + by).min(Default::default()).max(lowest);
        self.scroll.set_offset(point(at.x, y));
        cx.stop_propagation();
        cx.notify();
    }

    fn show_keys(&mut self, on: bool, cx: &mut Context<Self>) {
        let saved = self.mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.show_keys = on, cx)
        });
        self.failed = saved
            .err()
            .map(|error| text!("settings.not_saved", error = said(error)));
        cx.notify();
    }

    fn foot(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = text!("appearance.show_keys");
        let switch = Switch::new(SHOW_KEYS)
            .small()
            .checked(self.mail.read(cx).settings().show_keys)
            .accessibility_label(name.clone())
            .on_click(cx.listener(|this, on: &bool, _, cx| this.show_keys(*on, cx)));
        let failed = self
            .failed
            .as_ref()
            .map(|reason| failed_line(SHOW_KEYS, reason, cx));
        div()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Row::new(name)
                    .note(muted_line(text!("appearance.show_keys_note"), cx))
                    .control(switch)
                    .failed(failed),
            )
    }
}

/// The text of a heading or a row. Each key is asked for by name, so that the check of the texts sees it.
fn sheet_text(key: &str) -> SharedString {
    match key {
        "keyboard.anywhere" => text!("keyboard.anywhere"),
        "keyboard.archive" => text!("keyboard.archive"),
        "keyboard.attach" => text!("keyboard.attach"),
        "keyboard.back" => text!("keyboard.back"),
        "keyboard.check_mail" => text!("keyboard.check_mail"),
        "keyboard.delete" => text!("keyboard.delete"),
        "keyboard.find" => text!("keyboard.find"),
        "keyboard.forward" => text!("keyboard.forward"),
        "keyboard.junk" => text!("keyboard.junk"),
        "keyboard.move" => text!("keyboard.move"),
        "keyboard.move_around" => text!("keyboard.move_around"),
        "keyboard.new_message" => text!("keyboard.new_message"),
        "keyboard.next_previous" => text!("keyboard.next_previous"),
        "keyboard.open" => text!("keyboard.open"),
        "keyboard.palette" => text!("keyboard.palette"),
        "keyboard.read" => text!("keyboard.read"),
        "keyboard.reply" => text!("keyboard.reply"),
        "keyboard.reply_all" => text!("keyboard.reply_all"),
        "keyboard.search" => text!("keyboard.search"),
        "keyboard.send" => text!("keyboard.send"),
        "keyboard.settings" => text!("keyboard.settings"),
        "keyboard.snooze" => text!("keyboard.snooze"),
        "keyboard.star" => text!("keyboard.star"),
        "keyboard.this_sheet" => text!("keyboard.this_sheet"),
        "keyboard.undo" => text!("keyboard.undo"),
        "keyboard.with_message" => text!("keyboard.with_message"),
        "keyboard.write" => text!("keyboard.write"),
        _ => texts::text(key),
    }
}

/// A heading and its rows.
fn section(group: Group, heading: &str, rows: &[SheetRow], cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let heading = sheet_text(heading);
    let rows = rows.iter().filter(|row| row.listed.group == group).map(|row| {
        let label = sheet_text(row.listed.label);
        let spoken: Vec<_> = row.keys.iter().map(Kbd::format).collect();
        h_flex()
            .id(SharedString::from(format!("keyboard-row/{}", row.listed.label)))
            .test_support()
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("{label}: {}", spoken.join(" "))))
            .w_full()
            .min_h(theme::control_height())
            .flex_wrap()
            .justify_between()
            .gap_x(space.sm)
            .child(div().text_role(TextRole::List).child(label))
            .child(
                h_flex()
                    .flex_none()
                    .ml_auto()
                    .gap(space.xs)
                    .children(row.keys.iter().flat_map(chips)),
            )
    });
    v_flex()
        .w_full()
        .child(
            div()
                .id(SharedString::from(format!("keyboard-heading/{}", heading)))
                .test_support()
                .role(Role::Heading)
                .aria_label(heading.clone())
                .text_role(TextRole::Label)
                .text_color(theme.muted_foreground)
                .pb(space.xs)
                .child(heading),
        )
        .children(rows)
}

impl Render for KeyboardSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        let height = theme::keyboard_sheet_height(window.viewport_size().height, space.xl, window.rem_size());
        let columns: Vec<AnyElement> = COLUMNS
            .iter()
            .map(|headings| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space.lg)
                    .children(
                        headings
                            .iter()
                            .map(|&(group, heading)| section(group, heading, &self.rows, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("keyboard-sheet")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::scroll_by_key))
            .w_full()
            .max_h(height)
            .gap(space.lg)
            .child(
                div()
                    .id("keyboard-columns")
                    .test_support()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(h_flex().w_full().items_start().gap(space.xl).children(columns)),
            )
            .child(self.foot(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use engine::TextSize;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Pixels, TestAppContext, px, size};

    use super::*;
    use crate::inbox::tests::{Demo, click};
    use crate::keys;

    #[test]
    fn every_bound_listed_command_is_in_the_sheet_once_with_its_key() {
        let rows = rows();
        let mut listed_commands = 0;
        for command in commands() {
            let Some(listed) = command.listed else { continue };
            let binding = command.keys.first().expect("a listed command is bound");
            let key = binding.keystrokes()[0].inner();
            let found: Vec<_> = rows.iter().filter(|row| row.listed == listed).collect();
            assert_eq!(found.len(), 1, "{}", listed.label);
            let shown = found[0].keys.iter().filter(|&shown| shown == key).count();
            assert_eq!(shown, 1, "{}", command.action.name());
            listed_commands += 1;
        }
        let shown: usize = rows.iter().map(|row| row.keys.len()).sum();
        assert_eq!(shown, listed_commands + COMPONENT_KEYS.len());
        assert!(
            rows.iter().all(|row| texts::known(row.listed.label).is_some()),
            "every row has a text"
        );
    }

    #[test]
    fn the_sheet_lists_the_rows_of_the_picture() {
        let rows = rows();
        let under = |group| -> Vec<SharedString> {
            let rows = rows.iter().filter(|row| row.listed.group == group);
            rows.map(|row| texts::text(row.listed.label)).collect()
        };
        assert_eq!(
            under(Group::MoveAround),
            [
                "Next, previous message",
                "Open",
                "Back to the list",
                "Search",
                "Find in this message"
            ]
        );
        assert_eq!(
            under(Group::Anywhere),
            ["Find any action", "Settings", "Check for new mail", "This sheet"]
        );
        assert_eq!(
            under(Group::WithMessage),
            [
                "Archive",
                "Delete",
                "Junk",
                "Snooze",
                "Move",
                "Star",
                "Mark read or unread",
                "Undo"
            ]
        );
        assert_eq!(
            under(Group::Write),
            [
                "New message",
                "Reply",
                "Reply all",
                "Forward",
                "Send",
                "Attach files"
            ]
        );
    }

    /// Whether the sheet is up.
    fn shown(demo: &Demo, cx: &mut TestAppContext) -> bool {
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("keyboard-sheet").is_some()
        })
        .unwrap()
    }

    fn focused(demo: &Demo, cx: &mut TestAppContext) -> Option<FocusHandle> {
        cx.update_window(demo.window, |_, window, cx| window.focused(cx))
            .unwrap()
    }

    /// Past the dialog's entrance.
    fn settle(demo: &Demo, cx: &mut TestAppContext) {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(demo.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    #[gpui_kit::test]
    async fn question_mark_opens_the_sheet_from_the_list_the_reader_and_settings(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        let mut opened = Vec::new();
        demo.press(cx, "j");
        for keys in [&[] as &[&str], &["enter"], &["escape", keys::SETTINGS]] {
            for key in keys {
                demo.press(cx, key);
            }
            demo.press(cx, "?");
            opened.push(shown(&demo, cx));
            demo.press(cx, "escape");
            settle(&demo, cx);
        }
        assert_eq!(opened, [true, true, true]);
    }

    #[gpui_kit::test]
    async fn question_mark_in_a_text_field_types_a_question_mark(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        demo.press(cx, "/");
        demo.press(cx, "?");
        let over_search = shown(&demo, cx);
        demo.press(cx, "escape");
        demo.press(cx, "c");
        for field in ["compose-subject", "compose-body"] {
            click(&demo, cx, field);
            demo.press(cx, "?");
        }
        let over_compose = shown(&demo, cx);
        let draft = cx.update(|cx| {
            let compose = demo.inbox.read(cx).compose().expect("a message is being written");
            compose.read(cx).draft(cx)
        });
        assert_eq!(
            (
                over_search,
                over_compose,
                draft.subject.as_str(),
                draft.text.as_str()
            ),
            (false, false, "?", "?")
        );
    }

    #[gpui_kit::test]
    async fn the_palette_opens_the_sheet_as_keyboard(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 1).await;
        demo.press(cx, keys::PALETTE);
        cx.update_window(demo.window, |_, window, cx| window.input("Keyboard", cx))
            .unwrap();
        cx.run_until_parked();
        demo.press(cx, "enter");
        assert!(shown(&demo, cx));
    }

    #[gpui_kit::test]
    async fn show_keys_saves_at_once_and_a_failed_save_puts_it_back_and_says_why(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 1).await;
        demo.press(cx, "?");
        settle(&demo, cx);
        let stored = |cx: &mut TestAppContext| cx.update(|cx| demo.mail.read(cx).settings().show_keys);
        click(&demo, cx, SHOW_KEYS);
        let saved = stored(cx);
        cx.update(|cx| demo.mail.read(cx).store().refuse_writes());
        click(&demo, cx, SHOW_KEYS);
        let (reason, checked) = cx
            .update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                let reason = window.find(format!("failed/{SHOW_KEYS}"));
                (
                    reason.label().unwrap_or_default().to_owned(),
                    window.find(SHOW_KEYS).checked(),
                )
            })
            .unwrap();
        assert_eq!((saved, stored(cx), checked), (true, true, Some(true)));
        assert!(reason.starts_with("Not saved: "), "{reason}");
    }

    #[gpui_kit::test]
    async fn esc_and_the_close_button_close_it_and_give_the_focus_back(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 3).await;
        demo.press(cx, "j");
        for from in [None, Some(keys::SETTINGS)] {
            if let Some(key) = from {
                demo.press(cx, key);
            }
            let before = focused(&demo, cx);
            demo.press(cx, "?");
            settle(&demo, cx);
            demo.press(cx, "escape");
            settle(&demo, cx);
            let after_esc = (shown(&demo, cx), focused(&demo, cx) == before);
            demo.press(cx, "?");
            settle(&demo, cx);
            click(&demo, cx, "close");
            settle(&demo, cx);
            let after_close = (shown(&demo, cx), focused(&demo, cx) == before);
            assert_eq!(
                (after_esc, after_close),
                ((false, true), (false, true)),
                "{from:?}"
            );
        }
    }

    #[gpui_kit::test]
    async fn at_900_by_700_it_stays_32_px_inside_the_window_and_scrolls_with_larger_text(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 1).await;
        let mut seen = Vec::new();
        // The last is lower than the sheet with larger text needs.
        for (text_size, height) in [
            (TextSize::Default, 700.),
            (TextSize::Largest, 700.),
            (TextSize::Largest, 520.),
        ] {
            let window = size(theme::narrow_window_size().width, px(height));
            cx.simulate_window_resize(demo.window, window);
            demo.mail.update(cx, |mail, cx| {
                mail.change_settings(|settings| settings.text_size = text_size, cx)
                    .unwrap();
            });
            cx.run_until_parked();
            demo.press(cx, "?");
            settle(&demo, cx);
            let row = |cx: &mut TestAppContext| -> Pixels {
                cx.update_window(demo.window, |_, window, cx| {
                    window.render_frame(cx);
                    window
                        .find("keyboard-row/keyboard.next_previous")
                        .bounds()
                        .origin
                        .y
                })
                .unwrap()
            };
            let surface = cx
                .update_window(demo.window, |_, window, _| window.find("surface").bounds())
                .unwrap();
            let at = row(cx);
            demo.press(cx, "pagedown");
            let scrolled = row(cx) < at;
            // Half a pixel of rounding.
            let margin = theme::keyboard_sheet_margin() * (63. / 64.);
            let inside = surface.origin.x >= margin
                && surface.origin.y >= margin
                && surface.right() <= window.width - margin
                && surface.bottom() <= window.height - margin;
            seen.push((inside, scrolled));
            demo.press(cx, "escape");
            settle(&demo, cx);
        }
        assert_eq!(seen, [(true, false), (true, false), (true, true)]);
    }
}
