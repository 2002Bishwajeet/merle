use std::time::{Duration, SystemTime};

use app::{BodyView, Inbox, Mail, MailEvent, Profile, Reader};
use engine::{
    AccountId, Address, Density, Envelope, FlagUpdate, Flags, Identity, MailKey, MailboxId, MailboxRole,
    MessageId, MessageSummary, Query, Uid,
};
use gpui_kit::base::test_support::texts;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::test::{ElementSnapshot, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Background, Bounds, ElementId, Entity, Keystroke, Modifiers, Role,
    ScaledPixels, ScrollDelta, SharedString, TestAppContext, Window, WindowBounds, WindowOptions, point, px,
    size,
};
use mail_store::{Order, Store, ThreadRow};
use tempfile::TempDir;

/// Generated messages under the five newsletters.
const GENERATED: usize = 20;
/// Stored ids, which name the reader's elements: the generated messages are stored newest first,
/// then the newsletters.
const NEWEST_GENERATED: u64 = 1;
const NEWEST_NEWSLETTER: u64 = GENERATED as u64 + 1;
/// The most messages a search lists.
const SEARCH_RESULTS: usize = 200;

struct Opened {
    directory: TempDir,
    window: AnyWindowHandle,
    inbox: Entity<Inbox>,
}

async fn open_with(cx: &mut TestAppContext, prepare: impl FnOnce(&mut Store)) -> Opened {
    cx.update(|cx| {
        gpui_kit::init(cx);
        app::init(cx);
    });
    let directory = tempfile::tempdir().unwrap();
    let profile = Profile::scratch(directory.path());
    let mut store = Store::open(&profile.database, &profile.key).unwrap();
    prepare(&mut store);
    drop(store);
    let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Default::default(),
            app::theme::window_size(),
        ))),
        ..Default::default()
    };
    let opening = cx.update(|cx| {
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Inbox::new(mail, window, cx))
        })
    });
    let (window, inbox) = opening.await.expect("open the inbox window");
    settle(cx, window);
    Opened {
        directory,
        window,
        inbox,
    }
}

async fn open_inbox(cx: &mut TestAppContext) -> Opened {
    open_with(cx, |store| {
        app::demo::seed(store, GENERATED).unwrap();
    })
    .await
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
    cx.run_until_parked();
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
}

fn selected_row(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Option<usize> {
    cx.update(|cx| inbox.read(cx).selected_row(cx))
}

fn reader(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Entity<Reader> {
    cx.update(|cx| inbox.read(cx).reader().clone())
}

fn mailbox(cx: &mut TestAppContext, inbox: &Entity<Inbox>, role: MailboxRole) -> MailboxId {
    account_mailbox(cx, inbox, 0, role)
}

/// The mailbox with `role` of the `account`th account.
fn account_mailbox(
    cx: &mut TestAppContext,
    inbox: &Entity<Inbox>,
    account: usize,
    role: MailboxRole,
) -> MailboxId {
    cx.update(|cx| {
        let mail = inbox.read(cx).mail().read(cx);
        let account = mail.accounts()[account].account.id;
        let mailboxes = mail.store().mailboxes(account).unwrap();
        mailboxes
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(role))
            .map(|(id, _)| id)
            .unwrap()
    })
}

/// The rows of `mailbox`, newest thread first.
fn rows(cx: &mut TestAppContext, inbox: &Entity<Inbox>, mailbox: MailboxId) -> Vec<ThreadRow> {
    cx.update(|cx| {
        let store = inbox.read(cx).mail().read(cx).store();
        let threads = store.threads(mailbox).unwrap();
        store.thread_rows(mailbox, &threads).unwrap()
    })
}

fn find_in(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Option<ElementSnapshot> {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.try_find(id))
        .unwrap()
}

/// The demo inbox with the compose pane open on a reply to the newest message.
async fn replying(cx: &mut TestAppContext) -> Opened {
    let opened = open_inbox(cx).await;
    press(cx, opened.window, "r");
    settle(cx, opened.window);
    opened
}

/// The demo inbox with the compose pane open on a new message.
async fn composing(cx: &mut TestAppContext) -> Opened {
    let opened = open_inbox(cx).await;
    press(cx, opened.window, "c");
    settle(cx, opened.window);
    opened
}

/// Sends one pointer event to the window, as the platform would.
fn pointer(cx: &mut TestAppContext, window: AnyWindowHandle, event: impl gpui_kit::InputEvent) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(event.to_platform_input(), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn moved(cx: &mut TestAppContext, window: AnyWindowHandle, position: gpui_kit::Point<gpui_kit::Pixels>) {
    pointer(
        cx,
        window,
        gpui_kit::MouseMoveEvent {
            position,
            pressed_button: Some(gpui_kit::MouseButton::Left),
            modifiers: Modifiers::default(),
        },
    );
}

fn button(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    position: gpui_kit::Point<gpui_kit::Pixels>,
    down: bool,
    click_count: usize,
) {
    let (button, modifiers) = (gpui_kit::MouseButton::Left, Modifiers::default());
    match down {
        true => pointer(
            cx,
            window,
            gpui_kit::MouseDownEvent {
                button,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            },
        ),
        false => pointer(
            cx,
            window,
            gpui_kit::MouseUpEvent {
                button,
                position,
                modifiers,
                click_count,
            },
        ),
    }
}

fn saved_list_width(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> u32 {
    cx.update(|cx| {
        inbox
            .read(cx)
            .mail()
            .read(cx)
            .store()
            .settings()
            .unwrap()
            .list_width
    })
}

#[gpui_kit::test]
async fn an_account_shows_the_photo_picked_in_settings_until_it_is_removed(cx: &mut TestAppContext) {
    let Opened {
        window, directory, ..
    } = &open_inbox(cx).await;
    let picture = directory.path().join("ada.png");
    image::RgbaImage::new(300, 200).save(&picture).unwrap();
    press(cx, *window, "ctrl-,");
    let photos = |cx: &mut TestAppContext| {
        cx.update_window(*window, |_, window, cx| {
            window.render_frame(cx);
            window.find_all("avatar-photo").len()
        })
        .unwrap()
    };
    let in_dialog = |cx: &mut TestAppContext, step: &dyn Fn(&mut TestAppContext)| {
        click(cx, *window, "account-menu-1");
        click(cx, *window, "photo-account-1");
        step(cx);
        // A dialog that is closing keeps its buttons until its transition ends.
        cx.executor().advance_clock(Duration::from_secs(1));
        settle(cx, *window);
        photos(cx)
    };
    let chosen = in_dialog(cx, &|cx| {
        click(cx, *window, "photo-file");
        cx.simulate_path_prompt_response(|_| Some(vec![picture.clone()]));
        settle(cx, *window);
        click(cx, *window, "photo-save");
    });
    let removed = in_dialog(cx, &|cx| click(cx, *window, "photo-remove"));
    assert_eq!(
        (chosen, removed),
        (2, 0),
        "photos shown: the row's and the top bar's"
    );
}

#[gpui_kit::test]
async fn replying_keeps_the_original_in_view_above_the_draft(cx: &mut TestAppContext) {
    let opened = replying(cx).await;
    let inbox_id = mailbox(cx, &opened.inbox, MailboxRole::Inbox);
    let subject = rows(cx, &opened.inbox, inbox_id)[0].subject.clone();
    let original =
        find_in(cx, opened.window, ("message-body", NEWEST_NEWSLETTER)).expect("the original is shown");
    let compose = bounds_of(cx, opened.window, "compose");
    assert_eq!(
        (
            original.visible(),
            original.label().map(str::to_owned),
            original.bounds().size.height > px(0.),
            original.bounds().bottom() <= compose.top()
        ),
        (true, subject, true, true)
    );
}

#[gpui_kit::test]
async fn the_compose_headers_sum_up_in_one_line_until_focused(cx: &mut TestAppContext) {
    let opened = replying(cx).await;
    let window = opened.window;
    let inbox_id = mailbox(cx, &opened.inbox, MailboxRole::Inbox);
    let subject = rows(cx, &opened.inbox, inbox_id)[0]
        .subject
        .clone()
        .unwrap_or_default();
    let shown = |cx: &mut TestAppContext| {
        ["compose-header", "compose-to", "compose-subject"].map(|id| find_in(cx, window, id).is_some())
    };
    let summary = find_in(cx, window, "compose-header")
        .and_then(|header| header.label().map(str::to_owned))
        .unwrap_or_default();
    let collapsed = shown(cx);
    click(cx, window, "compose-header");
    let expanded = shown(cx);
    assert_eq!(
        (
            summary.starts_with("To "),
            summary.ends_with(&subject),
            summary.contains(" \u{b7} "),
            collapsed,
            expanded,
        ),
        (true, true, true, [true, false, false], [false, true, true])
    );
}

/// Has the demo account send from ada@work.example too, with a signature.
fn add_work_identity(store: &mut Store) {
    let mut account = store.accounts().unwrap().remove(0);
    assert!(account.identities.add(Identity {
        name: Some("Ada at work".into()),
        email: "ada@work.example".into(),
        reply_to: None,
        signature: "Ada, at work".into(),
    }));
    store.save_account(&account).unwrap();
}

#[gpui_kit::test]
async fn from_is_picked_with_the_keyboard_and_swaps_the_signature(cx: &mut TestAppContext) {
    let opened = open_with(cx, |store| {
        app::demo::seed(store, GENERATED).unwrap();
        add_work_identity(store);
    })
    .await;
    let window = opened.window;
    press(cx, window, "r");
    settle(cx, window);
    let shown = |cx: &mut TestAppContext| {
        ["compose-from", "compose-signature"]
            .map(|id| find_in(cx, window, id).and_then(|element| element.label().map(str::to_owned)))
    };
    let pick = |cx: &mut TestAppContext, key: &str| {
        press(cx, window, "ctrl-shift-f");
        settle(cx, window);
        for key in ["enter", key, "enter"] {
            press(cx, window, key);
            settle(cx, window);
        }
        let focused = find_in(cx, window, "compose-from").and_then(|from| from.focused());
        (shown(cx), focused)
    };
    let work = pick(cx, "up");
    let sent = cx.update(|cx| {
        let inbox = opened.inbox.read(cx);
        let draft = inbox.compose().unwrap().read(cx).draft(cx);
        let identities = inbox.mail().read(cx).identities(draft.account).unwrap();
        mail_mime::Draft::from_local(&draft, identities, Vec::new())
    });
    let back = pick(cx, "down");
    let work_from = Some("From Ada at work <ada@work.example>".to_owned());
    let own_from = Some("From Ada Lovelace <demo1@example.org>".to_owned());
    assert_eq!(
        (work, sent.from.email.as_str(), sent.signature.as_str(), back),
        (
            (
                [work_from, Some("Signature: Ada, at work".to_owned())],
                Some(true)
            ),
            "ada@work.example",
            "Ada, at work",
            ([own_from, None], Some(true)),
        )
    );
}

#[gpui_kit::test]
async fn an_account_with_one_address_has_no_from_to_pick(cx: &mut TestAppContext) {
    let opened = composing(cx).await;
    press(cx, opened.window, "ctrl-shift-f");
    settle(cx, opened.window);
    assert_eq!(
        ["compose-from", "compose-signature"].map(|id| is_shown(cx, opened.window, id)),
        [false, false]
    );
    let mail = cx.update(|cx| opened.inbox.read(cx).mail().clone());
    let moved = mail.update(cx, |mail, cx| {
        let account = mail.accounts()[0].account.clone();
        let identity = Identity {
            email: "ada@work.example".into(),
            ..account.identities.default_identity()
        };
        mail.save_identity(account.id, Some("demo1@example.org"), identity, cx)
    });
    press(cx, opened.window, "ctrl-shift-f");
    settle(cx, opened.window);
    assert_eq!(
        (moved, is_shown(cx, opened.window, "compose-from")),
        (Ok(()), true),
        "a draft from an address since given up can move to the one there is"
    );
}

#[gpui_kit::test]
async fn cc_and_bcc_are_text_toggles_at_the_right_of_to(cx: &mut TestAppContext) {
    let opened = composing(cx).await;
    let window = opened.window;
    let to = bounds_of(cx, window, "compose-to");
    let cc = bounds_of(cx, window, "compose-show-cc");
    let bcc = bounds_of(cx, window, "compose-show-bcc");
    let subject = bounds_of(cx, window, "compose-subject");
    let rows_before = find_in(cx, window, "compose-cc").is_some();
    click(cx, window, "compose-show-cc");
    let cc_row = find_in(cx, window, "compose-cc").map(|row| row.bounds());
    let subject_after = bounds_of(cx, window, "compose-subject");
    assert_eq!(
        (
            cc.left() >= to.right(),
            bcc.left() >= cc.right(),
            cc.bottom() <= subject.top(),
            rows_before,
            cc_row.is_some_and(|row| row.top() >= to.bottom() && row.bottom() <= subject_after.top()),
            find_in(cx, window, "compose-show-cc").is_some(),
        ),
        (true, true, true, false, true, false)
    );
}

#[gpui_kit::test]
async fn recipient_suggestions_float_over_the_fields_without_moving_them(cx: &mut TestAppContext) {
    let opened = composing(cx).await;
    let window = opened.window;
    let subject = bounds_of(cx, window, "compose-subject");
    type_text(cx, window, "ada");
    settle(cx, window);
    let suggestions = find_in(cx, window, "compose-to-suggestions").map(|popover| popover.bounds());
    let to = bounds_of(cx, window, "compose-to");
    assert_eq!(
        (
            suggestions.is_some_and(|popover| popover.top() >= to.bottom()),
            bounds_of(cx, window, "compose-subject"),
        ),
        (true, subject)
    );
}

#[gpui_kit::test]
async fn ctrl_enter_sends_the_draft(cx: &mut TestAppContext) {
    let opened = replying(cx).await;
    let body = bounds_of(cx, opened.window, "compose-body");
    let send = bounds_of(cx, opened.window, "compose-send");
    let later = bounds_of(cx, opened.window, "compose-send-later");
    let split = send.top() >= body.bottom() && (later.left() - send.right()).abs() <= px(1.);
    type_text(cx, opened.window, "Thanks, this was a good read.");
    press(cx, opened.window, "ctrl-enter");
    settle(cx, opened.window);
    let (open, queued) = cx.update(|cx| {
        let inbox = opened.inbox.read(cx);
        let mail = inbox.mail().read(cx);
        let account = mail.accounts()[0].account.id;
        let queued = mail.store().drafts_to_send(account).unwrap();
        (
            inbox.compose().is_some(),
            queued
                .into_iter()
                .map(|draft| draft.text.trim().to_owned())
                .collect::<Vec<_>>(),
        )
    });
    assert_eq!(
        (split, open, queued),
        (true, false, vec!["Thanks, this was a good read.".to_owned()])
    );
}

#[gpui_kit::test]
async fn close_sits_alone_at_the_top_right_and_send_leads_the_bottom_bar(cx: &mut TestAppContext) {
    let opened = composing(cx).await;
    let window = opened.window;
    let pane = bounds_of(cx, window, "compose");
    let close = bounds_of(cx, window, "compose-close");
    let to = bounds_of(cx, window, "compose-to");
    let body = bounds_of(cx, window, "compose-body");
    let bar = [
        "compose-send",
        "compose-send-later",
        "compose-attach",
        "compose-formatting",
        "compose-encrypt",
        "compose-sign",
        "compose-discard",
    ]
    .map(|id| bounds_of(cx, window, id));
    let (send, discard) = (&bar[0], &bar[bar.len() - 1]);
    let lefts: Vec<_> = bar.iter().map(Bounds::left).collect();
    let mut ordered = lefts.clone();
    ordered.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        (
            close.bottom() <= to.top(),
            close.right() == discard.right(),
            close.left() > pane.center().x,
            bar.iter().all(|button| button.top() >= body.bottom()),
            send.left() < pane.center().x,
            bar.iter().all(|button| button.right() <= discard.right()),
            lefts == ordered,
        ),
        (true, true, true, true, true, true, true)
    );
}

#[gpui_kit::test]
async fn a_row_archived_with_the_pointer_collapses_but_not_with_a_key_or_reduced_motion(
    cx: &mut TestAppContext,
) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let collapsing = |cx: &mut TestAppContext| cx.update(|cx| inbox.read(cx).row_collapsing(cx));
    click_row_button(cx, inbox, *window, 1, "row-archive");
    let clicked = collapsing(cx);
    press(cx, *window, "e");
    let pressed = collapsing(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    click_row_button(cx, inbox, *window, 1, "row-archive");
    assert_eq!((clicked, pressed, collapsing(cx)), (true, false, false));
}

/// Clicks the button `id` that the inbox row at `row` shows under the pointer.
fn click_row_button(
    cx: &mut TestAppContext,
    inbox: &Entity<Inbox>,
    window: AnyWindowHandle,
    row: usize,
    id: &'static str,
) {
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let message = message_id(cx, inbox, inbox_id, row);
    cx.update_window(window, |_, window, cx| {
        window.hover(("message", message), cx);
        window.within(("message", message)).click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn a_row_button_acts_on_the_row_under_the_pointer_and_leaves_the_marked_ones(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let (inbox_id, archive) = (
        mailbox(cx, inbox, MailboxRole::Inbox),
        mailbox(cx, inbox, MailboxRole::Archive),
    );
    let hovered = message_id(cx, inbox, inbox_id, 2);
    press(cx, *window, "x");
    click_row_button(cx, inbox, *window, 2, "row-archive");
    let archived: Vec<u64> = rows(cx, inbox, archive).iter().map(|row| row.message.0).collect();
    assert_eq!((archived, selected_row(cx, inbox)), (vec![hovered], Some(0)));
}

#[gpui_kit::test]
async fn marked_rows_take_the_readers_place_until_the_last_is_removed(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let [first, second] = [0, 1].map(|row| message_id(cx, inbox, inbox_id, row));
    let shown = |cx: &mut TestAppContext| {
        [
            is_shown(cx, *window, ("marked", first)),
            is_shown(cx, *window, ("marked", second)),
            is_shown(cx, *window, "reader-header"),
        ]
    };
    press(cx, *window, "x");
    cx.update_window(*window, |_, window, cx| {
        window.render_frame(cx);
        window.within(("message", second)).click("row-check", cx);
    })
    .unwrap();
    settle(cx, *window);
    let both = shown(cx);
    let mut steps = Vec::new();
    for message in [first, second] {
        cx.update_window(*window, |_, window, cx| {
            window.within(("marked", message)).click("unmark", cx);
        })
        .unwrap();
        settle(cx, *window);
        steps.push(shown(cx));
    }
    assert_eq!(
        (both, steps),
        (
            [true, true, false],
            vec![[false, true, false], [false, false, true]]
        )
    );
}

#[gpui_kit::test]
async fn pressing_j_moves_the_selection_down(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "j");
    press(cx, *window, "j");
    assert_eq!(selected_row(cx, inbox), Some(2));
}

#[gpui_kit::test]
async fn pressing_k_moves_the_selection_up(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "j");
    press(cx, *window, "j");
    press(cx, *window, "k");
    assert_eq!(selected_row(cx, inbox), Some(1));
}

#[gpui_kit::test]
async fn arrow_keys_move_the_selection(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "down");
    press(cx, *window, "down");
    press(cx, *window, "up");
    assert_eq!(selected_row(cx, inbox), Some(1));
}

fn page_and_body_widths(cx: &mut TestAppContext, window: AnyWindowHandle) -> (f32, f32) {
    cx.update_window(window, |_, window, _| {
        let page = window.find(("page", NEWEST_NEWSLETTER)).bounds().size.width;
        let body = window
            .find(("message-content", NEWEST_NEWSLETTER))
            .bounds()
            .size
            .width;
        (f32::from(page), f32::from(body).floor())
    })
    .unwrap()
}

#[gpui_kit::test]
async fn the_page_is_rendered_at_the_reader_width_and_again_when_it_changes(cx: &mut TestAppContext) {
    let opened = open_inbox(cx).await;
    let window = opened.window;
    let (wide_page, wide_body) = page_and_body_widths(cx, window);
    cx.simulate_window_resize(window, size(px(1000.), px(800.)));
    settle(cx, window);
    let (narrow_page, narrow_body) = page_and_body_widths(cx, window);
    assert_eq!(
        (wide_page, narrow_page, narrow_page < wide_page),
        (wide_body, narrow_body, true)
    );
}

#[gpui_kit::test]
async fn clicking_a_link_opens_it_in_the_browser(cx: &mut TestAppContext) {
    let opened = open_inbox(cx).await;
    cx.update_window(opened.window, |_, window, cx| window.click(("link", 0usize), cx))
        .unwrap();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://click.example-news.com/?u=1&id=abc")
    );
}

#[gpui_kit::test]
async fn the_body_scrolls(cx: &mut TestAppContext) {
    let opened = open_inbox(cx).await;
    let window = opened.window;
    press(cx, window, "j");
    settle(cx, window);
    let link_top = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, _| {
            window.find(("link", 0usize)).bounds().origin.y
        })
        .unwrap()
    };
    let before = link_top(cx);
    cx.update_window(window, |_, window, cx| {
        window.scroll(
            ("link", 0usize),
            ScrollDelta::Pixels(point(px(0.), px(-300.))),
            cx,
        );
    })
    .unwrap();
    settle(cx, window);
    assert!(link_top(cx) < before, "{before:?}");
}

