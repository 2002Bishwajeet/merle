//! Settings › Notifications: a notification as it would look, what it shows, which mail makes one, and
//! when it is quiet. The switches at the top and for closing the window are the tray menu's, kept with the
//! notification queue (#22), and so is the pause.

use std::sync::Arc;

use engine::{Address, IconNumber, NotifyMail, NotifyShows, NotifySound, Settings};
use gpui_kit::assets::IconName;
use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, ThemeStyled as _, h_flex, v_flex,
};
use gpui_kit::{
    AccessibleAction, App, AppContext as _, Context, DevicePixels, Div, DragMoveEvent, Empty, FocusHandle,
    Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ObjectFit,
    Orientation, ParentElement as _, Pixels, RenderImage, RenderOnce, Role, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, TestSupportExt as _, Window, div, img,
    prelude::FluentBuilder as _, relative, size,
};
use image::ImageFormat;
use jiff::civil::{Date, Time};

use super::controls::{Choice, Group, Row, menu_button, radios, rows, view_title};
use super::{Area, SettingsScreen};
use crate::assets::Print;
use crate::components::{Avatar, mark, muted_line, small_button};
use crate::quiet::Art;
use crate::theme::{self, StyledText as _, TextRole};
use crate::{desktop, format};

const PAUSE: &str = "pause-notifications";
const QUIET_BAND: &str = "quiet-band";

const SAMPLE_SENDER: (&str, &str) = ("Marek Dvořák", "marek@example.org");
/// What the sample's desktop says it is.
const SAMPLE_DAY: Date = jiff::civil::date(2026, 12, 24);
const SAMPLE_TIME: Time = jiff::civil::time(8, 49, 0, 0);

/// What the page keeps while Settings shows.
pub(super) struct Page {
    /// Whether the system lets Merle show notifications, as far as it says.
    pub(super) allowed: Option<bool>,
    held: Option<Held>,
    ends: [FocusHandle; 2],
}

impl Page {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            allowed: None,
            held: None,
            ends: [cx.focus_handle(), cx.focus_handle()],
        }
    }
}

/// Whether to say that the system blocks notifications, from what it says of [`desktop::allowed`]: only
/// when it says so.
fn blocked(allowed: Option<bool>) -> bool {
    allowed == Some(false)
}

/// An end of the band being dragged. It saves once let go: a time on the way could end a quiet time
/// and show the mail that waits for its end.
#[derive(Clone, Copy)]
struct Held {
    start: Band,
    band: Band,
    /// Where the pointer took it.
    at: Pixels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    From,
    Until,
}

const NOON: u16 = 12 * 60;
const DAY: u16 = 24 * 60;
const STEP: u16 = 30;
/// A shorter band has no room for its times, which stand beside it.
const ROOM_FOR_TIMES: u16 = 7 * 60;

/// Quiet hours on a track from noon to noon, in minutes from its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Band {
    from: u16,
    until: u16,
}

impl Band {
    fn of(settings: &Settings) -> Self {
        let place = |minute: u16| (minute + NOON) % DAY;
        Self {
            from: place(settings.quiet_from),
            until: match place(settings.quiet_to) {
                0 => DAY,
                place => place,
            },
        }
    }

    fn at(self, end: End) -> u16 {
        match end {
            End::From => self.from,
            End::Until => self.until,
        }
    }

    /// The minute of the day `end` is at.
    fn minute(self, end: End) -> u16 {
        (self.at(end) + NOON) % DAY
    }

    /// The time `end` is at, by the system's clock.
    fn time(self, end: End) -> String {
        clock(self.minute(end))
    }

    /// With `end` on the half hour nearest to `place`, and never at or past the other end.
    fn moved(self, end: End, place: f32) -> Self {
        let free = match end {
            End::From => 0..=self.until.saturating_sub(STEP),
            End::Until => self.from + STEP..=DAY,
        };
        let far = |at: &u16| (f32::from(*at) - place).abs();
        let nearest = free
            .filter(|at| at.is_multiple_of(STEP))
            .min_by(|a, b| far(a).total_cmp(&far(b)));
        match (end, nearest) {
            (_, None) => self,
            (End::From, Some(from)) => Self { from, ..self },
            (End::Until, Some(until)) => Self { until, ..self },
        }
    }

