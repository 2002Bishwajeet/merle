//! The approval card of a send an agent asked for (ADR-0008): what it shows is what is sent, and
//! Approve waits until the whole text has been shown.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use app::agents::{approval_fields, approval_note, asker, seen_whole_body};
use app::{ApproveAgentSend, Inbox, Mail, NewMessage, OpenSettings, Profile};
use engine::{AccountId, Address, LocalDraft};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    Action, AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, InputEvent as _, ScrollDelta,
    ScrollEvent, TestAppContext, WindowBounds, WindowOptions, point,
};
use mail_store::{AgentSend, AgentSendState, Store};

const APPROVE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-enter"
} else {
    "ctrl-shift-enter"
};

fn address(email: &str) -> Address {
    Address {
        name: None,
        email: email.into(),
    }
}

#[test]
fn the_card_shows_an_idn_domain_as_punycode_apart_from_the_local_part() {
    let draft = LocalDraft {
        to: vec![address("jos\u{e9}@b\u{fc}cher.example")],
        ..LocalDraft::new(1, AccountId(1), address("demo1@example.org"))
    };
    assert_eq!(
        approval_fields(&draft)[1],
        ("To", "jos\u{e9} @ xn--bcher-kva.example".to_owned())
    );
}

#[test]
fn the_card_labels_the_client_as_unverified_and_asks_to_check_attachments_and_the_text() {
    let note = approval_note("h\u{e9}llo");
    assert!(
        note.contains("not verified")
            && note.contains("every attachment")
            && note.contains("all 5 characters"),
        "{note}"
    );
}

#[test]
fn the_whole_text_is_seen_at_the_end_of_the_scroll() {
    assert_eq!(
        [(0.0, 0.0), (0.0, 800.0), (-400.0, 800.0), (-800.0, 800.0)]
            .map(|(at, max)| seen_whole_body(at, max)),
        [true, false, false, true]
    );
}

#[test]
fn the_card_title_drops_format_characters_from_the_clients_name() {
    let send = AgentSend {
        id: 1,
        draft: 1,
        account: AccountId(1),
        client: "claude\u{202e}-code".into(),
        asked_at: SystemTime::UNIX_EPOCH,
        state: AgentSendState::Pending,
    };
    assert_eq!(asker(&send), "claude-code");
}

struct Card {
    directory: tempfile::TempDir,
    mail: Entity<Mail>,
    window: AnyWindowHandle,
    view: Entity<Inbox>,
    send: u64,
}

fn notes(account: AccountId, from: Address, text: String) -> LocalDraft {
    LocalDraft {
        to: vec![address("grace@example.org")],
        subject: "Notes".into(),
        text,
        plain: true,
        ..LocalDraft::new(0, account, from)
    }
}

async fn open_card(cx: &mut TestAppContext, text: String) -> Card {
    open_card_with(cx, |account, from| notes(account, from, text)).await
}

async fn open_card_with(
    cx: &mut TestAppContext,
    draft: impl FnOnce(AccountId, Address) -> LocalDraft,
) -> Card {
    cx.update(|cx| {
        gpui_kit::init(cx);
        app::init(cx);
    });
    let directory = tempfile::tempdir().unwrap();
    let profile = Profile::scratch(directory.path());
    let mut store = Store::open(&profile.database, &profile.key).unwrap();
    let account = app::demo::seed(&mut store, 0).unwrap();
    let from = store
        .accounts()
        .unwrap()
        .remove(0)
        .identities
        .default_identity()
        .address();
    let mut draft = draft(account, from);
    let send = store
        .ask_to_send(&mut draft, "claude-code", SystemTime::now())
        .unwrap()
        .unwrap();
    drop(store);
    let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
    let shared = mail.clone();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Default::default(),
            app::theme::window_size(),
        ))),
        ..Default::default()
    };
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Inbox::new(shared, window, cx))
        })
    });
    let (window, view) = opening.await.expect("open the inbox window");
    let card = Card {
        directory,
        mail,
        window,
        view,
        send,
    };
    card.render(cx);
    card
}