#[gpui_kit::test]
async fn pressing_v_switches_to_the_simplified_text_and_back(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let reader = reader(cx, inbox);
    press(cx, *window, "shift-v");
    let simplified = cx.update(|cx| reader.read(cx).view());
    press(cx, *window, "shift-v");
    settle(cx, *window);
    let original = cx.update(|cx| (reader.read(cx).view(), reader.read(cx).shows_page()));
    assert_eq!(
        (simplified, original),
        (BodyView::Simplified, (BodyView::Original, true))
    );
}

#[gpui_kit::test]
async fn the_simplified_text_is_shown_as_markdown(cx: &mut TestAppContext) {
    let opened = open_inbox(cx).await;
    press(cx, opened.window, "shift-v");
    settle(cx, opened.window);
    let markdown = cx
        .update_window(opened.window, |_, window, _| {
            window.try_find(("simplified-text", NEWEST_NEWSLETTER))
        })
        .unwrap();
    assert!(markdown.is_some());
}

#[gpui_kit::test]
async fn a_plain_text_message_shows_its_text(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "j");
    press(cx, *window, "j");
    press(cx, *window, "j");
    press(cx, *window, "j");
    press(cx, *window, "j");
    settle(cx, *window);
    let reader = reader(cx, inbox);
    let text = cx.update_window(*window, |_, window, _| {
        window.try_find(("plain-text", NEWEST_GENERATED))
    });
    assert_eq!(
        (text.unwrap().is_some(), cx.update(|cx| reader.read(cx).notice())),
        (true, None)
    );
}

#[gpui_kit::test]
async fn plain_text_lines_up_with_the_subject_in_a_wide_window(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    resize(cx, *window, 1900., 900.);
    for _ in 0..5 {
        press(cx, *window, "j");
    }
    settle(cx, *window);
    let left = |cx: &mut TestAppContext, id: ElementId| {
        let found = find_in(cx, *window, id).expect("a plain-text message is open");
        f32::from(found.bounds().left()).round()
    };
    let text = left(cx, ("text-piece", 0usize).into());
    assert_eq!(text, left(cx, "reader-subject".into()));
}

#[gpui_kit::test]
async fn pressing_e_moves_the_selected_thread_to_the_archive(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let (inbox_id, archive) = (
        mailbox(cx, inbox, MailboxRole::Inbox),
        mailbox(cx, inbox, MailboxRole::Archive),
    );
    let newest = rows(cx, inbox, inbox_id)[0].subject.clone();
    let before = cx.update(|cx| inbox.read(cx).row_count(cx));
    press(cx, *window, "e");
    let after = cx.update(|cx| inbox.read(cx).row_count(cx));
    let archived: Vec<_> = rows(cx, inbox, archive)
        .into_iter()
        .map(|row| row.subject)
        .collect();
    assert_eq!(
        (after, archived, selected_row(cx, inbox)),
        (before - 1, vec![newest], Some(0))
    );
}

/// Whether `label` is on screen, and whether the reader asks to choose a message.
fn shown_with_hint(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> (bool, bool) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        (
            window.try_find_by_label(label).is_some(),
            window.try_find_by_label(app::NO_SELECTION).is_some(),
        )
    })
    .unwrap()
}

#[gpui_kit::test]
async fn an_empty_inbox_says_so_beside_the_list(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        app::demo::seed(store, 0).unwrap();
    })
    .await;
    for _newsletter in 0..5 {
        press(cx, *window, "e");
    }
    settle(cx, *window);
    let rows = cx.update(|cx| inbox.read(cx).row_count(cx));
    let (quiet, hint) = shown_with_hint(cx, *window, "No mail waiting.");
    let list = is_shown(cx, *window, "list-column");
    assert_eq!((rows, quiet, hint, list), (0, true, false, true));
}

#[gpui_kit::test]
async fn an_empty_category_names_itself_and_keeps_its_tabs(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    click(cx, *window, "category-social");
    settle(cx, *window);
    let (named, _) = shown_with_hint(cx, *window, "Nothing in Social.");
    let (no_mail, _) = shown_with_hint(cx, *window, "No mail waiting.");
    let tabs = is_shown(cx, *window, "category-primary");
    assert_eq!((named, no_mail, tabs), (true, false, true));
}

#[gpui_kit::test]
async fn an_empty_folder_says_so_over_the_whole_sheet(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    cx.update_window(opened.window, |_, window, cx| {
        let (row, _) = sidebar_item(window, "demo1@example.org", "Drafts");
        window.click(row, cx);
    })
    .unwrap();
    settle(cx, opened.window);
    let (drafts, hint) = shown_with_hint(cx, opened.window, "Nothing half-written.");
    let list = is_shown(cx, opened.window, "list-column");
    assert_eq!((drafts, hint, list), (true, false, false));
}

#[gpui_kit::test]
async fn the_keys_still_work_once_the_last_letter_leaves_a_folder(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    ask(cx, *window, "Go to Junk");
    press(cx, *window, "#");
    settle(cx, *window);
    let (emptied, _) = shown_with_hint(cx, *window, "Nothing caught.");
    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    press(cx, *window, undo);
    settle(cx, *window);
    let back = (row_count(cx, inbox), is_shown(cx, *window, "quiet"));
    assert_eq!((emptied, back), (true, (1, false)));
}

#[gpui_kit::test]
async fn a_folder_never_fetched_does_not_say_it_is_empty(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_with(cx, |store| {
        let account = app::demo::seed(store, GENERATED).unwrap();
        let lists = engine::Mailbox {
            name: "Lists".into(),
            delimiter: Some('/'),
            role: None,
            spare_role: None,
            sync: None,
        };
        store.save_mailbox(account, &lists).unwrap();
    })
    .await;
    ask(cx, *window, "Go to Lists");
    settle(cx, *window);
    let (unfetched, _) = shown_with_hint(cx, *window, "Not fetched yet.");
    let (empty, _) = shown_with_hint(cx, *window, "Nothing in Lists.");
    assert_eq!((unfetched, empty), (true, false));
}

#[gpui_kit::test]
async fn pressing_hash_moves_the_selected_thread_to_the_trash(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let trash = mailbox(cx, inbox, MailboxRole::Trash);
    press(cx, *window, "#");
    assert_eq!(rows(cx, inbox, trash).len(), 1);
}

#[gpui_kit::test]
async fn enter_on_a_draft_opens_it_for_writing(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        let account = app::demo::seed(store, GENERATED).unwrap();
        let (drafts, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Drafts))
            .unwrap();
        let ids = store
            .add_messages(drafts, &[summary(1, "Half a letter")])
            .unwrap();
        store
            .save_body(
                ids[0],
                b"From: demo1@example.org\r\nSubject: Half a letter\r\n\r\nDear Ada,\r\n",
            )
            .unwrap();
    })
    .await;
    ask(cx, *window, "Go to Drafts");
    let buttons = ["edit-draft", "reply"].map(|id| is_shown(cx, *window, id));
    press(cx, *window, "enter");
    settle(cx, *window);
    let subject = cx.update(|cx| {
        let compose = inbox.read(cx).compose()?;
        Some(compose.read(cx).draft(cx).subject)
    });
    assert_eq!(
        (buttons, subject.as_deref()),
        ([true, false], Some("Half a letter"))
    );
}

#[gpui_kit::test]
async fn opening_a_message_while_writing_another_shows_it_and_keeps_the_draft(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &composing(cx).await;
    type_in_focus(cx, *window, "grace@example.org");
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let row = rows(cx, inbox, inbox_id)[1].message;
    cx.update_window(*window, |_, window, cx| window.click(("message", row.0), cx))
        .unwrap();
    settle(cx, *window);
    let (writing, shown, kept) = cx.update(|cx| {
        let inbox = inbox.read(cx);
        let account = inbox.mail().read(cx).accounts()[0].account.id;
        (
            inbox.compose().is_some(),
            inbox.reader().read(cx).shown().map(|(_, message)| message),
            inbox
                .mail()
                .read(cx)
                .draft_for(account, None)
                .map(|draft| draft.to[0].email.clone()),
        )
    });
    assert_eq!(
        (writing, shown, kept.as_deref()),
        (false, Some(row), Some("grace@example.org"))
    );
}

#[gpui_kit::test]
async fn moving_down_the_list_of_a_narrow_window_marks_nothing_read(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    resize(cx, *window, 900., 700.);
    let listed = rows(cx, inbox, inbox_id);
    let unread = (1..listed.len())
        .find(|&at| !seen(cx, inbox, listed[at].message))
        .unwrap();
    for _ in 0..unread {
        press(cx, *window, "j");
    }
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx, *window);
    assert_eq!(
        (selected_row(cx, inbox), seen(cx, inbox, listed[unread].message)),
        (Some(unread), false)
    );
}

#[gpui_kit::test]
async fn the_message_shown_after_archiving_one_is_marked_read(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let listed = rows(cx, inbox, inbox_id);
    let next = (1..listed.len())
        .find(|&at| !seen(cx, inbox, listed[at].message))
        .unwrap();
    for _ in 1..next {
        press(cx, *window, "j");
    }
    press(cx, *window, "e");
    settle(cx, *window);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx, *window);
    assert_eq!(
        (selected_row(cx, inbox), seen(cx, inbox, listed[next].message)),
        (Some(next - 1), true)
    );
}

#[gpui_kit::test]
async fn hash_in_trash_asks_and_then_deletes_the_thread_for_good(cx: &mut TestAppContext) {
    let (Opened { window, inbox, .. }, trash) = &open_trash(cx).await;
    let label = find_in(cx, *window, "delete").and_then(|button| button.label().map(str::to_owned));
    press(cx, *window, "#");
    settle(cx, *window);
    let asked = rows(cx, inbox, *trash).len();
    press(cx, *window, "enter");
    settle(cx, *window);
    let left = rows(cx, inbox, *trash).len();
    assert_eq!((label.as_deref(), asked, left), (Some("Delete forever"), 2, 1));
}

#[gpui_kit::test]
async fn empty_trash_asks_and_then_deletes_everything_in_it(cx: &mut TestAppContext) {
    let (Opened { window, inbox, .. }, trash) = &open_trash(cx).await;
    click(cx, *window, "empty-trash");
    settle(cx, *window);
    let asked = rows(cx, inbox, *trash).len();
    press(cx, *window, "enter");
    settle(cx, *window);
    assert_eq!((asked, rows(cx, inbox, *trash).len()), (2, 0));
}

#[gpui_kit::test]
async fn escape_keeps_the_mail_in_trash(cx: &mut TestAppContext) {
    let (Opened { window, inbox, .. }, trash) = &open_trash(cx).await;
    click(cx, *window, "empty-trash");
    settle(cx, *window);
    press(cx, *window, "escape");
    settle(cx, *window);
    assert_eq!(rows(cx, inbox, *trash).len(), 2);
}

#[gpui_kit::test]
async fn acting_on_mail_just_moved_says_it_is_still_being_moved(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let trash = mailbox(cx, inbox, MailboxRole::Trash);
    press(cx, *window, "#");
    ask(cx, *window, "Go to Trash");
    let told = |cx: &mut TestAppContext| {
        cx.update_window(*window, |_, window, cx| window.notifications(cx).len())
            .unwrap()
    };
    let before = told(cx);
    press(cx, *window, "#");
    press(cx, *window, "e");
    assert_eq!((rows(cx, inbox, trash).len(), told(cx)), (1, before + 2));
}

/// A message that already has a UID, as synced mail does.
fn summary(uid: u32, subject: &str) -> MessageSummary {
    MessageSummary {
        uid: Uid::new(uid).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            subject: Some(subject.into()),
            message_id: Some(format!("{uid}.{}@example.org", subject.len())),
            ..Envelope::default()
        },
        modseq: None,
    }
}

/// The demo inbox with two messages in Trash, which is shown.
async fn open_trash(cx: &mut TestAppContext) -> (Opened, MailboxId) {
    let opened = open_with(cx, |store| {
        let account = app::demo::seed(store, GENERATED).unwrap();
        let (trash, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Trash))
            .unwrap();
        let binned = [1, 2].map(|uid| summary(uid, &format!("Binned {uid}")));
        store.add_messages(trash, &binned).unwrap();
    })
    .await;
    let trash = mailbox(cx, &opened.inbox, MailboxRole::Trash);
    ask(cx, opened.window, "Go to Trash");
    (opened, trash)
}

#[gpui_kit::test]
async fn pressing_s_flags_the_thread_and_again_unflags_it(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    press(cx, *window, "s");
    let flagged = rows(cx, inbox, inbox_id)[0].flagged;
    press(cx, *window, "s");
    let unflagged = rows(cx, inbox, inbox_id)[0].flagged;
    assert_eq!((flagged, unflagged), (true, false));
}

#[gpui_kit::test]
async fn pressing_u_marks_the_thread_read_and_again_unread(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let unread = rows(cx, inbox, inbox_id)[0].unread;
    press(cx, *window, "u");
    let read = rows(cx, inbox, inbox_id)[0].unread;
    press(cx, *window, "u");
    let unread_again = rows(cx, inbox, inbox_id)[0].unread;
    assert_eq!((unread, read, unread_again), (true, false, true));
}

/// The demo account with its generated messages, then a second one with only the newsletters.
async fn open_two_accounts(cx: &mut TestAppContext) -> Opened {
    open_with(cx, |store| {
        app::demo::seed(store, GENERATED).unwrap();
        app::demo::seed(store, 0).unwrap();
    })
    .await
}

/// The tree item of `account`'s `mailbox` in the sidebar, and the id of its row, which the sidebar
/// names after the row's own id and its menu.
fn sidebar_item(window: &Window, account: &str, mailbox: &str) -> (ElementId, ElementSnapshot) {
    sidebar_item_named(window, format!("{account}/{mailbox}"))
}

fn sidebar_item_named(window: &Window, own: String) -> (ElementId, ElementSnapshot) {
    let own = ElementId::Name(own.into());
    window
        .find_all("sidebar-item")
        .into_iter()
        .find_map(|item| {
            let row = item
                .path()
                .iter()
                .find(|id| matches!(id, ElementId::NamedChild(named, _) if **named == own))?
                .clone();
            Some((row, item))
        })
        .unwrap_or_else(|| panic!("no sidebar row {own}"))
}

