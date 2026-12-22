//! The approval card of a send an agent asked for (ADR-0008): what it shows is what is sent, and
//! Approve waits until the whole text has been shown.

use std::time::SystemTime;

use app::agents::{approval_fields, approval_note, asker, seen_whole_body};
use app::{Inbox, Mail, Profile};
use engine::{AccountId, Address, LocalDraft};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions,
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
fn the_card_labels_the_client_as_unverified_and_counts_the_text() {
    let note = approval_note("h\u{e9}llo");
    assert!(
        note.contains("not verified") && note.contains("all 5 characters"),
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
    _directory: tempfile::TempDir,
    mail: Entity<Mail>,
    window: AnyWindowHandle,
    send: u64,
}

async fn open_card(cx: &mut TestAppContext, text: String) -> Card {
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
    let mut draft = LocalDraft {
        to: vec![address("grace@example.org")],
        subject: "Notes".into(),
        text,
        plain: true,
        ..LocalDraft::new(0, account, from)
    };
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
    let (window, _) = opening.await.expect("open the inbox window");
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
    Card {
        _directory: directory,
        mail,
        window,
        send,
    }
}

impl Card {
    fn approve_is_disabled(&self, cx: &mut TestAppContext) -> Option<bool> {
        cx.update_window(self.window, |_, window, _| {
            window
                .try_find("approve-agent-send")
                .and_then(|button| button.disabled())
        })
        .unwrap()
    }

    fn press_approve(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| window.press(APPROVE_KEY, cx))
            .unwrap();
        cx.run_until_parked();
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
    assert_eq!(
        (disabled, card.state(cx)),
        (Some(true), Some(AgentSendState::Pending))
    );
}

#[gpui_kit::test]
async fn a_short_text_can_be_approved_once_the_card_is_shown(cx: &mut TestAppContext) {
    let card = open_card(cx, "Here are the notes.".into()).await;
    let disabled = card.approve_is_disabled(cx);
    card.press_approve(cx);
    assert_eq!(
        (disabled, card.state(cx)),
        (Some(false), Some(AgentSendState::Approved))
    );
}