    /// With `end` a step later, or earlier.
    fn stepped(self, end: End, later: bool) -> Self {
        let step = f32::from(STEP);
        self.moved(end, f32::from(self.at(end)) + if later { step } else { -step })
    }
}

/// The time `minute` minutes after midnight, by the system's clock.
fn clock(minute: u16) -> String {
    let at = |part: u16| i8::try_from(part).unwrap_or_default();
    format::clock_time(Time::constant(at(minute / 60), at(minute % 60), 0, 0))
}

/// The colour of the band's edge and of its ends.
fn accent(enabled: bool, cx: &App) -> Hsla {
    let primary = cx.theme().primary;
    if enabled { primary } else { primary.opacity(0.5) }
}

/// What a drag of an end of the band carries.
struct Moving(End);

impl SettingsScreen {
    pub(super) fn notifications(&self, window: &Window, cx: &Context<Self>) -> Vec<Group> {
        let on = desktop::notifies(cx);
        let new_mail = self
            .desktop_switch(
                ("notify-new-mail", text!("notifications.new_mail")),
                (on, true),
                desktop::set_notifies,
                cx,
            )
            .note(text!("notifications.new_mail_note"));
        let mut groups = Vec::new();
        if blocked(self.page.allowed) {
            groups.push(Group::default().child(blocked_strip(cx)));
        }
        groups.push(Group::default().child(new_mail));
        groups.push(self.what_it_shows(on, cx));
        groups.extend(self.which_mail(on, cx));
        groups.push(self.quiet_hours(on, window, cx));
        groups.push(self.sound_and_number(on, cx));
        groups
    }

    /// The title, with the button that pauses the notifications at the column's end, and until when they
    /// are paused.
    pub(super) fn notifications_title(&self, cx: &Context<Self>) -> Div {
        let paused = desktop::paused_until(cx);
        let pause = paused.is_none();
        let icon = if pause { IconName::BellOff } else { IconName::Bell };
        let button = small_button(PAUSE, desktop::pause_label(!pause), cx)
            .icon(icon)
            .flex_none()
            .on_click(cx.listener(move |_, _, _, cx| {
                Self::keep(PAUSE, |cx| desktop::set_paused(pause, cx), cx);
            }));
        let until = paused.map(|when| {
            let line = text!("notifications.until", when = when);
            muted_line(line.clone(), cx)
                .id("paused-until")
                .test_support()
                .aria_label(line)
                .flex_1()
                .min_w_0()
                .truncate()
        });
        let space = cx.theme().spacing_tokens();
        v_flex()
            .w_full()
            .gap(space.xs)
            .child(
                h_flex()
                    .w_full()
                    .gap(space.md)
                    .child(
                        view_title(Area::Notifications.label(), self.saved.is_some(), cx)
                            .flex_1()
                            .min_w_0()
                            .children(until),
                    )
                    .child(button),
            )
            .children(self.failed(PAUSE, cx))
    }