/// The sidebar row of `account`'s `mailbox`: the label of the group it is listed under, the name
/// read aloud for it, and whether it is the active row.
fn sidebar_row(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    account: &str,
    mailbox: &str,
) -> (String, String, bool) {
    cx.update_window(window, |_, window, _| {
        let (_, row) = sidebar_item(window, account, mailbox);
        let group = window
            .find_all_by_role(Role::Group)
            .into_iter()
            .filter(|group| group.label().is_some() && row.path().starts_with(group.path()))
            .max_by_key(|group| group.path().len());
        (
            group
                .and_then(|group| group.label().map(str::to_owned))
                .unwrap_or_default(),
            row.label().unwrap_or_default().to_owned(),
            row.selected() == Some(true),
        )
    })
    .unwrap()
}

fn sidebar_entry(group: &str, label: &str, active: bool) -> (String, String, bool) {
    (group.to_owned(), label.to_owned(), active)
}

#[gpui_kit::test]
async fn the_sidebar_lists_each_accounts_mailboxes_under_its_address_with_their_unread_counts(
    cx: &mut TestAppContext,
) {
    let opened = open_two_accounts(cx).await;
    let window = opened.window;
    let listed = [
        sidebar_row(cx, window, "demo1@example.org", "Inbox"),
        sidebar_row(cx, window, "demo1@example.org", "Archive"),
        sidebar_row(cx, window, "demo2@example.org", "Inbox"),
    ];
    assert_eq!(
        listed,
        [
            sidebar_entry("demo1@example.org", "Inbox, 12 unread", true),
            sidebar_entry("demo1@example.org", "Archive", false),
            sidebar_entry("demo2@example.org", "Inbox, 5 unread", false),
        ]
    );
}

fn bounds_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Bounds<gpui_kit::Pixels> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).bounds()
    })
    .unwrap()
}

#[gpui_kit::test]
async fn the_search_field_stands_over_the_list_it_searches(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let gutter = app::theme::list_gutter();
    let over_list = |cx: &mut TestAppContext| {
        let [mark, search, account, list] =
            ["mark", "search", "account", "list-column"].map(|id| bounds_of(cx, *window, id));
        assert!(
            mark.right() < search.left() && search.right() < account.left(),
            "mark {mark:?}, search {search:?}, account {account:?}"
        );
        (search.left() - list.left(), list.right() - search.right())
    };
    let default = over_list(cx);
    cx.update(|cx| inbox.update(cx, |inbox, cx| inbox.save_list_width(440, cx)));
    settle(cx, *window);
    assert_eq!((default, over_list(cx)), ((gutter, gutter), (gutter, gutter)));
}

#[gpui_kit::test]
async fn the_sheet_holds_the_reader_beside_the_list(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let sheet = bounds_of(cx, *window, "sheet");
    let list = bounds_of(cx, *window, "list-column");
    let window_size = app::theme::window_size();
    assert_eq!(
        (
            list.left(),
            sheet.left(),
            sheet.top(),
            sheet.right(),
            sheet.bottom()
        ),
        (
            px(232.),
            px(632.),
            px(48.),
            window_size.width - px(8.),
            window_size.height - px(8.)
        )
    );
}

/// The sidebar's rows top to bottom, by the name read aloud for each.
fn sidebar_labels(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all("sidebar-item")
            .into_iter()
            .map(|item| item.label().unwrap_or_default().to_owned())
            .collect()
    })
    .unwrap()
}

#[gpui_kit::test]
async fn the_sidebar_lists_compose_the_folders_with_snoozed_and_scheduled_and_settings_in_order(
    cx: &mut TestAppContext,
) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let labels = sidebar_labels(cx, *window);
    assert_eq!(
        labels,
        [
            "Inbox, 12 unread",
            "Snoozed",
            "Scheduled",
            "Sent",
            "Drafts",
            "Archive",
            "Junk",
            "Trash",
            "Settings",
        ]
    );
    let compose = bounds_of(cx, *window, "sidebar-compose");
    let (first, new_folder) = cx
        .update_window(*window, |_, window, _| {
            (
                window.find_all("sidebar-item")[0].bounds(),
                window.try_find("new-folder/demo1@example.org").is_some(),
            )
        })
        .unwrap();
    assert_eq!((compose.size.height, new_folder), (px(40.), true));
    assert!(
        compose.bottom() <= first.top(),
        "Compose {compose:?} above {first:?}"
    );
}

#[gpui_kit::test]
async fn the_account_menu_names_each_account_offers_the_fix_and_shows_the_inbox_of_the_one_picked(
    cx: &mut TestAppContext,
) {
    let Opened { window, inbox, .. } = &open_two_accounts(cx).await;
    let second = account_mailbox(cx, inbox, 1, MailboxRole::Inbox);
    click(cx, *window, "account");
    let items = menu_items(cx, *window);
    for _ in 0..4 {
        press(cx, *window, "down");
    }
    press(cx, *window, "enter");
    settle(cx, *window);
    let shown = cx.update(|cx| inbox.read(cx).current_mailbox());
    assert_eq!(
        items,
        [
            "Ada Lovelace, demo1@example.org, No password saved",
            "Update password",
            "Your photo…",
            "Ada Lovelace, demo2@example.org, No password saved",
            "Add account",
        ]
    );
    assert_eq!(shown, Some(second));
}

#[gpui_kit::test]
async fn the_unread_dot_sits_before_the_avatar(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let (dot, text) = cx
        .update_window(*window, |_, window, cx| {
            window.render_frame(cx);
            let first = |id: &'static str| window.find_all(id)[0].bounds();
            (first("unread-dot"), first("message-text"))
        })
        .unwrap();
    assert!(dot.right() <= text.left() - px(32.), "dot {dot:?}, text {text:?}");
}

#[gpui_kit::test]
async fn an_empty_mailbox_shows_no_toolbar_for_mail_it_does_not_hold(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let with_mail = is_shown(cx, *window, "reader-toolbar");
    ask(cx, *window, "Go to Archive");
    assert_eq!(
        (with_mail, is_shown(cx, *window, "reader-toolbar")),
        (true, false)
    );
}

#[gpui_kit::test]
async fn sidebar_rows_are_32_px(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let heights: Vec<_> = cx
        .update_window(*window, |_, window, cx| {
            window.render_frame(cx);
            window
                .find_all("sidebar-item")
                .into_iter()
                .map(|item| item.bounds().size.height)
                .collect()
        })
        .unwrap();
    assert!(
        !heights.is_empty() && heights.iter().all(|height| *height == px(32.)),
        "{heights:?}"
    );
}

#[gpui_kit::test]
async fn settings_stays_at_the_sidebars_foot_however_many_folders_there_are(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_with(cx, |store| {
        for _account in 0..3 {
            app::demo::seed(store, 0).unwrap();
        }
    })
    .await;
    let at = |cx: &mut TestAppContext, width, height| {
        resize(cx, *window, width, height);
        cx.update_window(*window, |_, window, cx| {
            window.render_frame(cx);
            let (settings, folders): (Vec<_>, Vec<_>) = window
                .find_all("sidebar-item")
                .into_iter()
                .partition(|row| row.label() == Some("Settings"));
            let last_folder = folders.iter().map(|row| row.bounds().bottom()).max();
            (last_folder.unwrap(), settings[0].bounds())
        })
        .unwrap()
    };
    let (last_folder, settings) = at(cx, 1280., 1200.);
    assert!(
        settings.top() - last_folder > px(12.),
        "the folders should leave room here: {settings:?}"
    );
    for (width, height) in [(1280., 1200.), (900., 1200.), (1280., 800.), (900., 800.)] {
        let (_, settings) = at(cx, width, height);
        assert_eq!(settings.bottom(), px(height - 12.), "{width} x {height}");
    }
}

#[gpui_kit::test]
async fn settings_opens_while_a_toast_offers_undo(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "e");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let offered = is_shown(cx, *window, "undo");
    cx.update_window(*window, |_, window, cx| {
        let (row, _) = sidebar_item_named(window, "open-settings".into());
        window.click(row, cx);
    })
    .unwrap();
    settle(cx, *window);
    let opened = cx.update(|cx| inbox.read(cx).settings().is_some());
    assert_eq!((offered, opened), (true, true));
}

#[gpui_kit::test]
async fn pressing_c_and_clicking_compose_open_a_new_message(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let composing = |cx: &mut TestAppContext| cx.update(|cx| inbox.read(cx).compose().is_some());
    press(cx, *window, "c");
    let pressed = composing(cx);
    press(cx, *window, "escape");
    let closed = composing(cx);
    click(cx, *window, "sidebar-compose");
    assert_eq!((pressed, closed, composing(cx)), (true, false, true));
}

/// Clicks `account`'s `mailbox` in the sidebar; the mailbox listed then, its number of threads, and
/// whether the second account's Inbox row is the active one.
fn click_mailbox(
    cx: &mut TestAppContext,
    opened: &Opened,
    account: &str,
    mailbox: &str,
) -> ((Option<MailboxId>, usize), bool) {
    cx.update_window(opened.window, |_, window, cx| {
        let (row, _) = sidebar_item(window, account, mailbox);
        window.click(row, cx);
    })
    .unwrap();
    settle(cx, opened.window);
    let inbox = &opened.inbox;
    let listed = cx.update(|cx| (inbox.read(cx).current_mailbox(), inbox.read(cx).row_count(cx)));
    (
        listed,
        sidebar_row(cx, opened.window, "demo2@example.org", "Inbox").2,
    )
}

#[gpui_kit::test]
async fn clicking_a_mailbox_in_the_sidebar_lists_its_threads(cx: &mut TestAppContext) {
    let opened = &open_two_accounts(cx).await;
    let (second_inbox, archive) = (
        account_mailbox(cx, &opened.inbox, 1, MailboxRole::Inbox),
        account_mailbox(cx, &opened.inbox, 0, MailboxRole::Archive),
    );
    let newsletters = click_mailbox(cx, opened, "demo2@example.org", "Inbox");
    let archived = click_mailbox(cx, opened, "demo1@example.org", "Archive");
    assert_eq!(
        (newsletters, archived),
        (((Some(second_inbox), 5), true), ((Some(archive), 0), false))
    );
}

/// The demo account with `messages`, unread, in its Inbox, newer than the demo's own.
fn seed_with(store: &mut Store, messages: Vec<(u32, Envelope)>) -> Vec<MessageId> {
    let account = app::demo::seed(store, 0).unwrap();
    let (inbox, _) = store
        .mailboxes(account)
        .unwrap()
        .into_iter()
        .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
        .unwrap();
    store.add_messages(inbox, &unread(messages)).unwrap()
}

fn unread(messages: Vec<(u32, Envelope)>) -> Vec<MessageSummary> {
    messages
        .into_iter()
        .map(|(uid, envelope)| MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope,
            modseq: None,
        })
        .collect()
}

/// Changes the store as a sync does while the window is open, `change` getting the first
/// account's Inbox.
fn sync(cx: &mut TestAppContext, opened: &Opened, change: impl FnOnce(&mut Store, MailboxId)) {
    let inbox_id = mailbox(cx, &opened.inbox, MailboxRole::Inbox);
    let profile = Profile::scratch(opened.directory.path());
    let mut store = Store::open(&profile.database, &profile.key).unwrap();
    change(&mut store, inbox_id);
    let mail = cx.update(|cx| opened.inbox.read(cx).mail().clone());
    mail.update(cx, |_, cx| cx.emit(MailEvent::Changed));
    settle(cx, opened.window);
}

fn envelope(subject: &str, date: SystemTime) -> Envelope {
    Envelope {
        from: vec![Address {
            name: None,
            email: "news@example.org".into(),
        }],
        subject: Some(subject.into()),
        date: Some(date),
        ..Envelope::default()
    }
}

fn shown_uid(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Option<u32> {
    let reader = reader(cx, inbox);
    cx.update(|cx| reader.read(cx).key().map(|key| key.uid.get()))
}

fn seen(cx: &mut TestAppContext, inbox: &Entity<Inbox>, message: MessageId) -> bool {
    cx.update(|cx| {
        let store = inbox.read(cx).mail().read(cx).store();
        store.message(message).unwrap().unwrap().flags.seen
    })
}

#[gpui_kit::test]
async fn opening_a_thread_marks_only_the_message_shown_read_and_lists_the_others(cx: &mut TestAppContext) {
    let (Opened { window, inbox, .. }, question, answer) = &open_thread(cx).await;
    let (question, answer) = (*question, *answer);
    press(cx, *window, "enter");
    settle(cx, *window);
    let opened = (
        shown_uid(cx, inbox),
        seen(cx, inbox, question),
        seen(cx, inbox, answer),
    );
    cx.update_window(*window, |_, window, cx| {
        window.click(("thread-message", question.0), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let earlier = (shown_uid(cx, inbox), seen(cx, inbox, question));
    assert_eq!((opened, earlier), ((Some(101), false, true), (Some(100), true)));
}

/// The demo account with a thread of a question and its answer, newer than the demo's own mail,
/// with the answer shown; their stored ids.
async fn open_thread(cx: &mut TestAppContext) -> (Opened, MessageId, MessageId) {
    let now = SystemTime::now();
    let mut question = envelope("Lunch?", now);
    question.message_id = Some("lunch@example.org".into());
    let mut answer = envelope("Re: Lunch?", now + Duration::from_secs(60));
    answer.in_reply_to = Some("lunch@example.org".into());
    let mut thread = Vec::new();
    let opened = open_with(cx, |store| {
        thread = seed_with(store, vec![(100, question), (101, answer)]);
    })
    .await;
    (opened, thread[0], thread[1])
}

#[gpui_kit::test]
async fn pressing_p_and_n_open_the_previous_and_next_message_of_the_thread(cx: &mut TestAppContext) {
    let (Opened { window, inbox, .. }, question, _) = &open_thread(cx).await;
    let newest = shown_uid(cx, inbox);
    press(cx, *window, "p");
    let previous = (shown_uid(cx, inbox), seen(cx, inbox, *question));
    press(cx, *window, "p");
    let oldest_still = shown_uid(cx, inbox);
    press(cx, *window, "n");
    assert_eq!(
        (newest, previous, oldest_still, shown_uid(cx, inbox)),
        (Some(101), (Some(100), true), Some(100), Some(101))
    );
}

#[gpui_kit::test]
async fn the_command_palette_opens_the_previous_message_of_the_thread(cx: &mut TestAppContext) {
    let (Opened { window, inbox, .. }, _, _) = &open_thread(cx).await;
    press(cx, *window, PALETTE_KEY);
    cx.update_window(*window, |_, window, cx| window.input("Previous message", cx))
        .unwrap();
    cx.run_until_parked();
    press(cx, *window, "enter");
    settle(cx, *window);
    assert_eq!(shown_uid(cx, inbox), Some(100));
}

#[gpui_kit::test]
async fn a_notification_click_opens_its_message_in_its_mailbox_and_marks_it_read(cx: &mut TestAppContext) {
    let yesterday = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    let mut question = envelope("Lunch?", yesterday);
    question.message_id = Some("lunch@example.org".into());
    let mut answer = envelope("Re: Lunch?", yesterday + Duration::from_secs(60));
    answer.in_reply_to = Some("lunch@example.org".into());
    let mut thread = Vec::new();
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        thread = seed_with(store, vec![(100, question), (101, answer)]);
    })
    .await;
    let (question, answer) = (thread[0], thread[1]);
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    press(cx, *window, "/");
    cx.update_window(*window, |_, window, cx| window.input("Weekly", cx))
        .unwrap();
    cx.run_until_parked();
    let key = MailKey {
        account: AccountId(1),
        mailbox: inbox_id,
        uid: Uid::new(100).unwrap(),
    };
    cx.update_window(*window, |_, window, cx| {
        inbox.update(cx, |inbox, cx| inbox.open_message(key, window, cx));
    })
    .unwrap();
    settle(cx, *window);
    let listed = cx.update(|cx| (inbox.read(cx).current_mailbox(), inbox.read(cx).row_count(cx)));
    assert_eq!(
        (
            listed,
            selected_row(cx, inbox),
            shown_uid(cx, inbox),
            seen(cx, inbox, question),
            seen(cx, inbox, answer)
        ),
        ((Some(inbox_id), 6), Some(5), Some(100), true, false)
    );
}

#[gpui_kit::test]
async fn searching_lists_the_matching_messages_as_you_type(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let everything = cx.update(|cx| inbox.read(cx).row_count(cx));
    press(cx, *window, "/");
    cx.update_window(*window, |_, window, cx| window.input("dentist", cx))
        .unwrap();
    cx.run_until_parked();
    let found = cx.update(|cx| inbox.read(cx).row_count(cx));
    press(cx, *window, "escape");
    let cleared = cx.update(|cx| inbox.read(cx).row_count(cx));
    assert_eq!((found, cleared), (1, everything));
}

#[gpui_kit::test]
async fn a_search_selects_its_best_match_and_clearing_it_shows_that_thread_in_the_mailbox(
    cx: &mut TestAppContext,
) {
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        app::demo::seed(store, 200).unwrap();
    })
    .await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    for _ in 0..5 {
        press(cx, *window, "j");
    }
    press(cx, *window, "/");
    cx.update_window(*window, |_, window, cx| window.input("planning", cx))
        .unwrap();
    cx.run_until_parked();
    let several = (
        cx.update(|cx| inbox.read(cx).row_count(cx)) > 1,
        selected_row(cx, inbox),
    );
    cx.update_window(*window, |_, window, cx| window.input(" 54", cx))
        .unwrap();
    cx.run_until_parked();
    let one = (
        cx.update(|cx| inbox.read(cx).row_count(cx)),
        selected_row(cx, inbox),
    );
    press(cx, *window, "escape");
    settle(cx, *window);
    let listed = rows(cx, inbox, inbox_id);
    let thread = listed
        .iter()
        .position(|row| row.subject.as_deref() == Some("Notes from the planning call (54)"))
        .unwrap();
    let on_screen = cx
        .update_window(*window, |_, window, _| {
            window.try_find(("message", listed[thread].message.0)).is_some()
        })
        .unwrap();
    assert_eq!(
        (several, one, selected_row(cx, inbox), thread > 20, on_screen),
        ((true, Some(0)), (1, Some(0)), Some(thread), true, true)
    );
}

