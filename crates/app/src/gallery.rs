//! Every shared component in every state, for review in light and dark (#18). Debug and driver
//! builds open it with `--gallery`; the driver with `open gallery`, and `hover reply` shows a
//! toolbar button's tooltip. The undo toast stays open at the bottom left, below the first
//! two columns' content, so it covers nothing down to 900x700.

use std::rc::Rc;

use engine::trust::{AuthStatus, Authentication, Tier};
use gpui_kit::assets::IconName;
use gpui_kit::component::sidebar::{Sidebar, SidebarMenu};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, FocusHandle, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window, actions, div,
};

use mail_service::trust::{Doubt, Undecryptable};

use crate::components::{
    BodyNotice, Count, Density, EmptyState, MailboxRow, MessageRow, ReaderHeader, Sender, Signature,
    ToolbarButton, Trust, error_line, undo_toast,
};
use crate::reader::Body;
use crate::settings::controls::{
    Choice, Choose, Group, Row, choice_menu, menu_button, radios, rows, tiles, view_title,
};
use crate::theme::{self, StyledText as _, TextRole};

actions!(gallery, [Archive, Delete, Reply]);

/// The key context the gallery binds its toolbar keys in.
const KEY_CONTEXT: &str = "Gallery";

/// What the gallery's menu offers.
const MENU: [&str; 3] = ["One", "Two", "Three"];

/// Binds the keys of the gallery's toolbar buttons.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("e", Archive, Some(KEY_CONTEXT)),
        KeyBinding::new("#", Delete, Some(KEY_CONTEXT)),
        KeyBinding::new("r", Reply, Some(KEY_CONTEXT)),
    ]);
}

/// The component gallery window.
pub struct Gallery {
    focus_handle: FocusHandle,
    settings: SettingsParts,
    _appearance: Subscription,
}

/// What the settings parts in the gallery are set to.
struct SettingsParts {
    on: bool,
    /// The row that is open.
    opened: Option<usize>,
    radio: usize,
    tile: usize,
    menu: usize,
}