    /// Asks the system whether it lets Merle show notifications, while the page shows.
    pub(super) fn follow_permission(&self, cx: &mut Context<Self>) {
        if self.area != Area::Notifications {
            return;
        }
        let answer = desktop::allowed(cx);
        cx.spawn(async move |this, cx| {
            let allowed = answer.await;
            this.update(cx, |this, cx| {
                this.page.allowed = allowed;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Has `set` change what is kept with the notification queue, and reports whether that was kept for
    /// the control `id`.
    fn keep(id: &'static str, set: impl FnOnce(&mut App), cx: &mut Context<Self>) {
        let kept = desktop::change(set, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(kept) = kept.recv().await {
                this.update(cx, |this, cx| this.report(id, kept, cx)).ok();
            }
        })
        .detach();
    }

    /// A row with a switch that is kept with the notification queue.
    fn desktop_switch(
        &self,
        (id, name): (&'static str, SharedString),
        (on, enabled): (bool, bool),
        set: fn(bool, &mut App),
        cx: &Context<Self>,
    ) -> Row {
        let switch = Switch::new(id)
            .small()
            .checked(on)
            .disabled(!enabled)
            .accessibility_label(name.clone())
            .on_click(cx.listener(move |_, on: &bool, _, cx| {
                let on = *on;
                Self::keep(id, |cx| set(on, cx), cx);
            }));
        Row::new(name)
            .disabled(!enabled)
            .control(switch)
            .failed(self.failed(id, cx))
    }

    /// A row with a menu of `options`: a value, its key and its name.
    fn menu<T: Copy + PartialEq + 'static>(
        &self,
        (id, name): (impl Into<SharedString>, SharedString),
        (current, enabled): (T, bool),
        options: &[(T, String, SharedString)],
        set: impl Fn(&mut Settings, T) + 'static,
        cx: &Context<Self>,
    ) -> Row {
        let chosen = options.iter().find(|(value, ..)| *value == current);
        let shown = chosen.map_or_default(|(.., name)| name.clone());
        if enabled {
            return self.menu_setting((id, name), (current, shown), options, set, cx);
        }
        let button = menu_button(id, &name, shown, cx).disabled(true);
        Row::new(name).disabled(true).control(button)
    }

    /// What a notification says, beside one that says it.
    fn what_it_shows(&self, on: bool, cx: &Context<Self>) -> Group {
        const ID: &str = "notify-shows";
        let mail = self.mail.read(cx);
        let settings = mail.settings();
        let options = [
            (
                NotifyShows::SenderAndSubject,
                text!("notifications.shows_subject"),
                text!("notifications.shows_subject_note"),
            ),
            (
                NotifyShows::SenderOnly,
                text!("notifications.shows_sender"),
                SharedString::default(),
            ),
            (
                NotifyShows::OnlyThatMailCame,
                text!("notifications.shows_nothing"),
                SharedString::default(),
            ),
        ];
        let chosen = options
            .iter()
            .position(|(shows, ..)| *shows == settings.notify_shows);
        let choose = self.choose(
            ID,
            options.iter().map(|(shows, ..)| *shows).collect(),
            |settings, shows| settings.notify_shows = shows,
            cx,
        );
        let choices = options.into_iter().map(|(shows, name, line)| {
            Choice::new(format!("{ID}-{}", shows.key()), name, line).disabled(!on)
        });
        let space = cx.theme().spacing_tokens();
        let (name, email) = SAMPLE_SENDER;
        let from = Address {
            name: Some(name.into()),
            email: email.into(),
        };
        let account = mail
            .accounts()
            .first()
            .map_or(engine::AccountId(0), |state| state.account.id);
        let (title, body) = desktop::sample(
            settings.notify_shows,
            account,
            from,
            text!("notifications.sample_subject").into(),
            cx,
        );
        let sample = Sample {
            title: title.into(),
            body: body.into(),
            named: settings.notify_shows != NotifyShows::OnlyThatMailCame,
            number: match settings.icon_number {
                IconNumber::Primary => Some(7),
                IconNumber::All => Some(12),
                IconNumber::None => None,
            },
        };
        Group::default().child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_start()
                .gap(space.xl)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(theme::notification_choices_min_width())
                        .gap(space.md)
                        .child(
                            div()
                                .text_role(TextRole::SectionTitle)
                                .child(text!("notifications.shows")),
                        )
                        // A radio's words run as far past the column as its disc takes.
                        .child(div().pr(space.xxl).child(radios(ID, choices, chosen, choose, cx)))
                        .children(self.failed(ID, cx)),
                )
                .child(
                    div()
                        .flex_none()
                        .when(!on, |sample| sample.opacity(0.5))
                        .child(sample),
                ),
        )
    }

    /// Which mail of each account makes a notification, once there is an account.
    fn which_mail(&self, on: bool, cx: &Context<Self>) -> Option<Group> {
        let mail = self.mail.read(cx);
        let chosen = &mail.settings().notify_accounts;
        let options = [
            (NotifyMail::All, text!("notifications.mail_all")),
            (NotifyMail::Primary, text!("notifications.mail_primary")),
            (NotifyMail::Nothing, text!("notifications.mail_nothing")),
        ]
        .map(|(value, name)| (value, value.key().to_owned(), name));
        let accounts: Vec<Row> = mail
            .accounts()
            .iter()
            .map(|state| {
                let (account, email) = (state.account.id, state.email());
                let which = chosen.mail(account);
                let avatar = Avatar::new(&state.title(), &email)
                    .photo(state.photo.clone())
                    .diameter(theme::agents_avatar());
                let row = self
                    .menu(
                        (format!("notify-mail-{}", account.0), email.into()),
                        (which, on),
                        &options,
                        move |settings, mail| settings.notify_accounts.set(account, mail),
                        cx,
                    )
                    .lead(avatar);
                match which {
                    NotifyMail::Primary => row.note(text!("notifications.mail_primary_note")),
                    _ => row,
                }
            })
            .collect();
        (!accounts.is_empty()).then(|| Group::new(text!("notifications.mail")).child(rows(accounts, cx)))
    }

    fn quiet_hours(&self, on: bool, window: &Window, cx: &Context<Self>) -> Group {
        const HOURS: &str = "quiet-hours";
        let settings = self.mail.read(cx).settings();
        let band = self
            .page
            .held
            .map_or_else(|| Band::of(settings), |held| held.band);
        let title = text!("notifications.quiet_hours");
        let switch = self
            .toggle(
                HOURS,
                settings.quiet_hours,
                on,
                |settings, on| settings.quiet_hours = on,
                cx,
            )
            .accessibility_label(title.clone());
        let weekends = self.switch_row(
            "quiet-weekends",
            text!("notifications.quiet_weekends"),
            settings.quiet_weekends,
            on,
            |settings, on| settings.quiet_weekends = on,
            cx,
        );
        Group::new(title)
            .note(text!(
                "notifications.quiet_hours_note",
                until = band.time(End::Until)
            ))
            .aside(
                h_flex()
                    .self_start()
                    .h(TextRole::SectionTitle.line_height())
                    .child(switch),
            )
            .children(self.failed(HOURS, cx))
            .child(self.track(band, on && settings.quiet_hours, window, cx))
            .children(self.failed(QUIET_BAND, cx))
            .child(weekends)
    }

    /// The day from noon to noon, with the quiet hours as a band whose ends move.
    fn track(&self, band: Band, enabled: bool, window: &Window, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let part = |minutes: u16| relative(f32::from(minutes) / f32::from(DAY));
        let length = band.until.saturating_sub(band.from);
        let hours = text!(
            "notifications.hours",
            from = band.time(End::From),
            until = band.time(End::Until)
        );
        let ink = match enabled {
            true => theme.foreground,
            false => theme.muted_foreground,
        };
        let times = h_flex()
            .id("quiet-times")
            .test_support()
            .aria_label(hours.clone())
            .absolute()
            .top_0()
            .bottom_0()
            .text_role(TextRole::Label)
            .text_color(ink)
            .child(hours);
        let inside = length >= ROOM_FOR_TIMES;
        let (before, after) = (band.from, DAY.saturating_sub(band.until));
        let times = match inside {
            true => times.left_0().right_0().justify_center(),
            false if after >= before => times.left(part(band.until)).pl(space.sm),
            false => times.right(part(DAY - band.from)).pr(space.sm),
        };
        let (within, beside) = match inside {
            true => (Some(times), None),
            false => (None, Some(times)),
        };
        let let_go = |this: &mut Self, _: &_, _: &mut Window, cx: &mut Context<Self>| this.let_go(cx);
        let track = div()
            .id("quiet-track")
            .test_support()
            .relative()
            .w_full()
            .h(theme::quiet_track_height())
            .rounded(theme.radius)
            .bg(theme.muted)
            .on_drag_move(cx.listener(Self::drag_end))
            .on_mouse_up(MouseButton::Left, cx.listener(let_go))
            .on_mouse_up_out(MouseButton::Left, cx.listener(let_go))
            .children(beside)
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(part(band.from))
                    .w(part(length))
                    .justify_between()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(accent(enabled, cx))
                    .bg(theme::selected_fill(theme))
                    .children(within)
                    .child(self.handle(End::From, band, enabled, window, cx))
                    .child(self.handle(End::Until, band, enabled, window, cx)),
            );
        let ticks = (0..=4).map(|quarter| {
            div()
                .text_role(TextRole::Meta)
                .text_color(theme.muted_foreground)
                .child(clock((NOON + quarter * (DAY / 4)) % DAY))
        });
        v_flex()
            .w_full()
            .gap(space.xs)
            .child(track)
            .child(h_flex().w_full().justify_between().children(ticks))
    }

    /// The end `end` of the band, dragged or moved with ← and →.
    fn handle(
        &self,
        end: End,
        band: Band,
        enabled: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let time = band.time(end);
        let [from, until] = &self.page.ends;
        let (id, said, focus) = match end {
            End::From => ("quiet-from", text!("notifications.from", time = time), from),
            End::Until => (
                "quiet-until",
                text!("notifications.until_time", time = time),
                until,
            ),
        };
        let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
        let (width, bar) = theme::quiet_handle();
        let step = |later: bool| {
            let this = cx.weak_entity();
            move |_: Option<&_>, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.step_end(end, later, cx)).ok();
            }
        };
        div()
            .id(id)
            .test_support()
            .role(Role::Slider)
            .aria_label(said)
            .aria_value(time)
            .aria_orientation(Orientation::Horizontal)
            .track_focus(&focus.clone().tab_stop(enabled))
            .flex()
            .flex_1()
            .max_w(width)
            .h_full()
            .items_center()
            .justify_center()
            .rounded(theme.radius)
            .when(enabled, |handle| {
                handle
                    .cursor_col_resize()
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        let later = match event.keystroke.key.as_str() {
                            _ if event.keystroke.modifiers.modified() => return,
                            "left" => false,
                            "right" => true,
                            _ => return,
                        };
                        cx.stop_propagation();
                        this.step_end(end, later, cx);
                    }))
                    .on_a11y_action(AccessibleAction::Increment, step(true))
                    .on_a11y_action(AccessibleAction::Decrement, step(false))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, _| {
                            this.page.held = Some(Held {
                                start: band,
                                band,
                                at: event.position.x,
                            });
                        }),
                    )
                    .on_drag(Moving(end), |_, _, _, cx| cx.new(|_| Empty))
            })
            .when(keyboard, |handle| handle.focus_ring_style(window, cx))
            .child(
                div()
                    .w(bar.width)
                    .h(bar.height)
                    .rounded(theme.radius_full())
                    .bg(accent(enabled, cx)),
            )
            .a11y_disabled(!enabled)
    }

    fn step_end(&mut self, end: End, later: bool, cx: &mut Context<Self>) {
        let band = Band::of(self.mail.read(cx).settings());
        self.set_band(band.stepped(end, later), cx);
    }

    fn drag_end(&mut self, event: &DragMoveEvent<Moving>, _: &mut Window, cx: &mut Context<Self>) {
        let Moving(end) = *event.drag(cx);
        if let Some(held) = &mut self.page.held {
            let by = (event.event.position.x - held.at) / event.bounds.size.width * f32::from(DAY);
            held.band = held.start.moved(end, f32::from(held.start.at(end)) + by);
            cx.notify();
        }
    }

    fn let_go(&mut self, cx: &mut Context<Self>) {
        if let Some(held) = self.page.held.take() {
            self.set_band(held.band, cx);
        }
    }

    fn set_band(&mut self, band: Band, cx: &mut Context<Self>) {
        if band == Band::of(self.mail.read(cx).settings()) {
            return;
        }
        self.save(
            QUIET_BAND,
            |settings| {
                settings.quiet_from = band.minute(End::From);
                settings.quiet_to = band.minute(End::Until);
            },
            cx,
        );
    }

    fn sound_and_number(&self, on: bool, cx: &Context<Self>) -> Group {
        let settings = self.mail.read(cx).settings();
        let sounds = [
            (NotifySound::People, text!("notifications.sound_people")),
            (NotifySound::All, text!("notifications.sound_all")),
            (NotifySound::Never, text!("notifications.sound_never")),
        ]
        .map(|(value, name)| (value, value.key().to_owned(), name));
        let numbers = [
            (IconNumber::Primary, text!("notifications.number_primary")),
            (IconNumber::All, text!("notifications.number_all")),
            (IconNumber::None, text!("notifications.number_none")),
        ]
        .map(|(value, name)| (value, value.key().to_owned(), name));
        let sound = self.menu(
            ("notify-sound", text!("notifications.sound")),
            (settings.notify_sound, on),
            &sounds,
            |settings, sound| settings.notify_sound = sound,
            cx,
        );
        let number = self.menu(
            ("icon-number", text!("notifications.number")),
            (settings.icon_number, on),
            &numbers,
            |settings, number| settings.icon_number = number,
            cx,
        );
        let keep_running = self
            .desktop_switch(
                ("keep-running", text!("notifications.keep_running")),
                (desktop::wants_to_keep_running(cx), on),
                desktop::set_keep_running,
                cx,
            )
            .note(text!("notifications.keep_running_note"));
        Group::default().child(rows([sound, number, keep_running], cx))
    }
}