fn row_count(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> usize {
    cx.update(|cx| inbox.read(cx).row_count(cx))
}

fn type_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    cx.run_until_parked();
}

fn any_word_notice_shown(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find("any-word-notice").is_some()
    })
    .unwrap()
}

#[gpui_kit::test]
async fn a_search_applies_its_operators(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "/");
    type_text(cx, *window, "from:ada");
    let from_ada = row_count(cx, inbox);
    type_text(cx, *window, " is:unread");
    assert_eq!((from_ada, row_count(cx, inbox)), (2, 1));
}

#[gpui_kit::test]
async fn a_search_no_message_fully_matches_lists_those_with_any_word_and_says_so(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "/");
    type_text(cx, *window, "dentist");
    let every_word = (row_count(cx, inbox), any_word_notice_shown(cx, *window));
    type_text(cx, *window, " shipped");
    let any_word = (row_count(cx, inbox), any_word_notice_shown(cx, *window));
    assert_eq!((every_word, any_word), ((1, false), (4, true)));
}

#[gpui_kit::test]
async fn the_button_under_a_search_that_finds_nothing_clears_it(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let everything = row_count(cx, inbox);
    press(cx, *window, "/");
    type_text(cx, *window, "quarterly zebra");
    let found = row_count(cx, inbox);
    cx.update_window(*window, |_, window, cx| {
        window.render_frame(cx);
        window.click("clear-search", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!((found, row_count(cx, inbox)), (0, everything));
}

#[gpui_kit::test]
async fn a_search_that_finds_nothing_offers_the_server(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    press(cx, *window, "/");
    type_text(cx, *window, "quarterly zebra");
    let (nothing, _) = shown_with_hint(cx, *window, "Nothing for “quarterly zebra”");
    click(cx, *window, "search-on-server");
    let (asked, _) = shown_with_hint(cx, *window, "Server search needs a connection.");
    assert_eq!((nothing, asked), (true, true));
}

fn shown_message(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Option<MessageId> {
    let reader = reader(cx, inbox);
    cx.update(|cx| reader.read(cx).shown().map(|(_, message)| message))
}

#[gpui_kit::test]
async fn the_message_open_before_a_search_leaves_the_reader_when_the_search_does_not_find_it(
    cx: &mut TestAppContext,
) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let before = shown_message(cx, inbox);
    press(cx, *window, "/");
    type_text(cx, *window, "dentist");
    let first_result = cx.update(|cx| {
        let store = inbox.read(cx).mail().read(cx).store();
        let found = store
            .search(&Query::parse("dentist"), Order::Relevance, 1)
            .unwrap();
        found.messages[0].id
    });
    let found = shown_message(cx, inbox);
    type_text(cx, *window, " from:nobody");
    assert_eq!(
        (
            before.is_some_and(|before| before != first_result),
            found,
            shown_message(cx, inbox)
        ),
        (true, Some(first_result), None)
    );
}

fn server_search_status(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Option<&'static str> {
    cx.update(|cx| inbox.read(cx).server_search_status())
}

#[gpui_kit::test]
async fn search_on_server_without_a_connection_says_it_needs_one(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "/");
    type_text(cx, *window, "dentist");
    let before = server_search_status(cx, inbox);
    press(cx, *window, SERVER_SEARCH_KEY);
    assert_eq!(
        (before, server_search_status(cx, inbox), row_count(cx, inbox)),
        (None, Some("Server search needs a connection."), 1)
    );
}

#[gpui_kit::test]
async fn enter_in_the_search_box_opens_the_first_result_and_marks_it_read(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let dentist = rows(cx, inbox, inbox_id)
        .into_iter()
        .find(|row| {
            row.subject
                .as_deref()
                .is_some_and(|subject| subject.contains("dentist"))
        })
        .unwrap()
        .message;
    press(cx, *window, "/");
    type_text(cx, *window, "dentist");
    let before = seen(cx, inbox, dentist);
    press(cx, *window, "enter");
    assert_eq!(
        (before, seen(cx, inbox, dentist), selected_row(cx, inbox)),
        (false, true, Some(0))
    );
}

/// What an `is:unread` search finds, in its order: each message's id and UID.
fn unread_messages(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Vec<(MessageId, Option<u32>)> {
    cx.update(|cx| {
        let store = inbox.read(cx).mail().read(cx).store();
        let found = store
            .search(&Query::parse("is:unread"), Order::Relevance, SEARCH_RESULTS)
            .unwrap();
        found
            .messages
            .into_iter()
            .map(|message| (message.id, message.uid.map(Uid::get)))
            .collect()
    })
}

#[gpui_kit::test]
async fn the_first_result_an_unread_search_opens_stays_listed_and_shown_once_read(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let unread = unread_messages(cx, inbox);
    press(cx, *window, "/");
    type_text(cx, *window, "is:unread");
    press(cx, *window, "enter");
    settle(cx, *window);
    assert_eq!(
        (
            shown_uid(cx, inbox),
            selected_row(cx, inbox),
            seen(cx, inbox, unread[0].0),
            row_count(cx, inbox)
        ),
        (unread[0].1, Some(0), true, unread.len())
    );
}

#[gpui_kit::test]
async fn stepping_down_an_unread_search_keeps_only_the_selected_read_message(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let unread = unread_messages(cx, inbox);
    press(cx, *window, "/");
    type_text(cx, *window, "is:unread");
    press(cx, *window, "enter");
    settle(cx, *window);
    press(cx, *window, "j");
    cx.executor().advance_clock(Duration::from_millis(500));
    settle(cx, *window);
    let second = (
        shown_uid(cx, inbox),
        selected_row(cx, inbox),
        seen(cx, inbox, unread[1].0),
    );
    press(cx, *window, "j");
    let third = (
        shown_uid(cx, inbox),
        selected_row(cx, inbox),
        seen(cx, inbox, unread[2].0),
    );
    assert_eq!(
        (second, third, row_count(cx, inbox)),
        (
            (unread[1].1, Some(0), true),
            (unread[2].1, Some(1), false),
            unread.len() - 1
        )
    );
}

#[gpui_kit::test]
async fn an_unread_search_left_open_lists_no_more_than_it_finds_as_unread_mail_arrives(
    cx: &mut TestAppContext,
) {
    let opened = &open_inbox(cx).await;
    press(cx, opened.window, "/");
    type_text(cx, opened.window, "is:unread");
    let later = SystemTime::now() + Duration::from_secs(3600);
    for batch in 0..3 {
        let arriving = (0..100)
            .map(|index| {
                let uid = 1000 + batch * 100 + index;
                let date = later + Duration::from_secs(uid.into());
                (uid, envelope(&format!("Arrival {uid}"), date))
            })
            .collect();
        sync(cx, opened, |store, inbox| {
            store.add_messages(inbox, &unread(arriving)).unwrap();
        });
    }
    assert_eq!(row_count(cx, &opened.inbox), SEARCH_RESULTS + 1);
}

#[gpui_kit::test]
async fn a_message_below_the_selection_read_elsewhere_leaves_an_unread_search(cx: &mut TestAppContext) {
    let now = SystemTime::now();
    let opened = &open_with(cx, |store| {
        seed_with(
            store,
            vec![
                (100, envelope("One", now + Duration::from_secs(60))),
                (101, envelope("Two", now + Duration::from_secs(120))),
            ],
        );
    })
    .await;
    let Opened { window, inbox, .. } = opened;
    press(cx, *window, "/");
    type_text(cx, *window, "is:unread");
    let unread = (row_count(cx, inbox), shown_uid(cx, inbox));
    sync(cx, opened, |store, inbox| {
        let read = FlagUpdate {
            uid: Uid::new(100).unwrap(),
            flags: Flags {
                seen: true,
                ..Flags::default()
            },
            modseq: None,
        };
        store.update_flags(inbox, &[read]).unwrap();
    });
    assert_eq!(
        (row_count(cx, inbox), shown_uid(cx, inbox)),
        (unread.0 - 1, unread.1)
    );
}

#[gpui_kit::test]
async fn a_search_listing_any_word_lists_only_the_message_with_every_word_once_one_arrives(
    cx: &mut TestAppContext,
) {
    let opened = &open_inbox(cx).await;
    let Opened { window, inbox, .. } = opened;
    press(cx, *window, "/");
    type_text(cx, *window, "dentist shipped");
    let any_word = (row_count(cx, inbox), any_word_notice_shown(cx, *window));
    let both = envelope("The dentist shipped your retainer", SystemTime::now());
    sync(cx, opened, |store, inbox| {
        store.add_messages(inbox, &unread(vec![(1000, both)])).unwrap();
    });
    let every_word = (row_count(cx, inbox), any_word_notice_shown(cx, *window));
    assert_eq!((any_word, every_word), ((4, true), (1, false)));
}

#[gpui_kit::test]
async fn the_only_message_an_unread_search_fully_matches_stays_shown_once_read(cx: &mut TestAppContext) {
    let now = SystemTime::now();
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        seed_with(
            store,
            vec![
                (100, envelope("Dentist reminder", now + Duration::from_secs(60))),
                (101, envelope("Parcel shipped", now + Duration::from_secs(120))),
                (
                    102,
                    envelope("Dentist kit shipped", now + Duration::from_secs(180)),
                ),
            ],
        );
    })
    .await;
    press(cx, *window, "/");
    type_text(cx, *window, "is:unread dentist shipped");
    let every_word = row_count(cx, inbox);
    press(cx, *window, "enter");
    settle(cx, *window);
    assert_eq!(
        (
            every_word,
            shown_uid(cx, inbox),
            selected_row(cx, inbox),
            any_word_notice_shown(cx, *window)
        ),
        (1, Some(102), Some(0), true)
    );
}

#[gpui_kit::test]
async fn a_problem_on_the_server_is_shown_as_a_notification(cx: &mut TestAppContext) {
    let opened = open_inbox(cx).await;
    let mail = cx.update(|cx| opened.inbox.read(cx).mail().clone());
    let refused = "The server refused to move 1 message to Trash: protocol error: NO [OVERQUOTA]";
    mail.update(cx, |_, cx| cx.emit(MailEvent::Problem(refused.into())));
    let shown = cx
        .update_window(opened.window, |_, window, cx| window.notifications(cx).len())
        .unwrap();
    assert_eq!(shown, 1);
}

const SERVER_SEARCH_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

const PALETTE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

#[gpui_kit::test]
async fn a_message_whose_body_is_not_downloaded_says_so_while_offline_until_it_arrives(
    cx: &mut TestAppContext,
) {
    let newest = envelope("Not downloaded yet", SystemTime::now() + Duration::from_secs(60));
    let mut added = Vec::new();
    let opened = open_with(cx, |store| added = seed_with(store, vec![(100, newest)])).await;
    let message = added[0];
    let reader = reader(cx, &opened.inbox);
    let offline = cx.update(|cx| reader.read(cx).notice());
    let profile = Profile::scratch(opened.directory.path());
    let mut store = Store::open(&profile.database, &profile.key).unwrap();
    store
        .save_body(message, b"Content-Type: text/plain\r\n\r\nHere at last.\r\n")
        .unwrap();
    let mail = cx.update(|cx| opened.inbox.read(cx).mail().clone());
    mail.update(cx, |_, cx| cx.emit(MailEvent::Body(message)));
    settle(cx, opened.window);
    let text = cx
        .update_window(opened.window, |_, window, _| {
            window.try_find(("plain-text", message.0)).is_some()
        })
        .unwrap();
    assert_eq!(
        (offline.as_deref(), cx.update(|cx| reader.read(cx).notice()), text),
        (Some("Not downloaded – you're offline."), None, true)
    );
}

#[gpui_kit::test]
async fn a_profile_without_accounts_opens_the_welcome(cx: &mut TestAppContext) {
    let opened = open_with(cx, |_| {}).await;
    let (page, button, focus, mark, title, note, caption) = cx
        .update_window(opened.window, |_, window, _| {
            (
                window.find("welcome").bounds(),
                window.try_find("welcome-get-started").is_some(),
                window.find("welcome-get-started").focused(),
                window.try_find("welcome-mark").is_some(),
                window.try_find("welcome-title").is_some(),
                window.try_find("welcome-note").is_some(),
                window.try_find("welcome-credit").is_some(),
            )
        })
        .unwrap();
    let (step, setup) = cx.update(|cx| {
        let inbox = opened.inbox.read(cx);
        (
            inbox.onboarding().map(|onboarding| onboarding.read(cx).step(cx)),
            inbox.setup().is_some(),
        )
    });
    let window_width = cx
        .update_window(opened.window, |_, window, _| window.viewport_size().width)
        .unwrap();
    assert_eq!(
        (
            step,
            setup,
            button,
            focus,
            mark,
            title,
            note,
            caption,
            page.size.width
        ),
        (
            Some(app::onboarding::Step::Welcome),
            false,
            true,
            Some(true),
            true,
            true,
            true,
            false,
            window_width
        )
    );
}

#[gpui_kit::test]
async fn enter_on_the_welcome_asks_for_the_address(cx: &mut TestAppContext) {
    let opened = open_with(cx, |_| {}).await;
    press(cx, opened.window, "enter");
    let address = cx
        .update_window(opened.window, |_, window, _| {
            window.try_find("setup-address").is_some()
        })
        .unwrap();
    assert_eq!(
        cx.update(|cx| {
            let inbox = opened.inbox.read(cx);
            (
                inbox.onboarding().map(|onboarding| onboarding.read(cx).step(cx)),
                inbox.setup().is_some(),
                address,
            )
        }),
        (Some(app::onboarding::Step::Address), false, true)
    );
}

#[gpui_kit::test]
async fn settings_add_account_opens_a_page_that_leads_back_to_settings(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    click(cx, *window, "settings-add-account");
    let title = page_title(cx, *window);
    press(cx, *window, "escape");
    let (page, settings) = cx.update(|cx| {
        let inbox = inbox.read(cx);
        (inbox.setup().is_some(), inbox.settings().is_some())
    });
    assert_eq!(
        (title.as_deref(), page, settings),
        (Some("Which address?"), false, true)
    );
}

fn page_title(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find("page-title")?.label().map(str::to_owned)
    })
    .unwrap()
}

#[gpui_kit::test]
async fn an_account_being_checked_is_not_left_halfway(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let Opened { window, .. } = &open_with(cx, |store| {
        let id = app::demo::seed(store, GENERATED).unwrap();
        let mut account = store
            .accounts()
            .unwrap()
            .into_iter()
            .find(|account| account.id == id)
            .unwrap();
        account.host = "127.0.0.1".into();
        account.port = port;
        store.save_account(&account).unwrap();
    })
    .await;
    press(cx, *window, "ctrl-,");
    for item in ["account-menu-1", "edit-account-1", "setup-password"] {
        click(cx, *window, item);
    }
    type_text(cx, *window, "app-password");
    click(cx, *window, "add-account");
    press(cx, *window, "escape");
    let title = page_title(cx, *window);
    let (saving, back) = cx
        .update_window(*window, |_, window, _| {
            (
                window.find("add-account").disabled(),
                window.find("page-back").disabled(),
            )
        })
        .unwrap();
    drop(silent);
    assert_eq!(
        (title.as_deref(), saving, back),
        (Some("Edit account"), Some(true), Some(true)),
        "leaving mid-check would part the password kept from the account saved"
    );
}

fn focused(cx: &mut TestAppContext, window: AnyWindowHandle, id: (&'static str, u64)) -> Option<bool> {
    cx.update_window(window, |_, window, _| window.find(id).focused())
        .unwrap()
}

#[gpui_kit::test]
async fn enter_moves_the_focus_to_the_reader_and_j_and_k_read_on_from_there(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "enter");
    let reader_focused = focused(cx, *window, ("message-body", NEWEST_NEWSLETTER));
    let first = shown_uid(cx, inbox);
    press(cx, *window, "k");
    let above_the_first = selected_row(cx, inbox);
    press(cx, *window, "j");
    settle(cx, *window);
    let next = (selected_row(cx, inbox), shown_uid(cx, inbox) != first);
    let message = shown_message(cx, inbox).unwrap().0;
    let next_focused = focused(cx, *window, ("message-body", message));
    press(cx, *window, "k");
    let back = (selected_row(cx, inbox), shown_uid(cx, inbox) == first);
    press(cx, *window, "escape");
    press(cx, *window, "j");
    assert_eq!(
        (
            reader_focused,
            above_the_first,
            next,
            next_focused,
            back,
            selected_row(cx, inbox)
        ),
        (
            Some(true),
            Some(0),
            (Some(1), true),
            Some(true),
            (Some(0), true),
            Some(1)
        )
    );
}

#[gpui_kit::test]
async fn j_and_k_typed_into_find_in_message_do_not_leave_the_message(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "enter");
    press(cx, *window, "secondary-f");
    press(cx, *window, "j");
    press(cx, *window, "k");
    press(cx, *window, "j");
    settle(cx, *window);
    let typed = cx
        .update_window(*window, |_, window, _| window.find("find-result").visible())
        .unwrap();
    let while_typing = selected_row(cx, inbox);
    press(cx, *window, "escape");
    press(cx, *window, "j");
    settle(cx, *window);
    assert_eq!(
        (typed, while_typing, selected_row(cx, inbox)),
        (true, Some(0), Some(1))
    );
}

#[gpui_kit::test]
async fn home_and_end_scroll_an_html_body_to_its_top_and_bottom(cx: &mut TestAppContext) {
    let window = open_inbox(cx).await.window;
    press(cx, window, "j");
    settle(cx, window);
    press(cx, window, "enter");
    settle(cx, window);
    let top = first_link_top(cx, window);
    let moved = scrolled_by_each(cx, window, &["end", "end", "home"]);
    assert_eq!(
        (moved[0] > 0., moved[1], first_link_top(cx, window)),
        (true, 0., top)
    );
}