impl Gallery {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        cx.defer_in(window, |_, window, cx| {
            let toast = undo_toast(window, "Message archived.", |_, _| {}, cx).autohide(false);
            window.push_notification(toast, cx);
        });
        Self {
            focus_handle,
            settings: SettingsParts {
                on: false,
                opened: Some(0),
                radio: 0,
                tile: 0,
                menu: 0,
            },
            _appearance: theme::follow_system_appearance(window, cx),
        }
    }

    /// One row in each state: unread with a label, read in a thread of three (the one
    /// gallery.txt hovers), open and flagged, checked, and open with the keyboard on it.
    fn message_rows(&self, density: Density, cx: &App) -> impl IntoElement {
        let row = |sender: &'static str,
                   address: &'static str,
                   subject: &'static str,
                   snippet: &'static str,
                   date: &'static str| {
            MessageRow::new(sender, subject, date)
                .address(address)
                .snippet(snippet)
                .density(density)
        };
        let rows = [
            row(
                "Ada Lovelace",
                "ada@example.org",
                "Invoice 10000 for your account",
                "Your invoice for December is ready",
                "18:00",
            )
            .unread(true)
            .label("Work"),
            row(
                "Grace Hopper",
                "grace@example.org",
                "Re: notes from the planning call",
                "Thanks, the second option reads better",
                "17:23",
            )
            .count(3),
            row(
                "Mailing list: rust-users",
                "rust-users@example.org",
                "[rust-users] Thread 9: async traits in stable Rust, a long subject that has to truncate",
                "The RFC landed last week",
                "Dec 8",
            )
            .unread(true)
            .flagged(true)
            .cursor(true),
            row(
                "Katherine Johnson",
                "katherine@example.org",
                "Trajectory figures",
                "The numbers for Tuesday are attached",
                "Dec 7",
            )
            .unread(true)
            .checked(true),
            row(
                "Hedy Lamarr",
                "hedy@example.org",
                "Frequency hopping",
                "A note on the patent drawings",
                "Dec 5",
            )
            .cursor(true)
            .list_focused(true)
            .focused(true),
        ];
        let theme = cx.theme();
        v_flex()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .overflow_hidden()
            .bg(theme.sidebar)
            .p(theme::list_gutter())
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                let id = format!("{density:?}-row-{index}").to_lowercase();
                row.list_item(SharedString::from(id), cx)
            }))
    }

    fn mailboxes(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .h(theme::gallery_mailboxes_height())
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .overflow_hidden()
            .child(
                Sidebar::new("gallery-mailboxes").w_full().child(
                    SidebarMenu::new()
                        .child(
                            MailboxRow::new("Inbox", IconName::Inbox)
                                .unread(3334)
                                .active(true)
                                .item(cx),
                        )
                        .child(
                            MailboxRow::new("Drafts", IconName::FilePen)
                                .count(Count::Total(2))
                                .item(cx),
                        )
                        .child(MailboxRow::new("Sent", IconName::Send).item(cx))
                        .child(MailboxRow::new("Archive", IconName::Archive).item(cx)),
                ),
            )
    }

    fn reader_headers(&self, cx: &App) -> impl IntoElement {
        let sender = |tier, status| {
            let found = Authentication {
                domain: Some("example.org".into()),
                selector: Some("mail".into()),
                algorithm: Some("rsa-sha256".into()),
                ..Authentication::of(status)
            };
            Trust {
                sender: Some(Sender {
                    address: "alice@example.org".into(),
                    own: false,
                    tier,
                    found,
                }),
                ..Trust::default()
            }
        };
        let states = [
            sender(Tier::KnownAuthenticated, AuthStatus::Pass),
            sender(Tier::KnownMismatch, AuthStatus::Unverified),
            sender(Tier::NewAuthenticated, AuthStatus::Pass),
            Trust {
                encrypted: true,
                signature: Signature::Verified("Alice".into()),
                ..Trust::default()
            },
            Trust {
                encrypted: false,
                signature: Signature::Verified("Alice".into()),
                ..Trust::default()
            },
            Trust {
                encrypted: false,
                signature: Signature::UnknownKey("bob@example.org".into()),
                ..Trust::default()
            },
            Trust {
                encrypted: false,
                signature: Signature::OtherSigner("eve@example.org".into()),
                ..Trust::default()
            },
            Trust {
                encrypted: false,
                signature: Signature::Unverified("Carol".into(), Doubt::Expired),
                ..Trust::default()
            },
            Trust {
                encrypted: true,
                signature: Signature::Bad,
                ..Trust::default()
            },
            Trust {
                encrypted: true,
                undecryptable: Some(Undecryptable::NoKey),
                missing_key: true,
                ..Trust::default()
            },
            Trust {
                encrypted: false,
                signature: Signature::Accepted("Alice".into()),
                ..Trust::default()
            },
            Trust::default(),
        ];
        v_flex()
            .gap(cx.theme().spacing_tokens().xl)
            .children(states.into_iter().map(|trust| {
                ReaderHeader::new("Quarterly report", "Alice Example", "Dec 9, 18:00")
                    .address("alice@example.org")
                    .folder("Inbox")
                    .recipients("to me")
                    .trust(trust)
                    .on_unsubscribe(|_, _, _| {})
                    .on_review_key(|_, _, _| {})
                    .on_get_key(text!("homebase.get_key"), |_, _, _| {})
            }))
    }

    fn body_notices(&self, cx: &App) -> impl IntoElement {
        let bodies = [Body::Offline, Body::TooLarge];
        v_flex()
            .gap(cx.theme().spacing_tokens().md)
            .children(bodies.into_iter().enumerate().map(|(index, body)| {
                let notice =
                    BodyNotice::new(("gallery-body-notice", index), body.notice().unwrap_or_default());
                match body {
                    Body::TooLarge => notice.on_download(|_, _, _| {}),
                    _ => notice,
                }
            }))
    }

    /// What sets a part of the settings to the choice picked.
    fn choose(set: fn(&mut SettingsParts, usize), cx: &Context<Self>) -> Choose {
        let this = cx.weak_entity();
        Rc::new(move |at, _, cx| {
            this.update(cx, |this, cx| {
                set(&mut this.settings, at);
                cx.notify();
            })
            .ok();
        })
    }

    /// The parts every settings view is built from: chosen or not, and disabled. gallery.txt hovers
    /// them and goes through them with Tab.
    fn settings_parts(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let parts = &self.settings;
        let switch = |id: &'static str, on: bool| {
            Switch::new(id)
                .small()
                .checked(on)
                .accessibility_label("A setting")
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    this.settings.on = *on;
                    cx.notify();
                }))
        };
        let settings = rows(
            [
                Row::new("A setting")
                    .note("What it does, in one line.")
                    .control(switch("part-switch", parts.on)),
                Row::new("A setting that is on").control(switch("part-switch-on", true)),
                Row::new("A setting that can't be changed now")
                    .disabled(true)
                    .control(switch("part-switch-disabled", false).disabled(true)),
                Row::new("A setting that wasn't saved")
                    .control(switch("part-switch-failed", false))
                    .failed(Some(
                        error_line("Not saved: the disk is full", cx).into_any_element(),
                    )),
                Row::new("One of a few").control(choice_menu(
                    menu_button("part-menu", &"One of a few".into(), MENU[parts.menu], cx),
                    MENU.iter()
                        .map(|&name| (format!("part-menu-{name}").to_lowercase().into(), name.into()))
                        .collect(),
                    Some(parts.menu),
                    Self::choose(|parts, at| parts.menu = at, cx),
                )),
                Row::new("One of a few, not now").disabled(true).control(
                    menu_button("part-menu-disabled", &"Not now".into(), MENU[0], cx).disabled(true),
                ),
            ],
            cx,
        );
        let opening = rows(
            ["part-row-0", "part-row-1", "part-row-disabled"]
                .into_iter()
                .enumerate()
                .map(|(at, id)| {
                    let this = cx.weak_entity();
                    let body = (parts.opened == Some(at)).then(|| div().child("What the row holds."));
                    Row::new("A row that opens")
                        .note("One at a time.")
                        .disabled(id == "part-row-disabled")
                        .opens(id, body, move |open, _, _, cx| {
                            this.update(cx, |this, cx| {
                                this.settings.opened = open.then_some(at);
                                cx.notify();
                            })
                            .ok();
                        })
                }),
            cx,
        );
        let choices = |part: &str| {
            [
                ("0", "First", "What the first does."),
                ("1", "Second", "What the second does."),
                ("disabled", "Third", "It can't be chosen now."),
            ]
            .map(|(key, name, line)| {
                Choice::new(format!("part-{part}-{key}"), name, line).disabled(key == "disabled")
            })
        };
        let picture = || {
            div()
                .size_full()
                .p(space.md)
                .child(div().size_full().rounded(theme.radius).bg(theme.background))
                .into_any_element()
        };
        v_flex()
            .w_full()
            .gap(space.xl)
            .child(view_title("A settings view".into(), true, cx))
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(space.xxl)
                    .child(div().flex_1().min_w_0().child(settings))
                    .child(v_flex().flex_1().min_w_0().gap(space.xl).child(opening).child(
                        Group::new("Radios").child(radios(
                            "part-radios",
                            choices("radio"),
                            Some(parts.radio),
                            Self::choose(|parts, at| parts.radio = at, cx),
                            cx,
                        )),
                    )),
            )
            .child(
                Group::new("Tiles").child(tiles(
                    "part-tiles",
                    choices("tile")
                        .into_iter()
                        .map(|choice| (choice, picture()))
                        .collect(),
                    Some(parts.tile),
                    theme::settings_tile_height(),
                    &Self::choose(|parts, at| parts.tile = at, cx),
                    cx,
                )),
            )
    }

    fn toolbar(&self, cx: &App) -> impl IntoElement {
        let space = cx.theme().spacing_tokens();
        h_flex()
            .gap(space.xs)
            .child(ToolbarButton::new(
                "archive",
                IconName::Archive,
                "Archive",
                &Archive,
                KEY_CONTEXT,
            ))
            .child(ToolbarButton::new("reply", IconName::Reply, "Reply", &Reply, KEY_CONTEXT).icon_only(true))
            .child(
                ToolbarButton::new("delete", IconName::Trash, "Delete", &Delete, KEY_CONTEXT)
                    .disabled_because(Some("Select a message first")),
            )
    }

    fn empty_states(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let frame = || div().border_1().border_color(theme.border).rounded(theme.radius);
        v_flex()
            .gap(space.sm)
            .child(frame().child(EmptyState::quiet(crate::reader::no_selection())))
            .child(frame().child(EmptyState::empty("No drafts")))
            .child(frame().child(EmptyState::error(
                "Inbox didn't sync. Last synced at 09:41.",
                "gallery-retry",
                |_, _, _| {},
            )))
    }
}