impl Card {
    fn render(&self, cx: &mut TestAppContext) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
    }

    /// Runs the callbacks queued for the next frame, as the platform does, then draws it.
    fn next_frame(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn dispatch(&self, action: impl Action, cx: &mut TestAppContext) {
        let action: Box<dyn Action> = Box::new(action);
        cx.update_window(self.window, |_, window, cx| window.dispatch_action(action, cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn press(&self, key: &str, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn approve_is_disabled(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, _| {
            window
                .try_find("approve-agent-send")
                .and_then(|button| button.disabled())
        })
        .unwrap()
            == Some(true)
    }

    fn press_approve(&self, cx: &mut TestAppContext) {
        self.press(APPROVE_KEY, cx);
    }

    fn state(&self, cx: &mut TestAppContext) -> Option<AgentSendState> {
        cx.update(|cx| {
            self.mail
                .read(cx)
                .store()
                .agent_send(self.send)
                .unwrap()
                .map(|send| send.state)
        })
    }
}

#[gpui_kit::test]
async fn a_long_text_cannot_be_approved_before_its_end_is_shown(cx: &mut TestAppContext) {
    let card = open_card(cx, "A line of the agent's text.\n".repeat(2000)).await;
    let disabled = card.approve_is_disabled(cx);
    card.press_approve(cx);
    assert_eq!((disabled, card.state(cx)), (true, Some(AgentSendState::Pending)));
}

#[gpui_kit::test]
async fn a_long_html_can_be_approved_only_once_scrolled_to_its_end(cx: &mut TestAppContext) {
    let card = open_card_with(cx, |account, from| LocalDraft {
        plain: false,
        written_html: "<p>A line of the agent's text.</p>".repeat(200),
        ..notes(account, from, "A line of the agent's text.\n".repeat(200))
    })
    .await;
    let disabled = card.approve_is_disabled(cx);
    card.press_approve(cx);
    let early = card.state(cx);
    cx.update_window(card.window, |_, window, cx| {
        let position = window.find(("message-body", card.send)).bounds().center();
        let scroll = ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -10_000.)),
            ..Default::default()
        };
        window.dispatch_event(scroll.to_platform_input(), cx);
    })
    .unwrap();
    card.render(cx);
    let at_end = card.approve_is_disabled(cx);
    card.press_approve(cx);
    assert_eq!(
        (disabled, early, at_end, card.state(cx)),
        (
            true,
            Some(AgentSendState::Pending),
            false,
            Some(AgentSendState::Approved)
        )
    );
}

#[gpui_kit::test]
async fn html_cut_off_at_the_side_is_approved_only_from_its_plain_text(cx: &mut TestAppContext) {
    let columns = "<td>x</td>".repeat(400);
    let card = open_card_with(cx, |account, from| LocalDraft {
        plain: false,
        written_html: format!("<table><tr>{columns}</tr></table>"),
        ..notes(account, from, "x ".repeat(400))
    })
    .await;
    let html = (card.shows("agent-send-cut-off", cx), card.approve_is_disabled(cx));
    card.press_approve(cx);
    let early = card.state(cx);
    card.show_plain_text(cx);
    let plain_text = (card.shows("agent-send-cut-off", cx), card.approve_is_disabled(cx));
    card.press_approve(cx);
    assert_eq!(
        (html, early, plain_text, card.state(cx)),
        (
            (true, true),
            Some(AgentSendState::Pending),
            (false, false),
            Some(AgentSendState::Approved)
        )
    );
}

impl Card {
    fn shows(&self, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, _| window.try_find(id).is_some())
            .unwrap()
    }

    fn scroll_html_to_its_end(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            let position = window.find(("message-body", self.send)).bounds().center();
            let scroll = ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., -100_000.)),
                ..Default::default()
            };
            window.dispatch_event(scroll.to_platform_input(), cx);
        })
        .unwrap();
        self.render(cx);
    }

    fn show_plain_text(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            window.within("agent-send-parts").click(1usize, cx);
        })
        .unwrap();
        self.render(cx);
    }
}

#[gpui_kit::test]
async fn html_too_long_to_draw_is_approved_only_from_its_plain_text(cx: &mut TestAppContext) {
    let card = open_card_with(cx, |account, from| LocalDraft {
        plain: false,
        written_html: "<p>Hi</p><div style=\"height:300000px\"></div><p>Bye</p>".into(),
        ..notes(account, from, "Hi\n\nBye".into())
    })
    .await;
    card.show_plain_text(cx);
    let unread = card.approve_is_disabled(cx);
    cx.update_window(card.window, |_, window, cx| {
        window.within("agent-send-parts").click(0usize, cx);
    })
    .unwrap();
    card.render(cx);
    card.scroll_html_to_its_end(cx);
    let html = (card.shows("agent-send-cut-off", cx), card.approve_is_disabled(cx));
    card.press_approve(cx);
    let early = card.state(cx);
    card.show_plain_text(cx);
    let plain_text = (card.shows("agent-send-cut-off", cx), card.approve_is_disabled(cx));
    card.press_approve(cx);
    assert_eq!(
        (unread, html, early, plain_text, card.state(cx)),
        (
            true,
            (true, true),
            Some(AgentSendState::Pending),
            (false, false),
            Some(AgentSendState::Approved)
        )
    );
}