fn first_link_top(cx: &mut TestAppContext, window: AnyWindowHandle) -> f32 {
    cx.update_window(window, |_, window, _| {
        f32::from(window.find(("link", 0usize)).bounds().top())
    })
    .unwrap()
}

/// How far each key scrolls the body, measured by the first link's move up the window.
fn scrolled_by_each(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &[&str]) -> Vec<f32> {
    keys.iter()
        .map(|key| {
            let before = first_link_top(cx, window);
            press(cx, window, key);
            settle(cx, window);
            before - first_link_top(cx, window)
        })
        .collect()
}

#[gpui_kit::test]
async fn the_arrow_keys_scroll_the_reader_a_line_and_the_page_keys_a_page(cx: &mut TestAppContext) {
    let window = open_inbox(cx).await.window;
    press(cx, window, "j");
    settle(cx, window);
    press(cx, window, "enter");
    let moved = scrolled_by_each(
        cx,
        window,
        &["down", "up", "space", "shift-space", "pagedown", "pageup"],
    );
    let (line, page) = (moved[0], moved[2]);
    assert_eq!(
        (line > 0., page > line, moved),
        (true, true, vec![line, -line, page, -page, page, -page])
    );
}

#[gpui_kit::test]
async fn the_page_keys_scroll_a_plain_text_body(cx: &mut TestAppContext) {
    let mut added = Vec::new();
    let Opened { window, .. } = &open_with(cx, |store| {
        added = seed_with(
            store,
            vec![(100, envelope("Long", SystemTime::now() + Duration::from_secs(60)))],
        );
        let long = "A line of the message\r\n".repeat(400);
        let raw = format!("Content-Type: text/plain\r\n\r\n{long}");
        store.save_body(added[0], raw.as_bytes()).unwrap();
    })
    .await;
    press(cx, *window, "enter");
    settle(cx, *window);
    let text_top = |cx: &mut TestAppContext| {
        cx.update_window(*window, |_, window, _| {
            f32::from(window.find(("text-piece", 0usize)).bounds().top())
        })
        .unwrap()
    };
    let before = text_top(cx);
    press(cx, *window, "pagedown");
    settle(cx, *window);
    assert!(text_top(cx) < before);
}

#[gpui_kit::test]
async fn tab_and_shift_tab_move_through_the_links_and_enter_opens_one(cx: &mut TestAppContext) {
    let window = open_inbox(cx).await.window;
    press(cx, window, "enter");
    press(cx, window, "tab");
    let first = focused(cx, window, ("link", 0));
    press(cx, window, "tab");
    let second = focused(cx, window, ("link", 0));
    press(cx, window, "shift-tab");
    let back = focused(cx, window, ("link", 0));
    press(cx, window, "enter");
    assert_eq!(
        (first, second, back, cx.opened_url().as_deref()),
        (
            Some(true),
            Some(false),
            Some(true),
            Some("https://click.example-news.com/?u=1&id=abc")
        )
    );
}

#[gpui_kit::test]
async fn switching_to_simplified_text_from_a_link_keeps_the_keys_working(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "enter");
    press(cx, *window, "tab");
    let link_focused = focused(cx, *window, ("link", 0));
    press(cx, *window, "shift-v");
    settle(cx, *window);
    let reader_focused = focused(cx, *window, ("message-body", NEWEST_NEWSLETTER));
    press(cx, *window, "escape");
    press(cx, *window, "j");
    assert_eq!(
        (link_focused, reader_focused, selected_row(cx, inbox)),
        (Some(true), Some(true), Some(1))
    );
}

#[gpui_kit::test]
async fn a_reply_that_arrives_leaves_the_message_being_read_on_screen(cx: &mut TestAppContext) {
    let (opened, _, _) = &open_thread(cx).await;
    let Opened {
        directory,
        window,
        inbox,
    } = opened;
    press(cx, *window, "enter");
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let mut reply = envelope("Re: Lunch?", SystemTime::now() + Duration::from_secs(120));
    reply.in_reply_to = Some("lunch@example.org".into());
    let reply = MessageSummary {
        uid: Uid::new(102).unwrap(),
        flags: Flags::default(),
        envelope: reply,
        modseq: None,
    };
    let profile = Profile::scratch(directory.path());
    let mut store = Store::open(&profile.database, &profile.key).unwrap();
    let reply = store.add_messages(inbox_id, &[reply]).unwrap()[0];
    let mail = cx.update(|cx| inbox.read(cx).mail().clone());
    mail.update(cx, |_, cx| cx.emit(MailEvent::Changed));
    settle(cx, *window);
    let listed = cx
        .update_window(*window, |_, window, _| {
            window.try_find(("thread-message", reply.0)).is_some()
        })
        .unwrap();
    assert_eq!(
        (
            shown_uid(cx, inbox),
            rows(cx, inbox, inbox_id)[0].uid.map(Uid::get),
            listed
        ),
        (Some(101), Some(102), true)
    );
}

#[gpui_kit::test]
async fn a_reply_to_the_selected_thread_opens_with_enter_and_is_marked_read(cx: &mut TestAppContext) {
    let (opened, _, _) = &open_thread(cx).await;
    let Opened { window, inbox, .. } = opened;
    press(cx, *window, "enter");
    assert_eq!(selected_row(cx, inbox), Some(0));
    let reply = a_reply_arrives(cx, opened);
    press(cx, *window, "enter");
    settle(cx, *window);
    assert_eq!((shown_uid(cx, inbox), seen(cx, inbox, reply)), (Some(102), true));
}

/// Adds an unread reply to the thread [`open_thread`] opens, with 102 as its uid.
fn a_reply_arrives(cx: &mut TestAppContext, opened: &Opened) -> MessageId {
    let mut reply = envelope("Re: Lunch?", SystemTime::now() + Duration::from_secs(120));
    reply.in_reply_to = Some("lunch@example.org".into());
    let mut added = Vec::new();
    sync(cx, opened, |store, inbox| {
        added = store.add_messages(inbox, &unread(vec![(102, reply)])).unwrap();
    });
    added[0]
}

#[gpui_kit::test]
async fn enter_with_a_row_marked_opens_the_newest_message_of_the_thread(cx: &mut TestAppContext) {
    let (opened, _, _) = &open_thread(cx).await;
    let Opened { window, inbox, .. } = opened;
    resize(cx, *window, 900., 700.);
    press(cx, *window, "enter");
    press(cx, *window, "escape");
    press(cx, *window, "x");
    let reply = a_reply_arrives(cx, opened);
    press(cx, *window, "enter");
    settle(cx, *window);
    assert_eq!((shown_uid(cx, inbox), seen(cx, inbox, reply)), (Some(102), true));
}

/// The ids of the messages the list lists, top first.
fn listed_messages(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Vec<MessageId> {
    cx.update(|cx| {
        inbox.update(cx, |inbox, cx| {
            (0..inbox.row_count(cx))
                .filter_map(|row| inbox.message_at_row(row, cx))
                .collect()
        })
    })
}

#[gpui_kit::test]
async fn a_search_narrowing_past_the_cap_keeps_only_the_selected_row_beyond_the_matches(
    cx: &mut TestAppContext,
) {
    let now = SystemTime::now();
    let mut old = Vec::new();
    let opened = &open_with(cx, |store| {
        let mail = [(100, "One"), (101, "Two"), (102, "Three")]
            .map(|(uid, subject)| (uid, envelope(subject, now + Duration::from_secs(uid.into()))));
        old = seed_with(store, mail.into());
    })
    .await;
    let Opened { window, inbox, .. } = opened;
    press(cx, *window, "/");
    type_text(cx, *window, "is:unread");
    press(cx, *window, "enter");
    settle(cx, *window);
    press(cx, *window, "j");
    press(cx, *window, "j");
    let arriving = (0..u32::try_from(SEARCH_RESULTS).unwrap())
        .map(|index| {
            let date = now + Duration::from_secs(3600 + u64::from(index));
            (1000 + index, envelope(&format!("Arrival {index}"), date))
        })
        .collect();
    sync(cx, opened, |store, inbox| {
        store.add_messages(inbox, &unread(arriving)).unwrap();
    });
    let mut expected: Vec<MessageId> = unread_messages(cx, inbox).into_iter().map(|(id, _)| id).collect();
    expected.push(old[0]);
    assert_eq!(
        (listed_messages(cx, inbox), selected_row(cx, inbox)),
        (expected, Some(SEARCH_RESULTS))
    );
}

/// Where the row of `message` is drawn.
fn row_top(cx: &mut TestAppContext, window: AnyWindowHandle, message: MessageId) -> Option<f32> {
    cx.update_window(window, |_, window, _| {
        window
            .try_find(("message", message.0))
            .map(|row| f32::from(row.bounds().top()))
    })
    .unwrap()
}

fn list_offset(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> f32 {
    cx.update(|cx| f32::from(inbox.read(cx).list_scroll_offset(cx)))
}

/// Adds mail newer than everything listed.
fn new_mail_arrives(cx: &mut TestAppContext, opened: &Opened) {
    let later = SystemTime::now() + Duration::from_secs(3600);
    sync(cx, opened, |store, inbox| {
        let mail = vec![(1000, envelope("New", later)), (1001, envelope("Newer", later))];
        store.add_messages(inbox, &unread(mail)).unwrap();
    });
}

#[gpui_kit::test]
async fn new_mail_leaves_the_viewport_of_a_scrolled_list_where_it_is(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    let Opened { window, inbox, .. } = opened;
    cx.update_window(*window, |_, window, cx| {
        window.scroll("list-column", ScrollDelta::Pixels(point(px(0.), px(-500.))), cx);
    })
    .unwrap();
    settle(cx, *window);
    let listed = listed_messages(cx, inbox);
    let drawn: Vec<(MessageId, f32)> = listed
        .into_iter()
        .filter_map(|message| Some((message, row_top(cx, *window, message)?)))
        .collect();
    let (message, top) = drawn[drawn.len() / 2];
    let (offset, selected) = (list_offset(cx, inbox), selected_row(cx, inbox));
    assert!(offset < 0. && selected == Some(0), "{offset} {selected:?}");
    new_mail_arrives(cx, opened);
    assert_eq!(
        (row_top(cx, *window, message), selected_row(cx, inbox)),
        (Some(top), Some(2))
    );
}

#[gpui_kit::test]
async fn a_thread_leaving_from_above_a_scrolled_list_moves_no_row(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    let Opened { window, inbox, .. } = opened;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let above = rows(cx, inbox, inbox_id)[1].uid.unwrap();
    cx.update_window(*window, |_, window, cx| {
        window.scroll("list-column", ScrollDelta::Pixels(point(px(0.), px(-500.))), cx);
    })
    .unwrap();
    settle(cx, *window);
    let drawn = |cx: &mut TestAppContext| -> Vec<(MessageId, f32)> {
        listed_messages(cx, inbox)
            .into_iter()
            .filter_map(|message| Some((message, row_top(cx, *window, message)?)))
            .collect()
    };
    let before = drawn(cx);
    let (message, top) = before[before.len() / 2];
    sync(cx, opened, |store, inbox| {
        store.remove_messages(inbox, &[above]).unwrap();
    });
    let collapsing = cx.update(|cx| inbox.read(cx).row_collapsing(cx));
    assert_eq!((row_top(cx, *window, message), collapsing), (Some(top), false));
}

#[gpui_kit::test]
async fn new_mail_under_a_new_day_leaves_the_first_row_in_view_where_it_is(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    let Opened { window, inbox, .. } = opened;
    for (density, days) in [(Density::Comfortable, 2), (Density::Compact, 4)] {
        if density == Density::Compact {
            press(cx, *window, "ctrl-,");
            click_area(cx, *window, "Appearance");
            click(cx, *window, "density-compact");
            press(cx, *window, "escape");
        }
        assert_eq!(cx.update(|cx| app::settings::density(cx)), density);
        cx.update_window(*window, |_, window, cx| {
            window.scroll("list-column", ScrollDelta::Pixels(point(px(0.), px(-110.))), cx);
        })
        .unwrap();
        settle(cx, *window);
        assert!(list_offset(cx, inbox) < 0.);
        let first = listed_messages(cx, inbox)
            .into_iter()
            .find_map(|message| Some((message, row_top(cx, *window, message)?)))
            .expect("a row in view");
        let date = SystemTime::now() + Duration::from_secs(days * 24 * 3600);
        sync(cx, opened, |store, inbox| {
            let uid = 2000 + u32::try_from(days).unwrap();
            let mail = vec![(uid, envelope("On another day", date))];
            store.add_messages(inbox, &unread(mail)).unwrap();
        });
        assert_eq!(row_top(cx, *window, first.0), Some(first.1), "{density:?}");
    }
}

#[gpui_kit::test]
async fn new_mail_appears_at_the_top_of_a_list_scrolled_to_the_top(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    let Opened { window, inbox, .. } = opened;
    let listed = listed_messages(cx, inbox);
    let below = listed.len() - 3;
    for _ in 0..below {
        press(cx, *window, "j");
        settle(cx, *window);
    }
    cx.update_window(*window, |_, window, cx| {
        window.scroll(
            "list-column",
            ScrollDelta::Pixels(point(px(0.), px(100_000.))),
            cx,
        );
    })
    .unwrap();
    settle(cx, *window);
    assert_eq!(
        (
            list_offset(cx, inbox),
            selected_row(cx, inbox),
            row_top(cx, *window, listed[below])
        ),
        (0., Some(below), None)
    );
    new_mail_arrives(cx, opened);
    let newest = listed_messages(cx, inbox)[0];
    assert!(row_top(cx, *window, newest).is_some());
    assert_eq!(
        (list_offset(cx, inbox), selected_row(cx, inbox)),
        (0., Some(below + 2))
    );
}

#[gpui_kit::test]
async fn moving_past_a_message_leaves_it_unread_and_the_one_stopped_on_is_marked_read(
    cx: &mut TestAppContext,
) {
    let now = SystemTime::now();
    let mut added = Vec::new();
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        added = seed_with(
            store,
            vec![
                (100, envelope("One", now + Duration::from_secs(60))),
                (101, envelope("Two", now + Duration::from_secs(120))),
                (102, envelope("Three", now + Duration::from_secs(180))),
            ],
        );
    })
    .await;
    press(cx, *window, "j");
    press(cx, *window, "j");
    cx.executor().advance_clock(Duration::from_secs(2));
    settle(cx, *window);
    let read: Vec<_> = added.iter().map(|message| seen(cx, inbox, *message)).collect();
    assert_eq!(read, [true, false, false]);
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    settle(cx, window);
}

#[gpui_kit::test]
async fn compact_rows_chosen_in_settings_apply_at_once_and_are_kept_in_the_store(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Appearance");
    click(cx, *window, "density-compact");
    press(cx, *window, "escape");
    let (shown, kept, open) = cx.update(|cx| {
        let store = inbox.read(cx).mail().read(cx).store();
        (
            app::settings::density(cx),
            store.settings().unwrap().density,
            inbox.read(cx).settings().is_some(),
        )
    });
    assert_eq!((shown, kept, open), (Density::Compact, Density::Compact, false));
}

#[gpui_kit::test]
async fn settings_shows_a_contacts_key(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_with(cx, |store| {
        app::demo::seed(store, 0).unwrap();
        let key = mail_pgp::PublicKey::from_armored(include_str!("fixtures/bob-and-boss.pub.asc")).unwrap();
        store
            .import_public_key("carol@example.org", &key.to_bytes().unwrap())
            .unwrap();
    })
    .await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Encryption");
    let height = cx
        .update_window(*window, |_, window, _| {
            window
                .try_find("copy-key-carol@example.org")
                .map(|button| button.bounds().size.height)
        })
        .unwrap();
    assert!(
        height.is_some_and(|height| height > px(0.)),
        "no visible key row: {height:?}"
    );
}

#[gpui_kit::test]
async fn settings_offers_a_new_key_beside_an_expired_one_and_still_exports_that(cx: &mut TestAppContext) {
    let mut expired = None;
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        app::demo::seed(store, 0).unwrap();
        let owner = store.accounts().unwrap()[0]
            .identities
            .default_identity()
            .address();
        let key = mail_pgp::testing::TestKey::new(&[&owner.email])
            .certify(1, Some(10))
            .save(&mut app::openpgp::Keys(store));
        expired = Some((owner.email, key.fingerprint()));
    })
    .await;
    let (email, fingerprint) = expired.unwrap();
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Encryption");
    let named = |name: String| ElementId::Name(name.into());
    let buttons = [
        named(format!("generate-key-{email}")),
        named(format!("export-key-{fingerprint}")),
        named(format!("export-key-{email}")),
    ];
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(*window, |_, window, cx| {
            window.render_frame(cx);
            buttons.clone().map(|button| window.try_find(button).is_some())
        })
        .unwrap()
    };
    let before = shown(cx);
    cx.update_window(*window, |_, window, cx| window.click(buttons[0].clone(), cx))
        .unwrap();
    settle(cx, *window);
    let after = shown(cx);
    let keys = cx.update(|cx| {
        inbox
            .read(cx)
            .mail()
            .read(cx)
            .store()
            .secret_keys()
            .unwrap()
            .len()
    });
    assert_eq!(
        (before, after, keys),
        ([true, true, false], [false, true, true], 2)
    );
}