fn section(title: &'static str, content: impl IntoElement, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .gap(theme.spacing_tokens().sm)
        .child(
            div()
                .text_role(TextRole::Chrome)
                .font_medium()
                .text_color(theme.muted_foreground)
                .child(title),
        )
        .child(content)
        .into_any_element()
}

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let column = || v_flex().flex_1().gap(space.xl).min_w_0();
        let settings = section("Settings", self.settings_parts(cx), cx);
        v_flex()
            .id("gallery")
            .test_support()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_y_scroll()
            .p(space.xl)
            .gap(space.xl)
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .items_start()
                    .gap(space.xl)
                    .child(
                        column()
                            .child(section(
                                "Message rows, comfortable",
                                self.message_rows(Density::Comfortable, cx),
                                cx,
                            ))
                            .child(section(
                                "Message rows, compact",
                                self.message_rows(Density::Compact, cx),
                                cx,
                            )),
                    )
                    .child(
                        column()
                            .child(section("Mailboxes", self.mailboxes(cx), cx))
                            .child(section("Empty states", self.empty_states(cx), cx))
                            .child(section("Toolbar", self.toolbar(cx), cx)),
                    )
                    .child(
                        column()
                            .child(section("Reader header", self.reader_headers(cx), cx))
                            .child(section("Reader body, not shown yet", self.body_notices(cx), cx)),
                    ),
            )
            .child(div().flex_none().w_full().child(settings))
    }
}
