//! The panel a new message is written in (docs/DESIGN.md, "Compose"): it floats over the window, so
//! the message beside it stays readable. Here are its place and size, its top strip, and Large, the
//! same message over a scrim in the middle of the window.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::{
    Animation, AnimationExt as _, App, Bounds, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, ease_out_quint, point, size,
};

use crate::components::{Hint, Hinted as _};
use crate::compose::{self, Close, Compose};
use crate::theme::{self, StyledText as _, TextRole};

/// Where the panel stands in `window`: at the bottom left over the sidebar and the list, at the
/// bottom right where one pane is shown, or in Large in the middle.
pub(crate) fn place(window: &Window, large: bool) -> Bounds<Pixels> {
    let (viewport, rem_size) = (window.viewport_size(), window.rem_size());
    let one_pane = theme::one_pane(window);
    let (most, inset) = if large {
        (theme::compose_large_size(), theme::compose_large_inset())
    } else {
        (
            theme::compose_panel_size(one_pane),
            theme::compose_panel_inset(one_pane),
        )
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
    let origin = if large {
        point(spare.width / 2., spare.height / 2.)
    } else if one_pane {
        point(spare.width - inset.width, spare.height - inset.height)
    } else {
        point(inset.width, spare.height - inset.height)
    };
    Bounds::new(origin, panel)
}

/// Draws `compose` over `shell`, at `place`.
pub(crate) fn over<E: ParentElement>(
    shell: E,
    compose: &Entity<Compose>,
    place: Bounds<Pixels>,
    cx: &App,
) -> E {
    let theme = cx.theme();
    let message = compose.read(cx);
    let scrim = message.is_large().then(|| {
        div()
            .id("compose-scrim")
            .absolute()
            .inset_0()
            .bg(theme::scrim(theme))
            .occlude()
    });
    let panel = div()
        .id("compose-panel")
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
        .child(compose.clone());
    let panel = if message.rises() {
        let (rise, duration) = theme::compose_panel_rise();
        let top = place.top();
        panel
            .with_animation(
                ("compose-rises", message.draft_id()),
                Animation::new(duration).with_easing(ease_out_quint()),
                move |panel, shown| panel.opacity(shown).top(top + rise * (1. - shown)),
            )
            .into_any_element()
    } else {
        panel.into_any_element()
    };
    shell.children(scrim).child(panel)
}

/// The panel's top strip: the message's `name`, then Large, or the way back from it, and Close.
pub(crate) fn strip(name: SharedString, large: bool, cx: &mut Context<Compose>) -> impl IntoElement {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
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
    let close = text!("compose.close");
    h_flex()
        .id("compose-strip")
        .test_support()
        .flex_none()
        .h(theme::compose_strip_height())
        .pl(space.xl)
        .pr(space.lg)
        .gap(space.xs)
        .bg(theme.muted)
        .rounded_t(theme::sheet_radius() - theme::hairline())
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
        .child(
            button("compose-large", icon, resize.clone())
                .hint(by_escape(resize, large), cx)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_large(window, cx))),
        )
        .child(
            button("compose-close", IconName::Close, close.clone())
                .hint(by_escape(close, !large), cx)
                .on_click(cx.listener(|this, _, window, cx| this.ask_close(window, cx))),
        )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use engine::{AccountId, LocalDraft, MailboxRole, MessageId};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, ClipboardItem, Focusable as _, Point, ScrollDelta, Size,
        TestAppContext, WindowBounds, WindowOptions, px,
    };
    use mail_store::Store;

    use super::*;
    use crate::inbox::{COPY_KEY, ImportMail, Inbox, LocalView, OpenSettings};
    use crate::keys;
    use crate::mail::Mail;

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

        fn click(&self, cx: &mut TestAppContext, id: &'static str) {
            self.act(cx, |window, cx| window.click(id, cx));
        }

        fn write(&self, cx: &mut TestAppContext, text: &str) {
            self.act(cx, |window, cx| window.input(text, cx));
        }

        fn draft(&self, cx: &mut TestAppContext) -> Option<LocalDraft> {
            cx.update(|cx| Some(self.inbox.read(cx).compose()?.read(cx).draft(cx)))
        }

        fn text(&self, cx: &mut TestAppContext) -> Option<String> {
            self.draft(cx).map(|draft| draft.text)
        }

        fn shown(&self, cx: &mut TestAppContext) -> Option<MessageId> {
            cx.update(|cx| {
                let inbox = self.inbox.read(cx);
                inbox.reader().read(cx).shown().map(|(_, message)| message)
            })
        }

        fn bounds(&self, cx: &mut TestAppContext, id: &'static str) -> Option<Bounds<Pixels>> {
            self.act(cx, |window, cx| {
                window.render_frame(cx);
                window.try_find(id).map(|found| found.bounds())
            })
        }

        fn is_open(&self, cx: &mut TestAppContext) -> bool {
            self.bounds(cx, "compose-panel").is_some()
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
                } else {
                    "list"
                }
            })
        }
    }

    const PASTE_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    };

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
        for by_escape in [true, false] {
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
            assert_eq!(kept.map(|draft| draft.text).as_deref(), Some("See you at nine"));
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
        opened.press(cx, &[keys::UNDO]);
        let undone = opened.text(cx).expect("open");
        assert!(
            undone.len() < text.len() + "The end.".len(),
            "{} left",
            undone.len()
        );
        assert!(text.starts_with(&undone));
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
}