#[gpui_kit::test]
async fn a_cancelled_export_stores_no_backup_date(cx: &mut TestAppContext) {
    let mut own = None;
    let Opened {
        directory,
        window,
        inbox,
    } = &open_with(cx, |store| {
        app::demo::seed(store, 0).unwrap();
        let owner = store.accounts().unwrap()[0]
            .identities
            .default_identity()
            .address();
        let key = mail_pgp::generate_key(&owner, &mut app::openpgp::Keys(store)).unwrap();
        own = Some((owner.email, key.fingerprint()));
    })
    .await;
    let (email, fingerprint) = own.unwrap();
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Encryption");
    cx.update_window(*window, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::Name(format!("export-key-{email}").into()), cx);
    })
    .unwrap();
    settle(cx, *window);
    type_text(cx, *window, "correct horse");
    let mut export_to = |to: Option<std::path::PathBuf>| {
        click(cx, *window, "finish-export");
        cx.simulate_new_path_selection(move |_| to);
        settle(cx, *window);
        cx.update(|cx| {
            let store = inbox.read(cx).mail().read(cx).store();
            store.key_backup(&fingerprint.0).unwrap().is_some()
        })
    };
    let cancelled = export_to(None);
    let written = export_to(Some(directory.path().join("backup.asc")));
    assert_eq!((cancelled, written), (false, true));
}

#[gpui_kit::test]
async fn settings_offers_a_new_key_to_an_address_whose_key_cannot_sign(cx: &mut TestAppContext) {
    use mail_pgp::testing::{Subkey, TestKey};
    let mut owner = String::new();
    let Opened { window, .. } = &open_with(cx, |store| {
        app::demo::seed(store, 0).unwrap();
        let accounts = store.accounts().unwrap();
        owner.clone_from(&accounts[0].identities.default_identity().email);
        TestKey::with_signing_subkey(&[&owner])
            .bind(Subkey::Signing, 1, Some(10))
            .save(&mut app::openpgp::Keys(store));
    })
    .await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Encryption");
    let generate = ElementId::Name(format!("generate-key-{owner}").into());
    let offered = cx
        .update_window(*window, |_, window, _| window.try_find(generate).is_some())
        .unwrap();
    assert!(offered);
}

#[gpui_kit::test]
async fn settings_removes_your_smime_certificate_only_once_you_confirm(cx: &mut TestAppContext) {
    let ann = mail_smime::testing::Ca::new("Test CA").issue("ann@example.org");
    let fingerprint = ann.certificate().fingerprint();
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        app::demo::seed(store, 0).unwrap();
        store
            .save_smime_identity(&fingerprint, ann.key_der(), &ann.chain_der().unwrap())
            .unwrap();
    })
    .await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Encryption");
    let remove = ElementId::Name(format!("remove-certificate-{fingerprint}").into());
    cx.update_window(*window, |_, window, cx| {
        window.render_frame(cx);
        window.click(remove, cx);
    })
    .unwrap();
    settle(cx, *window);
    let kept = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let mail = inbox.read(cx).mail().read(cx);
            mail.store().smime_identities().unwrap().len()
        })
    };
    let asked = cx
        .update_window(*window, |_, window, cx| window.has_active_dialog(cx))
        .unwrap();
    let before = kept(cx);
    click(cx, *window, "ok");
    assert_eq!((asked, before, kept(cx)), (true, 1, 0));
}

#[gpui_kit::test]
async fn settings_lists_a_contacts_certificate(cx: &mut TestAppContext) {
    let carol = mail_smime::testing::Ca::new("Test CA").issue("carol@example.org");
    let fingerprint = carol.certificate().fingerprint();
    let Opened { window, .. } = &open_with(cx, |store| {
        app::demo::seed(store, 0).unwrap();
        store
            .save_smime_certificate("carol@example.org", &carol.certificate().to_der().unwrap(), 0)
            .unwrap();
    })
    .await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Encryption");
    let remove = ElementId::Name(format!("remove-certificate-{fingerprint}").into());
    let height = cx
        .update_window(*window, |_, window, _| {
            window.try_find(remove).map(|button| button.bounds().size.height)
        })
        .unwrap();
    assert!(
        height.is_some_and(|height| height > px(0.)),
        "no visible certificate row: {height:?}"
    );
}

#[gpui_kit::test]
async fn settings_open_in_the_sheet_with_the_areas_in_the_sidebar(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    settle(cx, *window);
    let areas = sidebar_labels(cx, *window);
    let shell = ["top-bar", "sheet"].map(|id| find_in(cx, *window, id).is_some());
    let sheet = bounds_of(cx, *window, "sheet");
    click_area(cx, *window, "Encryption");
    let title = find_in(cx, *window, "settings-title").expect("the view has a title");
    let titled = (
        title.label().map(str::to_owned),
        title.bounds().size.height,
        sheet.contains(&title.bounds().origin),
    );
    press(cx, *window, "escape");
    let open = cx.update(|cx| inbox.read(cx).settings().is_some());
    assert_eq!(
        (areas, shell, titled, open),
        (
            app::settings::Area::ALL
                .map(|area| area.label().to_owned())
                .to_vec(),
            [true, true],
            (Some("Encryption".to_owned()), px(32.), true),
            false
        )
    );
}

/// How far the settings column stands from the left and the top of its view, and how wide it is.
fn settings_column(cx: &mut TestAppContext, window: AnyWindowHandle, area: &str) -> [f32; 3] {
    let view = ElementId::Name(format!("settings-view/{area}").into());
    let view = find_in(cx, window, view).expect("the area shows").bounds();
    let column = bounds_of(cx, window, "settings-column");
    [
        column.left() - view.left(),
        column.top() - view.top(),
        column.size.width,
    ]
    .map(f32::from)
}

#[gpui_kit::test]
async fn every_area_but_about_stands_in_the_one_column(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    let areas = app::settings::Area::ALL
        .into_iter()
        .filter(|&area| area != app::settings::Area::About)
        .map(app::settings::Area::label);
    for (size, expected) in [
        ((1280., 800.), [56., 36., 720.]),
        ((900., 700.), [28., 32., 720.]),
    ] {
        resize(cx, *window, size.0, size.1);
        cx.executor().advance_clock(Duration::from_secs(1));
        settle(cx, *window);
        for area in areas.clone() {
            click_area(cx, *window, area);
            assert_eq!(settings_column(cx, *window, area), expected, "{area} at {size:?}");
        }
    }
}

#[gpui_kit::test]
async fn no_settings_area_reaches_past_the_sheet_of_a_narrow_window(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_with(cx, |store| {
        for _ in 0..2 {
            app::demo::seed(store, 0).unwrap();
        }
        let long = format!("{}@a-long-domain-name.example.org", "correspondent".repeat(4));
        store
            .change_settings(|settings| {
                settings.agents.enabled = true;
                settings.agents.allow_recipient(&long, true);
                settings
                    .categories
                    .rename(engine::Category::Forums, &"A long name ".repeat(12));
            })
            .unwrap();
        let key = mail_pgp::PublicKey::from_armored(include_str!("fixtures/bob-and-boss.pub.asc")).unwrap();
        store.import_public_key(&long, &key.to_bytes().unwrap()).unwrap();
    })
    .await;
    press(cx, *window, "ctrl-,");
    resize(cx, *window, 900., 700.);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx, *window);
    for area in app::settings::Area::ALL.map(app::settings::Area::label) {
        click_area(cx, *window, area);
        let sheet = bounds_of(cx, *window, "sheet");
        let column = bounds_of(cx, *window, "settings-column");
        assert!(sheet.right() - column.right() >= px(28.), "{area}: {column:?}");
        let past: Vec<_> = cx
            .update_window(*window, |_, window, _| {
                gpui_kit::base::test_support::snapshots(window)
                    .into_iter()
                    .map(|element| element.bounds())
                    .filter(|bounds| sheet.contains(&bounds.origin) && bounds.right() > sheet.right())
                    .collect()
            })
            .unwrap();
        assert_eq!(past, [], "{area}");
    }
}

#[gpui_kit::test]
async fn inbox_settings_have_the_categories_downloads_and_junk_and_accounts_only_accounts(
    cx: &mut TestAppContext,
) {
    let Opened { window, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    settle(cx, *window);
    let areas = sidebar_labels(cx, *window);
    let parts = [
        "account-1",
        "category-row-updates",
        "categories-on-server",
        "max-body",
        "junk-filter-1",
        "junk-trust-1",
    ];
    let shown = |cx: &mut TestAppContext, area| {
        click_area(cx, *window, area);
        parts.map(|id| is_shown(cx, *window, id))
    };
    assert_eq!(areas[..3], ["Accounts", "Appearance", "Inbox"]);
    assert_eq!(
        [shown(cx, "Accounts"), shown(cx, "Inbox")],
        [
            [true, false, false, false, false, false],
            [false, true, true, true, true, true]
        ]
    );
}

#[gpui_kit::test]
async fn a_setting_saves_itself_and_shows_saved(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Appearance");
    let before = find_in(cx, *window, "settings-saved").is_some();
    click(cx, *window, "density-compact");
    let stamp = find_in(cx, *window, "settings-saved").and_then(|stamp| stamp.label().map(str::to_owned));
    let kept = cx.update(|cx| inbox.read(cx).mail().read(cx).store().settings().unwrap().density);
    assert_eq!(
        (before, stamp, kept),
        (false, Some("Saved".to_owned()), Density::Compact)
    );
}

/// The demo account's identities in the store: address, name and signature, the default first.
fn stored_identities(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Vec<[String; 3]> {
    cx.update(|cx| {
        let store = inbox.read(cx).mail().read(cx).store();
        let identities = store.accounts().unwrap().remove(0).identities;
        let default = identities.default_identity();
        let mut all = identities.all();
        all.sort_by_key(|identity| *identity != default);
        all.into_iter()
            .map(|identity| {
                [
                    identity.email,
                    identity.name.unwrap_or_default(),
                    identity.signature,
                ]
            })
            .collect()
    })
}

#[gpui_kit::test]
async fn identities_are_added_edited_made_default_and_removed_in_settings(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Compose");
    let own = ["demo1@example.org", "Ada Lovelace", ""].map(str::to_owned);
    let work = |signature: &str| ["ada@work.example", "Ada Lovelace", signature].map(str::to_owned);

    click(cx, *window, "add-identity-1");
    type_text(cx, *window, "ada@work.example");
    click(cx, *window, "identity-signature");
    type_text(cx, *window, "Ada");
    click(cx, *window, "finish-identity");
    let added = (
        stored_identities(cx, inbox),
        is_shown(cx, *window, "settings-saved"),
    );

    click(cx, *window, "identity-menu-ada@work.example");
    click(cx, *window, "edit-identity-ada@work.example");
    click(cx, *window, "identity-signature");
    press(cx, *window, "ctrl-a");
    type_text(cx, *window, "Ada, at work");
    click(cx, *window, "finish-identity");
    let edited = stored_identities(cx, inbox);

    click(cx, *window, "identity-menu-ada@work.example");
    click(cx, *window, "default-identity-ada@work.example");
    let default = (
        stored_identities(cx, inbox),
        is_shown(cx, *window, "default-ada@work.example"),
    );

    click(cx, *window, "identity-menu-demo1@example.org");
    click(cx, *window, "remove-identity-demo1@example.org");
    let asked = dialog(cx, *window);
    click(cx, *window, "ok");
    click(cx, *window, "identity-menu-ada@work.example");
    let left = (stored_identities(cx, inbox), menu_items(cx, *window));

    let signed = work("Ada, at work");
    assert_eq!(added, (vec![own.clone(), work("Ada")], true));
    assert_eq!(edited, [own.clone(), signed.clone()]);
    assert_eq!(default, (vec![signed.clone(), own], true));
    assert_eq!(
        asked,
        (
            Some("Remove \u{201c}demo1@example.org\u{201d}?".to_owned()),
            Some("Remove".to_owned())
        )
    );
    assert_eq!(
        left,
        (vec![signed], vec!["Edit".to_owned(), "Make default".to_owned()]),
        "the last identity can't be removed"
    );
}

#[gpui_kit::test]
async fn an_address_two_accounts_send_from_is_made_default_only_for_the_one_whose_row_is_used(
    cx: &mut TestAppContext,
) {
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        for _ in 0..2 {
            app::demo::seed(store, 0).unwrap();
        }
        for mut account in store.accounts().unwrap() {
            let shared = Identity {
                email: "ada@work.example".into(),
                ..account.identities.default_identity()
            };
            assert!(account.identities.add(shared));
            store.save_account(&account).unwrap();
        }
    })
    .await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Compose");
    cx.update_window(*window, |_, window, cx| {
        window.render_frame(cx);
        window
            .within("identities-2")
            .click("identity-menu-ada@work.example", cx);
    })
    .unwrap();
    settle(cx, *window);
    click(cx, *window, "default-identity-ada@work.example");
    let defaults = cx.update(|cx| {
        let accounts = inbox.read(cx).mail().read(cx).store().accounts().unwrap();
        accounts
            .iter()
            .map(|account| account.identities.default_identity().email)
            .collect::<Vec<_>>()
    });
    assert_eq!(defaults, ["demo1@example.org", "ada@work.example"]);
}

#[gpui_kit::test]
async fn settings_refuses_an_address_the_account_already_sends_from(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Compose");
    click(cx, *window, "add-identity-1");
    type_text(cx, *window, "Demo1@Example.org");
    press(cx, *window, "enter");
    settle(cx, *window);
    let error = find_in(cx, *window, "identity-error").and_then(|error| error.label().map(str::to_owned));
    let kept = stored_identities(cx, inbox).len();
    press(cx, *window, "escape");
    settle(cx, *window);
    let after = (
        is_shown(cx, *window, "identity-email"),
        cx.update(|cx| inbox.read(cx).settings().is_some()),
    );
    assert_eq!(
        (error.as_deref(), kept, after),
        (
            Some("The account already sends from Demo1@Example.org."),
            1,
            (false, true)
        ),
        "Esc closes the form and stays in Settings"
    );
}

/// The labels of the open menu's items, in order.
fn menu_items(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .filter_map(|item| item.label().map(str::to_owned))
            .collect()
    })
    .unwrap()
}

/// Clicks Settings' `area` in the sidebar.
fn click_area(cx: &mut TestAppContext, window: AnyWindowHandle, area: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let (row, _) = sidebar_item(window, "settings", area);
        window.click(row, cx);
    })
    .unwrap();
    settle(cx, window);
}

/// The open dialog's name, and its confirming button's label.
fn dialog(cx: &mut TestAppContext, window: AnyWindowHandle) -> (Option<String>, Option<String>) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let title = window
            .find_all_by_role(Role::AlertDialog)
            .first()
            .and_then(|dialog| dialog.label().map(str::to_owned));
        let ok = window.try_find("ok").and_then(|ok| ok.label().map(str::to_owned));
        (title, ok)
    })
    .unwrap()
}

#[gpui_kit::test]
async fn an_account_is_renamed_in_its_row_and_escape_keeps_the_old_name(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let name = |cx: &mut TestAppContext| cx.update(|cx| inbox.read(cx).mail().read(cx).accounts()[0].label());
    press(cx, *window, "ctrl-,");
    let field = |cx: &mut TestAppContext| find_in(cx, *window, "account-name").is_some();
    let mut steps = Vec::new();
    for (typed, key) in [("Work", "enter"), ("Play", "escape")] {
        click(cx, *window, "account-menu-1");
        click(cx, *window, "rename-account-1");
        press(cx, *window, "ctrl-a");
        let asked = field(cx);
        type_text(cx, *window, typed);
        press(cx, *window, key);
        steps.push((asked, field(cx), name(cx)));
    }
    let open = cx.update(|cx| inbox.read(cx).settings().is_some());
    assert_eq!((steps, open), (vec![(true, false, "Work".to_owned()); 2], true));
}

#[gpui_kit::test]
async fn the_account_menu_ends_with_remove_and_its_confirm_names_the_account(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    let row = find_in(cx, *window, "account-1").is_some();
    click(cx, *window, "account-menu-1");
    let items = menu_items(cx, *window);
    click(cx, *window, "remove-account-1");
    let asked = dialog(cx, *window);
    let kept = cx.update(|cx| inbox.read(cx).mail().read(cx).accounts().len());
    assert_eq!(
        (row, items, asked, kept),
        (
            true,
            [
                "Test connection",
                "Edit account\u{2026}",
                "Rename",
                "Your photo\u{2026}",
                "Remove account\u{2026}"
            ]
            .map(str::to_owned)
            .to_vec(),
            (
                Some("Remove \u{201c}demo1@example.org\u{201d}?".to_owned()),
                Some("Remove".to_owned())
            ),
            1
        )
    );
}

fn message_id(cx: &mut TestAppContext, inbox: &Entity<Inbox>, mailbox: MailboxId, row: usize) -> u64 {
    rows(cx, inbox, mailbox)[row].message.0
}

fn ask(cx: &mut TestAppContext, window: AnyWindowHandle, command: &str) {
    press(cx, window, PALETTE_KEY);
    cx.update_window(window, |_, window, cx| window.input(command, cx))
        .unwrap();
    cx.run_until_parked();
    press(cx, window, "enter");
    settle(cx, window);
}

fn type_in_focus(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    cx.run_until_parked();
}

fn names(cx: &mut TestAppContext, inbox: &Entity<Inbox>) -> Vec<String> {
    cx.update(|cx| {
        let mail = inbox.read(cx).mail().read(cx);
        let account = mail.accounts()[0].account.id;
        let mut names: Vec<String> = mail
            .store()
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .map(|(_, mailbox)| mailbox.name)
            .collect();
        names.sort();
        names
    })
}

#[gpui_kit::test]
async fn x_marks_threads_and_archive_moves_all_of_them(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let archive = mailbox(cx, inbox, MailboxRole::Archive);
    press(cx, *window, "x");
    press(cx, *window, "j");
    press(cx, *window, "j");
    press(cx, *window, "x");
    press(cx, *window, "e");
    assert_eq!(rows(cx, inbox, archive).len(), 2);
}