/// That the system blocks notifications, with the way to its settings.
fn blocked_strip(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let (height, radius, button_height) = theme::sync_strip_size();
    let line = text!("notifications.blocked");
    h_flex()
        .id("notifications-blocked")
        .test_support()
        .aria_label(line.clone())
        .w_full()
        .min_h(height)
        .pl(space.md)
        .pr(space.xs)
        .gap(space.sm)
        .rounded(radius)
        .bg(theme.muted)
        .text_role(TextRole::Chrome)
        .child(
            Icon::new(IconName::BellOff)
                .small()
                .flex_none()
                .text_color(theme.muted_foreground),
        )
        .child(div().flex_1().min_w_0().child(line))
        .child(
            small_button("open-system-settings", text!("notifications.open_system"), cx)
                .ghost()
                .small()
                .h(button_height)
                .font_medium()
                .flex_none()
                .on_click(|_, _, cx| desktop::open_system_settings(cx)),
        )
}

/// A corner of a desktop with a notification on it and the number on Merle's icon.
#[derive(IntoElement)]
struct Sample {
    title: SharedString,
    body: SharedString,
    /// Whether it says who wrote.
    named: bool,
    number: Option<usize>,
}

/// The print behind the notification.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Backdrop {
    night: bool,
    /// How large to scale it: the renderer skips lines when it shrinks a picture.
    size: Size<DevicePixels>,
}