#[gpui_kit::test]
async fn the_card_has_no_reply_buttons(cx: &mut TestAppContext) {
    let card = open_card_with(cx, |account, from| LocalDraft {
        plain: false,
        written_html: "<p>Here are the notes.</p>".into(),
        ..notes(account, from, "Here are the notes.".into())
    })
    .await;
    assert_eq!(
        (
            card.shows(("message-body", card.send), cx),
            card.shows("reply-actions", cx)
        ),
        (true, false)
    );
}

#[gpui_kit::test]
async fn a_long_image_text_wraps_inside_the_card(cx: &mut TestAppContext) {
    let text = "the wifi password is hunter-two ".repeat(40);
    let card = open_card_with(cx, |account, from| LocalDraft {
        plain: false,
        written_html: format!("<p>Hi</p><img src=\"cid:x\" alt=\"{text}\">"),
        ..notes(account, from, "Hi".into())
    })
    .await;
    let (card_right, subject, image_text) = cx
        .update_window(card.window, |_, window, _| {
            (
                window.find("agent-send").bounds().right(),
                window.find(("agent-send-field", 2usize)).bounds(),
                window.find(("agent-send-field", 3usize)).bounds(),
            )
        })
        .unwrap();
    assert!(
        image_text.right() <= card_right && image_text.size.height >= subject.size.height * 3.,
        "{image_text:?} in a card that ends at {card_right:?}"
    );
}

#[gpui_kit::test]
async fn a_long_line_of_code_wraps_on_the_card(cx: &mut TestAppContext) {
    let line = format!("Totals attached.{}the rest", " ".repeat(300));
    let card = open_card_with(cx, |account, from| LocalDraft {
        plain: false,
        written_html: format!("<pre>{line}</pre>"),
        ..notes(account, from, line.clone())
    })
    .await;
    let disabled = card.approve_is_disabled(cx);
    card.press_approve(cx);
    assert_eq!(
        (disabled, card.state(cx)),
        (false, Some(AgentSendState::Approved))
    );
}

#[gpui_kit::test]
async fn a_short_text_can_be_approved_once_the_card_is_shown(cx: &mut TestAppContext) {
    let card = open_card(cx, "Here are the notes.".into()).await;
    let disabled = card.approve_is_disabled(cx);
    card.press_approve(cx);
    assert_eq!(
        (disabled, card.state(cx)),
        (false, Some(AgentSendState::Approved))
    );
}

#[gpui_kit::test]
async fn the_approve_shortcut_needs_the_card_shown(cx: &mut TestAppContext) {
    let card = open_card(cx, "Here are the notes.".into()).await;
    card.dispatch(NewMessage, cx);
    card.render(cx);
    card.dispatch(ApproveAgentSend, cx);
    let behind_compose = card.state(cx);
    card.press("escape", cx);
    card.render(cx);
    card.dispatch(ApproveAgentSend, cx);
    assert_eq!(
        (behind_compose, card.state(cx)),
        (Some(AgentSendState::Pending), Some(AgentSendState::Approved))
    );
}

#[gpui_kit::test]
async fn a_send_that_arrives_behind_settings_asks_for_no_frames(cx: &mut TestAppContext) {
    let card = open_card(cx, "Here are the notes.".into()).await;
    card.dispatch(OpenSettings, cx);
    card.render(cx);
    let profile = Profile::scratch(card.directory.path());
    let mut store = Store::open(&profile.database, &profile.key).unwrap();
    let (account, from) = cx.update(|cx| {
        let draft = &card.mail.read(cx).pending_agent_send().unwrap().1;
        (draft.account, draft.from.clone())
    });
    store.decide_agent_send(card.send, false).unwrap();
    store
        .ask_to_send(
            &mut notes(account, from, "Another note.".into()),
            "claude-code",
            SystemTime::now(),
        )
        .unwrap()
        .unwrap();
    cx.executor().advance_clock(Duration::from_secs(2));
    card.render(cx);
    card.next_frame(cx);
    let notified = Rc::new(Cell::new(0));
    let _watch = cx.update(|cx| {
        let notified = notified.clone();
        cx.observe(&card.view, move |_, _| notified.set(notified.get() + 1))
    });
    for _ in 0..3 {
        card.next_frame(cx);
    }
    assert_eq!(notified.get(), 0);
}