#[gpui_kit::test]
async fn shift_click_marks_a_range_and_ctrl_click_toggles_one(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    let ids: Vec<u64> = (0..4).map(|row| message_id(cx, inbox, inbox_id, row)).collect();
    let click = |cx: &mut TestAppContext, id: u64, modifiers: fn(&gpui_kit::App) -> Modifiers| {
        cx.update_window(*window, |_, window, cx| {
            let modifiers = modifiers(cx);
            window.click_with_modifiers(("message", id), modifiers, cx);
        })
        .unwrap();
        settle(cx, *window);
    };
    click(cx, ids[0], |_| Modifiers::default());
    click(cx, ids[2], |_| Modifiers::shift());
    click(cx, ids[1], Modifiers::secondary_key);
    press(cx, *window, "e");
    let archive = mailbox(cx, inbox, MailboxRole::Archive);
    let archived: Vec<u64> = rows(cx, inbox, archive).iter().map(|row| row.message.0).collect();
    let mut archived_sorted = archived;
    archived_sorted.sort_unstable();
    let mut expected = vec![ids[0], ids[2]];
    expected.sort_unstable();
    assert_eq!(archived_sorted, expected);
}

#[gpui_kit::test]
async fn marking_several_threads_read_and_unread_acts_on_all_of_them(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    press(cx, *window, "x");
    press(cx, *window, "j");
    press(cx, *window, "x");
    press(cx, *window, "u");
    let read: Vec<bool> = rows(cx, inbox, inbox_id)[..3]
        .iter()
        .map(|row| row.unread)
        .collect();
    press(cx, *window, "u");
    let unread: Vec<bool> = rows(cx, inbox, inbox_id)[..3]
        .iter()
        .map(|row| row.unread)
        .collect();
    assert_eq!(
        (read[..2].to_vec(), unread[..2].to_vec()),
        (vec![false; 2], vec![true; 2])
    );
}

#[gpui_kit::test]
async fn v_picks_a_mailbox_to_move_the_selected_thread_to(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let trash = mailbox(cx, inbox, MailboxRole::Trash);
    press(cx, *window, "v");
    type_in_focus(cx, *window, "Trash");
    press(cx, *window, "enter");
    settle(cx, *window);
    assert_eq!(rows(cx, inbox, trash).len(), 1);
}

#[gpui_kit::test]
async fn dragging_marked_threads_onto_a_mailbox_moves_them(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let (inbox_id, archive) = (
        mailbox(cx, inbox, MailboxRole::Inbox),
        mailbox(cx, inbox, MailboxRole::Archive),
    );
    let first = message_id(cx, inbox, inbox_id, 0);
    let second = message_id(cx, inbox, inbox_id, 1);
    press(cx, *window, "x");
    press(cx, *window, "j");
    press(cx, *window, "x");
    cx.update_window(*window, |_, window, cx| {
        let (target, _) = sidebar_item(window, "demo1@example.org", "Archive");
        window.drag_to(("message", first), target, cx);
    })
    .unwrap();
    settle(cx, *window);
    let mut moved: Vec<u64> = rows(cx, inbox, archive).iter().map(|row| row.message.0).collect();
    moved.sort_unstable();
    let mut expected = vec![first, second];
    expected.sort_unstable();
    assert_eq!(moved, expected);
}

#[gpui_kit::test]
async fn mark_all_read_reads_every_message_of_the_mailbox(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    ask(cx, *window, "Mark all");
    let unread = cx.update(|cx| {
        let store = inbox.read(cx).mail().read(cx).store();
        store.unread_uids(inbox_id).unwrap().len()
    });
    assert_eq!(unread, 0);
}

#[gpui_kit::test]
async fn a_new_folder_is_listed_and_shown(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    ask(cx, *window, "New folder");
    type_in_focus(cx, *window, "Receipts");
    press(cx, *window, "enter");
    settle(cx, *window);
    let shown = cx.update(|cx| inbox.read(cx).current_mailbox());
    let receipts = cx.update(|cx| {
        let mail = inbox.read(cx).mail().read(cx);
        let account = mail.accounts()[0].account.id;
        let mailboxes = mail.store().mailboxes(account).unwrap();
        mailboxes
            .into_iter()
            .find(|(_, m)| m.name == "Receipts")
            .map(|(id, _)| id)
    });
    assert_eq!((receipts.is_some(), shown == receipts), (true, true));
}

#[gpui_kit::test]
async fn a_folder_is_renamed(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    ask(cx, *window, "New folder");
    type_in_focus(cx, *window, "Receipts");
    press(cx, *window, "enter");
    settle(cx, *window);
    ask(cx, *window, "Rename this folder");
    press(cx, *window, "ctrl-a");
    type_in_focus(cx, *window, "Bills");
    press(cx, *window, "enter");
    settle(cx, *window);
    let renamed = names(cx, inbox);
    assert_eq!(
        (
            renamed.contains(&"Bills".to_owned()),
            renamed.contains(&"Receipts".to_owned()),
        ),
        (true, false)
    );
}

#[gpui_kit::test]
async fn a_deleted_folder_is_gone_and_the_inbox_is_shown(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let inbox_id = mailbox(cx, inbox, MailboxRole::Inbox);
    ask(cx, *window, "New folder");
    type_in_focus(cx, *window, "Receipts");
    press(cx, *window, "enter");
    settle(cx, *window);
    ask(cx, *window, "Delete this folder");
    press(cx, *window, "enter");
    settle(cx, *window);
    let shown = cx.update(|cx| inbox.read(cx).current_mailbox());
    assert_eq!(
        (names(cx, inbox).contains(&"Receipts".to_owned()), shown),
        (false, Some(inbox_id))
    );
}

/// The reader toolbar's buttons, left to right.
const TOOLBAR: [&str; 6] = ["archive", "delete", "junk", "snooze", "move", "read"];

fn toolbar_buttons(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<ElementSnapshot> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        TOOLBAR.map(|id| window.find(id)).to_vec()
    })
    .unwrap()
}

#[gpui_kit::test]
async fn the_reader_toolbar_groups_labelled_32_px_buttons_split_by_rules(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let buttons = toolbar_buttons(cx, *window);
    let toolbar = bounds_of(cx, *window, "reader-toolbar");
    let header = bounds_of(cx, *window, "reader-header");
    let names: Vec<_> = buttons.iter().filter_map(ElementSnapshot::label).collect();
    assert_eq!(names[..5], ["Archive", "Delete", "Junk", "Snooze", "Move"]);
    assert!(names[5].starts_with("Mark "), "{names:?}");
    let bounds: Vec<_> = buttons.iter().map(ElementSnapshot::bounds).collect();
    assert!(
        bounds
            .iter()
            .zip(TOOLBAR)
            .all(|(button, id)| button.size.height == px(32.)
                && (button.size.width > px(32.)) == (id != "junk")),
        "32 px buttons, all but Junk labelled: {bounds:?}"
    );
    let gap = |left: usize| bounds[left + 1].left() - bounds[left].right();
    assert!(
        gap(0) == gap(1) && gap(2) > gap(1) && gap(4) > gap(3) && gap(2) == gap(4),
        "a rule splits Archive Delete Junk | Snooze Move | Mark unread: {bounds:?}"
    );
    assert_eq!(toolbar.size.height, px(48.));
    assert!(
        toolbar.bottom() <= header.top(),
        "toolbar {toolbar:?} over header {header:?}"
    );
}

fn check_toolbar_icons(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let buttons = toolbar_buttons(cx, window);
    let sizes: Vec<_> = buttons.iter().map(|button| button.bounds().size).collect();
    assert!(
        sizes.iter().all(|button| *button == size(px(32.), px(32.))),
        "icons alone: {sizes:?}"
    );
    let names: Vec<_> = buttons.iter().map(ElementSnapshot::label).collect();
    let tooltips: Vec<_> = buttons.iter().map(ElementSnapshot::description).collect();
    assert_eq!(names, tooltips);
    assert_eq!(names[0], Some("Archive"));
    assert!(names.iter().all(Option::is_some), "{names:?}");
}

#[gpui_kit::test]
async fn below_1200_px_every_button_of_the_reader_toolbar_is_an_icon_with_its_name_and_a_tooltip(
    cx: &mut TestAppContext,
) {
    let Opened { window, .. } = &open_inbox(cx).await;
    resize(cx, *window, 1100., 800.);
    check_toolbar_icons(cx, *window);
}

/// One pane has room for the icons alone beside the count of checked rows.
#[gpui_kit::test]
async fn at_900_px_every_toolbar_button_is_an_icon_with_its_name_and_a_tooltip(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    resize(cx, *window, 900., 700.);
    press(cx, *window, "x");
    settle(cx, *window);
    check_toolbar_icons(cx, *window);
}

/// Turns `Show keys on buttons` on or off, as another window of the app would.
fn show_keys(cx: &mut TestAppContext, opened: &Opened, on: bool) {
    cx.update(|cx| {
        let mail = opened.inbox.read(cx).mail().clone();
        mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.show_keys = on, cx)
        })
    })
    .unwrap();
    settle(cx, opened.window);
}

/// The key `chord` as the app shows it, with Cmd in place of Ctrl on macOS.
fn key(chord: &'static str) -> String {
    let mut stroke = Keystroke::parse(chord).unwrap();
    if cfg!(target_os = "macos") {
        let modifiers = &mut stroke.modifiers;
        std::mem::swap(&mut modifiers.control, &mut modifiers.platform);
    }
    Kbd::format(&stroke)
}

/// The small texts drawn inside the element `id`, such as a key.
fn texts_in(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Vec<String> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        texts(window)
            .into_iter()
            .filter(|text| text.path().contains(&ElementId::from(id)))
            .map(|text| text.text().to_owned())
            .collect()
    })
    .unwrap()
}

/// The boxes in the popovers' colour, a second after the pointer last moved.
fn popovers(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<Bounds<ScaledPixels>> {
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx, window);
    cx.update_window(window, |_, window, cx| {
        let popover = Background::from(cx.theme().popover);
        let quads = window.painted_quads().into_iter();
        quads
            .filter(|quad| quad.background == popover)
            .map(|quad| quad.bounds)
            .collect()
    })
    .unwrap()
}