/// The bridge and the boats of Le Pont-au-Change.
fn decode(backdrop: Backdrop) -> Option<Arc<RenderImage>> {
    let jpeg = Print::PontAuChange.jpeg(backdrop.night);
    let print = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg).ok()?;
    let (width, height) = (
        backdrop.size.width.0.try_into().ok()?,
        backdrop.size.height.0.try_into().ok()?,
    );
    let print = print.crop_imm(120, 510, 1066, 493).thumbnail_exact(width, height);
    Some(crate::attachments::render_image(print.into_rgba8()))
}

impl RenderOnce for Sample {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let frame = theme::sample_desktop();
        let bar = theme::sample_bar_height();
        let pixels = |side: gpui_kit::Rems| {
            let scaled = side.to_pixels(window.rem_size()).scale(window.scale_factor());
            DevicePixels::from(scaled)
        };
        let backdrop = Backdrop {
            night: cx.theme().mode.is_dark(),
            size: size(pixels(frame.width), pixels(frame.height - bar)),
        };
        let art = window.use_keyed_state("notification-backdrop", cx, |_, cx| Art::new(cx));
        let image = art.update(cx, |art, cx| {
            art.draw(backdrop, decode, cx);
            art.image()
        });
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let radius = theme.radius_lg;
        let (icon, icon_radius) = theme::sample_icon();
        let number = self.number.map(|number| {
            let number = SharedString::from(number.to_string());
            h_flex()
                .id("sample-number")
                .test_support()
                .aria_label(number.clone())
                .absolute()
                .top(-space.xs)
                .left(relative(0.65))
                .h(TextRole::Chip.line_height())
                .min_w(TextRole::Chip.line_height())
                .px(space.xs)
                .justify_center()
                .rounded(theme.radius_full())
                .bg(theme.danger)
                .text_role(TextRole::Chip)
                .text_color(theme.danger_foreground)
                .child(number)
        });
        let top = h_flex()
            .flex_none()
            .w_full()
            .h(bar)
            .px(space.md)
            .gap(space.xxl)
            .justify_end()
            .rounded_t(radius)
            .bg(theme.background)
            .text_role(TextRole::Meta)
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(mark(icon, icon_radius, cx))
                    .children(number),
            )
            .child(
                h_flex()
                    .gap(space.sm)
                    .child(format::heading(SAMPLE_DAY, true))
                    .child(format::clock_time(SAMPLE_TIME)),
            );
        let (name, email) = SAMPLE_SENDER;
        let avatar = theme::sample_avatar();
        let who = match self.named {
            true => Avatar::new(name, email).diameter(avatar).into_any_element(),
            false => mark(avatar, theme.radius, cx).flex_none().into_any_element(),
        };
        let said = match self.body.is_empty() {
            true => self.title.clone(),
            false => format!("{}, {}", self.title, self.body).into(),
        };
        let notification = h_flex()
            .id("sample-notification")
            .test_support()
            .aria_label(said)
            .absolute()
            .top(space.md)
            .right(space.md)
            .w(theme::sample_notification_width())
            .p(space.md)
            .gap(space.md)
            .rounded(radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .child(who)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap(space.sm)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_role(TextRole::Label)
                                    .child(self.title),
                            )
                            .child(muted_line(text!("notifications.sample_now"), cx).flex_none()),
                    )
                    .children((!self.body.is_empty()).then(|| {
                        div()
                            .truncate()
                            .text_role(TextRole::List)
                            .text_color(theme.muted_foreground)
                            .child(self.body)
                    })),
            );
        v_flex()
            .id("notification-sample")
            .relative()
            .w(frame.width)
            .h(frame.height)
            .rounded(radius)
            .bg(theme.muted)
            .child(top)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(image.map(|image| {
                        img(image)
                            .absolute()
                            .inset_0()
                            .size_full()
                            .rounded_b(radius)
                            .object_fit(ObjectFit::Fill)
                    }))
                    .child(notification),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .border_1()
                    .border_color(theme.border),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(from: u16, until: u16) -> Band {
        Band::of(&Settings {
            quiet_from: from,
            quiet_to: until,
            ..Settings::default()
        })
    }

    fn minutes(band: Band) -> (u16, u16) {
        (band.minute(End::From), band.minute(End::Until))
    }

    #[test]
    fn quiet_hours_stay_on_the_half_hour_and_apart() {
        let night = band(22 * 60, 8 * 60);
        let track = f32::from(DAY);
        let moved = [
            night.stepped(End::From, true),
            night.stepped(End::Until, false),
            // Over midnight, both ways.
            night.moved(End::From, 13.2 * 60.),
            night.moved(End::Until, 11.3 * 60.),
            // Up against the other end, and the track's own.
            night.moved(End::From, track),
            night.moved(End::Until, 0.),
            night.moved(End::From, -500.),
            night.moved(End::Until, track + 500.),
            // From a time that is on no half hour.
            band(22 * 60 + 10, 8 * 60).stepped(End::From, false),
            // Nothing past noon to go to.
            band(12 * 60, 12 * 60).stepped(End::Until, true),
        ]
        .map(minutes);
        let clock = |hour: u16, minute: u16| hour * 60 + minute;
        assert_eq!(
            moved,
            [
                (clock(22, 30), clock(8, 0)),
                (clock(22, 0), clock(7, 30)),
                (clock(1, 0), clock(8, 0)),
                (clock(22, 0), clock(23, 30)),
                (clock(7, 30), clock(8, 0)),
                (clock(22, 0), clock(22, 30)),
                (clock(12, 0), clock(8, 0)),
                (clock(22, 0), clock(12, 0)),
                (clock(21, 30), clock(8, 0)),
                (clock(12, 0), clock(12, 0)),
            ]
        );
    }

    #[gpui_kit::test]
    async fn only_a_system_that_says_no_is_said_to_block_notifications(cx: &mut gpui_kit::TestAppContext) {
        assert_eq!([None, Some(true), Some(false)].map(blocked), [false, false, true]);
        // A test runs outside an app bundle, so macOS says as little here as Linux and Windows do.
        let here = cx.update(|cx| desktop::allowed(cx)).await;
        assert!(!blocked(here));
    }
}