/// What resting the pointer on `id` shows: the tooltip's text, and how many characters its key has.
/// Tests can't read the key, but their text system draws every character 0.6 em wide, so the
/// tooltip's width counts them.
fn tooltip(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<(String, usize)> {
    pointer(
        cx,
        window,
        gpui_kit::MouseMoveEvent {
            position: point(px(1.), px(1.)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        },
    );
    let before = popovers(cx, window);
    cx.update_window(window, |_, window, cx| window.hover(id, cx))
        .unwrap();
    let mut added = popovers(cx, window);
    added.retain(|bounds| !before.contains(bounds));
    added.dedup();
    let described = cx
        .update_window(window, |_, window, _| {
            let text = window.find(id).description().map(str::to_owned);
            text.map(|text| (text, window.scale_factor()))
        })
        .unwrap();
    let (tip, (text, scale)) = match (&added[..], described) {
        ([], None) => return None,
        ([tip], Some(described)) => (tip, described),
        (added, described) => panic!("{id}: {described:?} drawn at {added:?}"),
    };
    let (text_character, key_character, edges, gap) = (0.6 * 14., 0.6 * 12., 2. * 9., 12.);
    let mut left = tip.size.width.as_f32() / scale - edges;
    left -= text.chars().map(|_| text_character).sum::<f32>();
    let key = (1..=30_u8)
        .take_while(|&count| left - gap > (f32::from(count) - 0.5) * key_character)
        .count();
    Some((text, key))
}

/// The buttons `(id, name, key, labelled)` as their tooltips are without keys, and with them.
fn check_tooltips(
    cx: &mut TestAppContext,
    opened: &Opened,
    buttons: &[(&'static str, &str, Option<&'static str>, bool)],
) {
    for on in [false, true] {
        show_keys(cx, opened, on);
        let shown: Vec<_> = buttons
            .iter()
            .map(|&(id, ..)| (id, tooltip(cx, opened.window, id)))
            .collect();
        let expected: Vec<_> = buttons
            .iter()
            .map(|&(id, name, chord, labelled)| {
                let keys = chord.filter(|_| on).map(|chord| key(chord).chars().count());
                let tooltip = (!labelled || keys.is_some()).then(|| (name.to_owned(), keys.unwrap_or(0)));
                (id, tooltip)
            })
            .collect();
        assert_eq!(shown, expected, "keys shown: {on}");
    }
}

#[gpui_kit::test]
async fn tooltips_buttons_and_the_search_field_show_keys_only_with_the_setting_on(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    let window = opened.window;
    check_tooltips(
        cx,
        opened,
        &[
            ("archive", "Archive", Some("e"), true),
            ("delete", "Delete", Some("#"), true),
            ("junk", "Junk", Some("!"), false),
            ("snooze", "Snooze", Some("b"), true),
            ("move", "Move", Some("v"), true),
            ("list-options", "List options", None, false),
            ("sidebar-compose", "Compose", Some("c"), true),
            ("reply", "Reply", Some("r"), true),
            ("reply-all", "Reply all", Some("a"), true),
            ("forward", "Forward", Some("f"), true),
        ],
    );
    let faces = [false, true].map(|on| {
        show_keys(cx, opened, on);
        [("sidebar-compose", "C"), ("search", "/")]
            .map(|(id, key)| texts_in(cx, window, id).contains(&key.to_owned()))
    });
    assert_eq!(
        faces,
        [[false, false], [true, true]],
        "Compose and the search field"
    );
    press(cx, window, "c");
    settle(cx, window);
    check_tooltips(
        cx,
        opened,
        &[
            ("compose-close", "Close and keep the draft", Some("escape"), false),
            ("compose-send", "Send", Some("ctrl-enter"), true),
            (
                "compose-send-later",
                "Send later",
                Some("ctrl-shift-enter"),
                false,
            ),
            ("compose-attach", "Attach files", Some("ctrl-shift-a"), false),
            ("compose-formatting", "Formatting", None, false),
            ("compose-discard", "Discard draft", Some("ctrl-shift-d"), false),
        ],
    );
}

#[gpui_kit::test]
async fn the_undo_toast_shows_its_key_only_with_the_setting_on(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    press(cx, opened.window, "e");
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx, opened.window);
    let undo = match cfg!(target_os = "macos") {
        true => "\u{2318}Z",
        false => "Ctrl Z",
    };
    let shown = [false, true].map(|on| {
        show_keys(cx, opened, on);
        assert!(is_shown(cx, opened.window, "undo"));
        texts_in(cx, opened.window, "undo").contains(&undo.to_owned())
    });
    assert_eq!(shown, [false, true]);
}

#[gpui_kit::test]
async fn show_keys_on_buttons_changes_the_open_window_at_once(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    press(cx, *window, "ctrl-,");
    click_area(cx, *window, "Appearance");
    let state = |cx: &mut TestAppContext| {
        let kept = cx.update(|cx| {
            let store = inbox.read(cx).mail().read(cx).store();
            store.settings().unwrap().show_keys
        });
        (kept, texts_in(cx, *window, "search").contains(&"/".to_owned()))
    };
    let before = state(cx);
    click(cx, *window, "show-keys");
    let on = state(cx);
    click(cx, *window, "show-keys");
    assert_eq!(
        [before, on, state(cx)],
        [(false, false), (true, true), (false, false)]
    );
}

#[gpui_kit::test]
async fn the_palette_and_the_menus_show_keys_either_way(cx: &mut TestAppContext) {
    let opened = &open_inbox(cx).await;
    let window = opened.window;
    // Overlays leave at once, so none is in the way of the next click.
    cx.update(|cx| cx.set_reduce_motion(true));
    let check_mail = key("ctrl-shift-n");
    let shown = |cx: &mut TestAppContext| {
        settle(cx, window);
        cx.update_window(window, |_, window, _| {
            texts(window).iter().any(|text| text.text() == check_mail)
        })
        .unwrap()
    };
    for on in [false, true] {
        show_keys(cx, opened, on);
        let closed = shown(cx);
        press(cx, window, PALETTE_KEY);
        type_in_focus(cx, window, "Check for new mail");
        let palette = shown(cx);
        // The first Escape clears what was typed, the second closes the palette.
        press(cx, window, "escape");
        press(cx, window, "escape");
        click(cx, window, "list-options");
        let menu = shown(cx);
        press(cx, window, "escape");
        assert_eq!((closed, palette, menu), (false, true, true), "keys shown: {on}");
    }
}

#[gpui_kit::test]
async fn the_reader_header_has_the_subject_star_avatar_sender_and_date(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let [header, subject, star, avatar, sender, address, recipients, date] = [
        "reader-header",
        "reader-subject",
        "flag-thread",
        "reader-avatar",
        "reader-sender",
        "reader-address",
        "reader-recipients",
        "reader-date",
    ]
    .map(|id| bounds_of(cx, *window, id));
    let trust_line = find_in(cx, *window, "trust-line");
    assert!(
        subject.size.height >= px(28.) && f32::from(subject.size.height) % 28. == 0.,
        "the subject is set in 28 px lines: {subject:?}"
    );
    assert!(
        star.left() >= subject.right() && star.bottom() <= avatar.top(),
        "the star ends the subject's line: {star:?} after {subject:?}"
    );
    assert_eq!(avatar.size, size(px(40.), px(40.)));
    assert!(
        avatar.top() >= subject.bottom()
            && avatar.right() < sender.left()
            && sender.right() <= address.left()
            && recipients.top() >= sender.bottom()
            && recipients.left() == sender.left(),
        "avatar {avatar:?}, sender {sender:?}, address {address:?}, recipients {recipients:?}"
    );
    assert!(
        date.left() > address.right() && header.right() - date.right() <= px(40.),
        "the date is right-aligned: {date:?} in {header:?}"
    );
    assert!(trust_line.is_none(), "plain mail has no trust line");
    assert!(
        !is_shown(cx, *window, "folder-chip"),
        "the list says which folder it is"
    );
}

#[gpui_kit::test]
async fn original_and_simplified_is_a_segmented_control(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let reader = reader(cx, inbox);
    let selected = |cx: &mut TestAppContext| {
        ["show-original", "show-simplified"]
            .map(|id| find_in(cx, *window, id).and_then(|button| button.checked()))
    };
    let original = selected(cx);
    click(cx, *window, "show-simplified");
    let simplified = (selected(cx), cx.update(|cx| reader.read(cx).view()));
    click(cx, *window, "show-original");
    let back = cx.update(|cx| reader.read(cx).view());
    assert_eq!(original[0], Some(true));
    assert_ne!(original[1], Some(true));
    assert_eq!(simplified.0[1], Some(true));
    assert_eq!((simplified.1, back), (BodyView::Simplified, BodyView::Original));
}

#[gpui_kit::test]
async fn the_body_starts_under_the_subject_at_most_640_px_wide_over_the_reply_buttons(
    cx: &mut TestAppContext,
) {
    let Opened { window, .. } = &open_inbox(cx).await;
    cx.simulate_window_resize(*window, size(px(1800.), px(900.)));
    settle(cx, *window);
    let (pane, content) = cx
        .update_window(*window, |_, window, cx| {
            window.render_frame(cx);
            (
                window.find(("message-body", NEWEST_NEWSLETTER)).bounds(),
                window.find(("message-content", NEWEST_NEWSLETTER)).bounds(),
            )
        })
        .unwrap();
    let [subject, reply, reply_all, forward] =
        ["reader-subject", "reply", "reply-all", "forward"].map(|id| bounds_of(cx, *window, id));
    assert_eq!(content.size.width.round(), px(640.));
    assert!(
        (content.left() - subject.left()).abs() < px(1.) && content.left() - pane.left() == px(36.),
        "under the subject {subject:?}: {content:?} in {pane:?}"
    );
    assert!(
        reply.top() >= pane.bottom()
            && (reply.left() - content.left()).abs() < px(1.)
            && reply.right() < reply_all.left()
            && reply_all.right() < forward.left(),
        "reply {reply:?}, reply all {reply_all:?}, forward {forward:?} under {pane:?}"
    );
    click(cx, *window, "reply");
    assert!(find_in(cx, *window, "compose").is_some(), "Reply opens a reply");
}

#[gpui_kit::test]
async fn the_note_bar_is_one_line_at_1280_px(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let [bar, load, always, setting, views] = [
        "note-bar",
        "toggle-remote-content",
        "always-load-remote-content",
        "pictures-setting",
        "body-view",
    ]
    .map(|id| bounds_of(cx, *window, id));
    let content = cx
        .update_window(*window, |_, window, _| {
            window.find(("message-content", NEWEST_NEWSLETTER)).bounds()
        })
        .unwrap();
    assert_eq!(bar.size.height, px(28.));
    assert!(
        (bar.left() - content.left()).abs() < px(1.) && (bar.right() - content.right()).abs() < px(1.),
        "aligned to the body column: {bar:?}, {content:?}"
    );
    assert!(
        load.right() < always.left()
            && always.right() <= setting.left()
            && setting.right() <= views.left()
            && views.right() <= bar.right()
            && [always, setting, views]
                .iter()
                .all(|part| (part.center().y - bar.center().y).abs() < px(1.)),
        "one line: load {load:?}, always {always:?}, setting {setting:?}, views {views:?} in {bar:?}"
    );
}

fn is_shown(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    let id = id.into();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

fn resize(cx: &mut TestAppContext, window: AnyWindowHandle, width: f32, height: f32) {
    cx.simulate_window_resize(window, size(px(width), px(height)));
    settle(cx, window);
}

#[gpui_kit::test]
async fn narrow_window_shows_one_pane_at_a_time(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    resize(cx, *window, 900., 700.);
    let reader_id = ("message-body", NEWEST_NEWSLETTER);
    assert_eq!(
        (
            is_shown(cx, *window, "list-column"),
            is_shown(cx, *window, reader_id)
        ),
        (true, false)
    );
    for _ in 0..15 {
        press(cx, *window, "j");
    }
    settle(cx, *window);
    let row = selected_row(cx, inbox);
    let offset = cx.update(|cx| inbox.read(cx).list_scroll_offset(cx));
    assert!(
        row.is_some() && offset < px(0.),
        "row {row:?}, scrolled {offset:?}"
    );
    press(cx, *window, "enter");
    assert!(!is_shown(cx, *window, "list-column"));
    press(cx, *window, "escape");
    settle(cx, *window);
    assert!(is_shown(cx, *window, "list-column"));
    assert_eq!(selected_row(cx, inbox), row);
    assert_eq!(cx.update(|cx| inbox.read(cx).list_scroll_offset(cx)), offset);
    resize(cx, *window, 1280., 800.);
    assert!(is_shown(cx, *window, "list-column"));
}

#[gpui_kit::test]
async fn below_1120_px_the_sidebar_is_a_56_px_rail(cx: &mut TestAppContext) {
    let Opened { window, .. } = &open_inbox(cx).await;
    let wide = bounds_of(cx, *window, "list-column").left();
    resize(cx, *window, 1100., 800.);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx, *window);
    let rail = bounds_of(cx, *window, "list-column").left();
    let mark = bounds_of(cx, *window, "mark");
    let labels = sidebar_labels(cx, *window);
    assert_eq!((wide, rail), (px(232.), px(56.)));
    assert!(
        mark.left() < px(56.) + px(16.) && mark.top() < px(48.),
        "mark {mark:?}"
    );
    assert!(
        !labels.is_empty() && labels.iter().all(|label| !label.is_empty()),
        "{labels:?}"
    );
}

#[gpui_kit::test]
async fn the_one_pane_reader_has_a_back_control_to_the_list_at_its_row(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    resize(cx, *window, 900., 700.);
    let two_pane_back = is_shown(cx, *window, "back");
    press(cx, *window, "j");
    press(cx, *window, "j");
    press(cx, *window, "enter");
    let reading = (
        is_shown(cx, *window, "list-column"),
        is_shown(cx, *window, "back"),
    );
    click(cx, *window, "back");
    assert_eq!(
        (
            two_pane_back,
            reading,
            is_shown(cx, *window, "list-column"),
            is_shown(cx, *window, "back"),
            selected_row(cx, inbox)
        ),
        (false, (false, true), true, false, Some(2))
    );
}

#[gpui_kit::test]
async fn archiving_or_deleting_the_thread_open_in_one_pane_shows_the_list(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let archive = mailbox(cx, inbox, MailboxRole::Archive);
    resize(cx, *window, 900., 700.);
    let shown_after = |cx: &mut TestAppContext, key: &str| {
        press(cx, *window, "enter");
        let reading = !is_shown(cx, *window, "list-column");
        press(cx, *window, key);
        settle(cx, *window);
        (reading, is_shown(cx, *window, "list-column"))
    };
    let archived = shown_after(cx, "e");
    let deleted = shown_after(cx, "#");
    resize(cx, *window, 1280., 800.);
    cx.executor().advance_clock(Duration::from_secs(1));
    settle(cx, *window);
    cx.update_window(*window, |_, window, cx| {
        let (row, _) = sidebar_item(window, "demo1@example.org", "Archive");
        window.click(row, cx);
    })
    .unwrap();
    resize(cx, *window, 900., 700.);
    let listed = cx.update(|cx| inbox.read(cx).current_mailbox());
    let already_archived = shown_after(cx, "e");
    assert_eq!(
        (archived, deleted, listed, already_archived),
        ((true, true), (true, true), Some(archive), (true, false))
    );
}

#[gpui_kit::test]
async fn dragging_the_list_edge_follows_the_pointer_clamps_saves_anywhere_and_resets(
    cx: &mut TestAppContext,
) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let width = |cx: &mut TestAppContext| bounds_of(cx, *window, "list-column").size.width;
    let list = bounds_of(cx, *window, "list-column");
    // On the handle beside the list's header, clear of the list's scrollbar.
    let handle = |cx: &mut TestAppContext| {
        point(
            bounds_of(cx, *window, "list-edge").center().x,
            list.top() + px(16.),
        )
    };
    let edge = handle(cx);
    let at = |width: f32| point(list.left() + px(width), edge.y);
    let default = width(cx);
    button(cx, *window, edge, true, 1);
    moved(cx, *window, point(edge.x + px(10.), edge.y));
    moved(cx, *window, at(450.));
    let followed = (width(cx), saved_list_width(cx, inbox));
    moved(cx, *window, at(100.));
    let narrowest = width(cx);
    moved(cx, *window, at(900.));
    let widest = width(cx);
    let outside = point(list.left() + px(420.), list.top() - px(20.));
    moved(cx, *window, outside);
    button(cx, *window, outside, false, 1);
    let dropped = (width(cx), saved_list_width(cx, inbox));
    let edge = handle(cx);
    for count in [1, 2] {
        button(cx, *window, edge, true, count);
        button(cx, *window, edge, false, count);
    }
    let reset = (width(cx), saved_list_width(cx, inbox));
    let panes = |cx: &mut TestAppContext, width: f32| {
        resize(cx, *window, width, 800.);
        (
            is_shown(cx, *window, "list-column"),
            is_shown(cx, *window, "reader-toolbar"),
        )
    };
    let breakpoint = (panes(cx, 999.), panes(cx, 1000.));
    assert_eq!(
        (default, followed, narrowest, widest, dropped, reset, breakpoint),
        (
            px(28. * 14.),
            (px(450.), 28 * 14),
            px(22. * 14.),
            px(36. * 14.),
            (px(420.), 420),
            (px(28. * 14.), 28 * 14),
            ((true, false), (true, true))
        )
    );
}

#[gpui_kit::test]
async fn the_list_column_resizes_between_22_and_36_rem_and_is_saved(cx: &mut TestAppContext) {
    let Opened { window, inbox, .. } = &open_inbox(cx).await;
    let rem = 14.;
    let width = |cx: &mut TestAppContext| bounds_of(cx, *window, "list-column").size.width;
    assert_eq!(width(cx), px(28. * rem));
    for (asked, kept) in [(400, 400), (10, 22 * 14), (5000, 36 * 14)] {
        cx.update(|cx| inbox.update(cx, |inbox, cx| inbox.save_list_width(asked, cx)));
        settle(cx, *window);
        let saved = cx.update(|cx| {
            inbox
                .read(cx)
                .mail()
                .read(cx)
                .store()
                .settings()
                .unwrap()
                .list_width
        });
        assert_eq!(
            (saved, width(cx)),
            (kept, px(f32::from(u16::try_from(kept).unwrap())))
        );
    }
}

/// The demo inbox with `accounts` accounts, on Settings, Agents. Accounts exist before `agents` runs.
async fn on_the_agents_page(
    cx: &mut TestAppContext,
    accounts: usize,
    agents: impl FnOnce(&mut engine::Settings, &[engine::AccountId]),
) -> (Opened, Vec<engine::AccountId>) {
    let mut added = Vec::new();
    let opened = open_with(cx, |store| {
        added.extend((0..accounts).map(|_| app::demo::seed(store, 0).unwrap()));
        store
            .change_settings(|settings| agents(settings, &added))
            .unwrap();
    })
    .await;
    press(cx, opened.window, "ctrl-,");
    click_area(cx, opened.window, "Agents");
    (opened, added)
}

/// What the account's level menu says, and whether agents see it in the store.
fn shared(cx: &mut TestAppContext, opened: &Opened, id: engine::AccountId) -> (String, bool) {
    let element = ElementId::Name(format!("agents-access-{}", id.0).into());
    let level = find_in(cx, opened.window, element).and_then(|menu| menu.label().map(str::to_owned));
    let saved = cx.update(|cx| {
        let mail = opened.inbox.read(cx).mail().read(cx);
        mail.store().settings().unwrap().agents.sees_account(id)
    });
    (level.unwrap_or_default(), saved)
}

fn choose_level(cx: &mut TestAppContext, window: AnyWindowHandle, id: engine::AccountId, level: &str) {
    let menu = format!("agents-access-{}", id.0);
    click(cx, window, SharedString::from(menu.clone()));
    click(cx, window, SharedString::from(format!("{menu}-{level}")));
    settle(cx, window);
}

fn level(name: &str) -> String {
    format!("What agents may do: {name}")
}

#[gpui_kit::test]
async fn agents_settings_say_where_what_an_agent_reads_goes(cx: &mut TestAppContext) {
    let (opened, ids) = on_the_agents_page(cx, 1, |_, _| {}).await;
    let goes = find_in(cx, opened.window, "agents-where-mail-goes");
    assert_eq!(
        goes.as_ref().and_then(|line| line.label()),
        Some(
            "What an agent reads goes to the company that runs it, under that company's terms. \
             An agent that runs on your own computer keeps it there."
        )
    );
    let account = find_in(cx, opened.window, ("agents-changes", ids[0].0)).unwrap();
    assert!(goes.unwrap().bounds().bottom() <= account.bounds().top());
}

#[gpui_kit::test]
async fn letting_agents_see_an_account_asks_once_and_cancel_leaves_it_off(cx: &mut TestAppContext) {
    let (opened, ids) = on_the_agents_page(cx, 1, |settings, _| settings.agents.enabled = true).await;
    let (window, id) = (opened.window, ids[0]);

    choose_level(cx, window, id, "read");
    let (title, ok) = dialog(cx, window);
    let what = find_in(cx, window, "agents-ask-what").and_then(|what| what.label().map(str::to_owned));
    click(cx, window, "cancel");
    let cancelled = shared(cx, &opened, id);
    choose_level(cx, window, id, "read");
    let asked_again = dialog(cx, window).0.is_some();
    click(cx, window, "ok");
    let agreed = shared(cx, &opened, id);
    choose_level(cx, window, id, "nothing");
    choose_level(cx, window, id, "read");
    let again = (dialog(cx, window).0, shared(cx, &opened, id));

    let label = cx.update(|cx| opened.inbox.read(cx).mail().read(cx).accounts()[0].label());
    assert_eq!(
        (title, ok.as_deref()),
        (
            Some(format!("Let agents see \u{201c}{label}\u{201d}?")),
            Some("Let agents see it")
        )
    );
    assert_eq!(
        what.as_deref(),
        Some(
            "Agents will be able to search and read its mail in every folder except Junk and Trash. \
             Encrypted mail stays encrypted to them. What an agent reads goes to the company that runs \
             it, under that company's terms. An agent that runs on your own computer keeps it there."
        )
    );
    assert_eq!(
        (cancelled, asked_again, agreed, again),
        (
            (level("Nothing"), false),
            true,
            (level("Read only"), true),
            (None, (level("Read only"), true))
        )
    );
}

#[gpui_kit::test]
async fn turning_agents_on_opens_nothing_and_only_a_new_account_is_asked_about(cx: &mut TestAppContext) {
    let (opened, ids) = on_the_agents_page(cx, 2, |settings, ids| {
        settings.agents.set_access(ids[0], engine::AgentAccess::Read);
    })
    .await;
    let window = opened.window;
    // Tall enough for both accounts' menus to be on screen.
    cx.simulate_window_resize(window, size(px(1280.), px(3000.)));
    click(cx, window, "agents-enabled");
    let on = dialog(cx, window).0;
    let seen: Vec<_> = ids.iter().map(|&id| shared(cx, &opened, id)).collect();
    choose_level(cx, window, ids[0], "draft");
    let agreed = dialog(cx, window).0;
    choose_level(cx, window, ids[1], "read");
    let new = dialog(cx, window).0.is_some();
    assert_eq!(
        (on, seen, agreed, new, shared(cx, &opened, ids[1])),
        (
            None,
            vec![(level("Read only"), true), (level("Nothing"), false)],
            None,
            true,
            (level("Nothing"), false)
        )
    );
}

#[gpui_kit::test]
async fn the_encrypted_mail_switch_says_the_text_goes_to_the_same_company(cx: &mut TestAppContext) {
    let (opened, ids) = on_the_agents_page(cx, 1, |_, _| {}).await;
    let note = find_in(cx, opened.window, ("agents-decrypt-note", ids[0].0));
    assert_eq!(
        note.and_then(|note| note.label().map(str::to_owned)).as_deref(),
        Some(
            "Agents see it decrypted, and that text goes to the same company. \
             Off, they see only that it is encrypted."
        )
    );
}

#[gpui_kit::test]
async fn settings_does_not_promise_that_every_agent_change_can_be_undone(cx: &mut TestAppContext) {
    let mut accounts = Vec::new();
    let Opened { window, inbox, .. } = &open_with(cx, |store| {
        store
            .change_settings(|settings| settings.agents.enabled = true)
            .unwrap();
        accounts.push(app::demo::seed(store, 0).unwrap());
    })
    .await;
    press(cx, *window, "ctrl-,");
    let settings = cx.update(|cx| inbox.read(cx).settings().cloned()).unwrap();
    cx.update_window(*window, |_, window, cx| {
        settings.update(cx, |settings, cx| {
            settings.show(app::settings::Area::Agents, window, cx);
        });
    })
    .unwrap();
    settle(cx, *window);
    let changes = find_in(cx, *window, ("agents-changes", accounts[0].0))
        .and_then(|description| description.label().map(str::to_owned));
    assert_eq!(
        changes.as_deref(),
        Some(
            "What agents may change in this account's mail; they never delete mail. \
             Changes are logged, and an agent can undo most of them, but not every move."
        )
    );
}

#[gpui_kit::test]
async fn sent_lists_who_each_message_went_to(cx: &mut TestAppContext) {
    let opened = &open_two_accounts(cx).await;
    let Opened { window, inbox, .. } = opened;
    let sent = mailbox(cx, inbox, MailboxRole::Sent);
    let mut note = envelope("Lunch", SystemTime::now());
    note.to = vec![Address {
        name: Some("Grace Hopper".into()),
        email: "grace@example.org".into(),
    }];
    sync(cx, opened, |store, _| {
        store.add_messages(sent, &unread(vec![(1, note)])).unwrap();
    });
    click_mailbox(cx, opened, "demo1@example.org", "Sent");
    let id = rows(cx, inbox, sent)[0].message.0;
    let row = find_in(cx, *window, ("message", id)).expect("the sent message is listed");
    let label = row.label().unwrap().to_owned();
    assert!(label.contains("Grace Hopper"), "{label}");
}
