//! "Your photo" (docs/DESIGN.md, "Photos"): a picture dropped on a circle, chosen from a file or
//! found on Gravatar is placed in it, then kept as the account's photo. A Google account can have its Google
//! photo instead.

use std::path::PathBuf;

use engine::{AccountId, Provider};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, ThemeStyled as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, DragMoveEvent, Empty, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, NoAction,
    ParentElement as _, PathPromptOptions, Pixels, Point, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task, TestSupportExt as _,
    Window, div, img, point, prelude::FluentBuilder as _,
};

use crate::components::{DraggedIn, TakesFiles, error_line, initial, muted_line, on_files, small_button};
use crate::gravatar::Missing;
use crate::mail::{AccountState, Mail};
use crate::photo::{MAX_ZOOM, Photo, Picture, Placement};
use crate::theme::{self, StyledText as _, TextRole};

const KEY_CONTEXT: &str = "PhotoDialog";
/// How far an arrow key moves the picture, in circle diameters.
const NUDGE: f32 = 0.05;
/// How much the slider's step, and `+` and `-`, zoom.
const SLIDER_STEP: f32 = 0.05;
const KEY_ZOOM: f32 = 0.1;

/// Has Enter press the focused button: a dialog takes it to mean yes, on Cancel too. Call once at
/// startup.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("enter", NoAction {}, Some(KEY_CONTEXT))]);
}

/// Opens the dialog for `account`. Closing it gives the focus back to `opener`.
pub(crate) fn open(
    mail: Entity<Mail>,
    account: AccountId,
    opener: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    opener.focus(window, cx);
    let view = cx.new(|cx| PhotoDialog::new(mail, account, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(text!("photo.title"))
            .w(theme::accounts::photo_dialog_width())
            .p(cx.theme().spacing_tokens().xl)
            .centered()
            .close_button(false)
            .on_ok(|_, _, _| false)
            .on_close({
                let view = view.clone();
                move |_, _, cx| view.update(cx, |this, _| this.google = None)
            })
            .child(view.clone())
    });
}

/// A picture in the circle, before it is the photo.
struct Placed {
    picture: Picture,
    placement: Placement,
    zoom: Entity<SliderState>,
    _zooming: Subscription,
}

/// What went wrong, said under the circle.
struct Problem {
    text: SharedString,
    /// Whether asking Gravatar again may help.
    again: bool,
}

impl Problem {
    fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            again: false,
        }
    }
}

/// The drag that moves the picture in the circle.
struct Placing;

struct PhotoDialog {
    mail: Entity<Mail>,
    account: AccountId,
    circle: FocusHandle,
    placed: Option<Placed>,
    problem: Option<Problem>,
    /// Gravatar was asked and hasn't answered yet.
    asking: bool,
    /// The picture on its way; a newer one takes its place.
    loading: Option<Task<()>>,
    /// The Google photo on its way, or the browser page that asks for it. Closing the dialog, and choosing or
    /// removing a photo, gives up on it at once: the dialog lives on while it fades out.
    google: Option<Task<()>>,
    /// Where the pointer last held the picture.
    held: Point<Pixels>,
    dragged_in: DraggedIn,
    _account: Subscription,
}

impl PhotoDialog {
    fn new(mail: Entity<Mail>, account: AccountId, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            if let Some(placed) = this.placed.take() {
                placed.picture.shown.drop_images(cx);
            }
        })
        .detach();
        Self {
            _account: cx.observe(&mail, |_, _, cx| cx.notify()),
            mail,
            account,
            circle: cx.focus_handle().tab_stop(true),
            placed: None,
            problem: None,
            asking: false,
            loading: None,
            google: None,
            held: Point::default(),
            dragged_in: None,
        }
    }

    fn state<'a>(&self, cx: &'a App) -> Option<&'a AccountState> {
        let accounts = self.mail.read(cx).accounts();
        accounts.iter().find(|state| state.account.id == self.account)
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(text!("dialog.choose")),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update_in(cx, |this, window, cx| this.take(paths, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Reads the one file in `paths`.
    fn take(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        match <[PathBuf; 1]>::try_from(paths) {
            Ok([path]) => {
                self.asking = false;
                let opening = cx.background_spawn(async move { Picture::open(&path).map_err(Problem::new) });
                self.load(opening, window, cx);
            }
            Err(paths) if paths.is_empty() => {}
            Err(_) => {
                self.problem = Some(Problem::new(text!("photo.one_picture")));
                cx.notify();
            }
        }
    }

    fn ask_gravatar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(address) = self.state(cx).map(AccountState::email) else {
            return;
        };
        let answer = self
            .mail
            .update(cx, |mail, cx| mail.ask_gravatar(self.account, cx));
        let asking = cx.background_spawn(async move {
            answer.await.map_err(|missing| Problem {
                text: missing.reason(&address).into(),
                again: missing == Missing::Unreachable,
            })
        });
        self.asking = true;
        self.load(asking, window, cx);
    }

    /// Has the account show its Google photo, which the circle then has too. When none comes, all stays as
    /// it was.
    fn use_google(&mut self, cx: &mut Context<Self>) {
        let (mail, account) = (self.mail.downgrade(), self.account);
        self.google = Some(cx.spawn(async move |this, cx| {
            Mail::use_google_photo(mail, account, cx).await;
            this.update(cx, |this, cx| {
                this.google = None;
                if this.state(cx).is_some_and(|state| state.photo_from_google) {
                    this.problem = None;
                    if let Some(placed) = this.placed.take() {
                        placed.picture.shown.drop_images(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The button of a Google account: it takes the Google photo, or changes it at Google when that is what
    /// the account has.
    fn google_button(&self, state: &AccountState, cx: &Context<Self>) -> Option<Button> {
        let google = Provider::Google;
        if state.account.oauth != Some(google) || !self.mail.read(cx).signs_in_with(google) {
            return None;
        }
        let from_google = state.photo_from_google;
        let label = match (&self.google, from_google) {
            (Some(_), _) => text!("photo.waiting_google"),
            (None, true) => text!("photo.change_google"),
            (None, false) => text!("photo.use_google"),
        };
        let button = small_button("photo-google", label, cx)
            .disabled(self.google.is_some())
            .on_click(cx.listener(move |this, _, _, cx| {
                match from_google {
                    true => this
                        .mail
                        .update(cx, |mail, cx| mail.change_photo_on_google(this.account, cx)),
                    false => this.use_google(cx),
                }
            }));
        Some(button)
    }

    /// Places the picture `reading` ends in. Until then, and when there is none, the circle keeps what it
    /// shows.
    fn load(&mut self, reading: Task<Result<Picture, Problem>>, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            this.update_in(cx, |this, window, cx| {
                this.asking = false;
                match read {
                    Ok(picture) => this.place(picture, window, cx),
                    Err(problem) => this.problem = Some(problem),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn place(&mut self, picture: Picture, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = cx.new(|_| {
            SliderState::new()
                .min(1.)
                .max(MAX_ZOOM)
                .step(SLIDER_STEP)
                .default_value(1.)
        });
        let zooming = cx.subscribe(&zoom, |this, _, event: &SliderEvent, cx| {
            if let (SliderEvent::Change(zoom), Some(placed)) = (event, &mut this.placed) {
                placed.placement = placed.placement.zoomed(zoom.end());
                cx.notify();
            }
        });
        let placed = Placed {
            placement: picture.centred(),
            picture,
            zoom,
            _zooming: zooming,
        };
        if let Some(before) = self.placed.replace(placed) {
            before.picture.shown.drop_images(cx);
        }
        self.problem = None;
        self.circle.focus(window, cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let Some(placed) = &mut self.placed else { return };
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let at = placed.placement;
        placed.placement = match event.keystroke.key.as_str() {
            "left" => at.moved(point(-NUDGE, 0.)),
            "right" => at.moved(point(NUDGE, 0.)),
            "up" => at.moved(point(0., -NUDGE)),
            "down" => at.moved(point(0., NUDGE)),
            "+" | "=" => at.zoomed(at.zoom() + KEY_ZOOM),
            "-" => at.zoomed(at.zoom() - KEY_ZOOM),
            _ => return,
        };
        let zoom = placed.placement.zoom();
        placed
            .zoom
            .update(cx, |slider, cx| slider.set_value(zoom, window, cx));
        cx.stop_propagation();
        cx.notify();
    }

    fn drag(&mut self, event: &DragMoveEvent<Placing>, window: &mut Window, cx: &mut Context<Self>) {
        let at = event.event.position;
        let by = at - std::mem::replace(&mut self.held, at);
        let diameter = theme::accounts::photo_circle().to_pixels(window.rem_size());
        if let Some(placed) = &mut self.placed {
            placed.placement = placed.placement.moved(point(by.x / diameter, by.y / diameter));
            cx.notify();
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(placed) = &self.placed else { return };
        let square = placed.picture.square(placed.placement);
        let saving = self
            .mail
            .update(cx, |mail, cx| mail.choose_photo(self.account, square, cx));
        window
            .spawn(cx, async move |cx| {
                if let Err(problem) = saving.await {
                    cx.update(|window, cx| window.push_notification(problem, cx)).ok();
                }
            })
            .detach();
        self.close(window, cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.google = None;
        window.close_dialog(cx);
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let removed = self
            .mail
            .update(cx, |mail, cx| mail.remove_photo(self.account, cx));
        match removed {
            Ok(()) => self.close(window, cx),
            Err(problem) => {
                self.problem = Some(Problem::new(problem));
                cx.notify();
            }
        }
    }

    /// The circle files are dropped on, with the picture being placed, the account's photo, or its
    /// letter.
    fn render_circle(&self, state: &AccountState, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let diameter = theme::accounts::photo_circle();
        let over = self.dragged_in.is_some() && cx.has_active_drag();
        let circle = div()
            .id("photo-circle")
            .test_support()
            .relative()
            .flex_shrink_0()
            .size(diameter)
            .rounded(theme.radius_full());
        let circle = on_files(circle, cx);
        let edge = div()
            .absolute()
            .inset_0()
            .rounded(theme.radius_full())
            .border(theme::accounts::field_ring())
            .border_color(theme.primary);
        if let Some(placed) = &self.placed {
            let focused = self.circle.is_focused(window) && window.last_input_was_keyboard();
            return circle
                .role(Role::Image)
                .aria_label(text!("photo.new_photo"))
                .track_focus(&self.circle)
                .cursor_grab()
                .on_key_down(cx.listener(Self::on_key))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, _| this.held = event.position),
                )
                .on_drag(Placing, |_, _, _, cx| cx.new(|_| Empty))
                .on_drag_move(cx.listener(Self::drag))
                .child(placed_picture(placed, window, cx))
                .when(over, |circle| circle.child(edge))
                .when(focused, |circle| circle.focus_ring_style(window, cx))
                .into_any_element();
        }
        if let Some(photo) = &state.photo {
            return circle
                .role(Role::Image)
                .aria_label(match state.photo_from_google {
                    true => text!("photo.now_from_google"),
                    false => text!("photo.now"),
                })
                .child(
                    img(covering(photo, 1., window))
                        .size_full()
                        .rounded(theme.radius_full()),
                )
                .when(over, |circle| circle.child(edge))
                .into_any_element();
        }
        circle
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(if over { theme.drop_target } else { theme.muted })
            .border_1()
            .border_dashed()
            .border_color(match over {
                true => theme.primary,
                false => theme.muted_foreground,
            })
            .child(
                div()
                    .text_role(TextRole::Display)
                    .text_color(theme.primary)
                    .child(initial(&state.title())),
            )
            .child(
                muted_line(text!("photo.drop"), cx)
                    .px(theme.spacing_tokens().lg)
                    .text_center(),
            )
            .into_any_element()
    }
}

impl TakesFiles for PhotoDialog {
    fn dragged_in(&mut self) -> &mut DraggedIn {
        &mut self.dragged_in
    }

    fn dropped(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.take(paths, window, cx);
    }
}

/// The copy of `photo` that covers the circle at `zoom`.
fn covering(photo: &Photo, zoom: f32, window: &Window) -> std::sync::Arc<gpui_kit::RenderImage> {
    let side = theme::accounts::photo_circle()
        .to_pixels(window.rem_size())
        .scale(window.scale_factor() * zoom);
    photo.covering(side.into())
}

/// The part of the picture in the circle. GPUI clips to a rectangle, so a ring as wide as the
/// square's corners, in the dialog's own colour, cuts the circle out.
fn placed_picture(placed: &Placed, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let diameter = theme::accounts::photo_circle();
    let corners = theme::accounts::photo_corners();
    let Bounds { origin, size } = placed.placement.bounds();
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .child(
            img(covering(&placed.picture.shown, placed.placement.zoom(), window))
                .object_fit(gpui_kit::ObjectFit::Fill)
                .id("photo-placed")
                .test_support()
                .absolute()
                .left(diameter * origin.x)
                .top(diameter * origin.y)
                .w(diameter * size.width)
                .h(diameter * size.height),
        )
        .child(
            div()
                .absolute()
                .inset(-corners)
                .rounded(theme.radius_full())
                .border(corners)
                .border_color(theme.background),
        )
}

impl Render for PhotoDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.state(cx) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let slider = self.placed.as_ref().map(|placed| {
            div()
                .id("photo-zoom")
                .test_support()
                .w(theme::accounts::photo_circle())
                .child(Slider::new(&placed.zoom).accessibility_label(text!("photo.zoom")))
        });
        let problem = self.problem.as_ref().map(|problem| {
            let again = problem.again.then(|| {
                small_button("photo-again", text!("trouble.try_again"), cx)
                    .flex_shrink_0()
                    .disabled(self.asking)
                    .on_click(cx.listener(|this, _, window, cx| this.ask_gravatar(window, cx)))
            });
            h_flex()
                .id("photo-problem")
                .test_support()
                .role(Role::Alert)
                .aria_label(problem.text.clone())
                .max_w_full()
                .gap(space.md)
                .child(error_line(problem.text.clone(), cx).min_w_0())
                .children(again)
        });
        let gravatar = small_button(
            "photo-gravatar",
            if self.asking {
                text!("accounts.looking")
            } else {
                text!("photo.use_gravatar")
            },
            cx,
        )
        .disabled(self.asking)
        .on_click(cx.listener(|this, _, window, cx| this.ask_gravatar(window, cx)));
        let file = small_button("photo-file", text!("photo.choose_file"), cx)
            .on_click(cx.listener(|this, _, window, cx| this.choose_file(window, cx)));
        let note = text!("photo.gravatar_note", address = state.email());
        let sized = |id: &'static str, label: SharedString| {
            Button::new(id)
                .h(theme::control_height())
                .px(space.md)
                .rounded(theme::accounts::small_radius())
                .label(label)
        };
        let remove = state.photo.is_some().then(|| {
            sized("photo-remove", text!("photo.remove"))
                .ghost()
                .ml(-space.md)
                .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx)))
        });
        let nothing = self.placed.is_none();
        let save = sized("photo-save", text!("photo.use"))
            .primary()
            .disabled(nothing)
            .when(nothing, |save| {
                save.bg(theme.muted).text_color(theme.muted_foreground)
            })
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        v_flex()
            .key_context(KEY_CONTEXT)
            .w_full()
            .pt(space.sm)
            .items_center()
            .gap(space.lg)
            .child(self.render_circle(state, window, cx))
            .children(slider)
            .children(problem)
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .gap(space.md)
                    .child(
                        v_flex()
                            .items_center()
                            .gap(space.sm)
                            .children(self.google_button(state, cx))
                            .child(h_flex().gap(space.sm).child(gravatar).child(file)),
                    )
                    .child(muted_line(note, cx).w_full().text_center()),
            )
            .child(
                h_flex()
                    .w_full()
                    .mt(space.sm)
                    .gap(space.sm)
                    .flex_wrap()
                    .children(remove)
                    .child(
                        sized("photo-cancel", text!("dialog.cancel"))
                            .ghost()
                            .ml_auto()
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .child(save),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    use engine::testing::FakeServer;
    use engine::{Account, Identity};
    use fixture::HttpServer;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, ExternalPaths, FileDropEvent, InputEvent as _, TestAppContext, VisualTestContext,
        WindowOptions, px,
    };
    use image::{ImageFormat, Rgb, RgbImage};

    use mail_store::Store;

    use super::*;
    use crate::Profile;
    use crate::google::testing::{ABOUT, Answer, MAIL_ONLY, MAIL_TOKEN, PERMITTED, PICTURE, Server};
    use crate::google::{Google, PERSONAL_INFO};
    use crate::gravatar::{Gravatar, code};
    use crate::inbox::Inbox;
    use crate::mail::Status;
    use crate::photo::SIDE;

    const FIRST: AccountId = AccountId(1);
    const SECOND: AccountId = AccountId(2);
    const FIRST_ADDRESS: &str = "demo1@example.org";

    /// A window on the mail of two accounts, with a Gravatar that counts who asks.
    struct Demo {
        directory: tempfile::TempDir,
        mail: Entity<Mail>,
        inbox: Entity<Inbox>,
        window: AnyWindowHandle,
        gravatar: HttpServer,
    }

    impl Demo {
        /// The window, where gravatar.com answers for the first account with `status` and `body`.
        async fn open(cx: &mut TestAppContext, status: u16, body: Vec<u8>) -> Self {
            Self::open_with(cx, status, body, |_, _| {}).await
        }

        /// [`Demo::open`] on a profile and store that `prepare` changed.
        async fn open_with(
            cx: &mut TestAppContext,
            status: u16,
            body: Vec<u8>,
            prepare: impl FnOnce(&mut Profile, &mut Store),
        ) -> Self {
            cx.update(|cx| {
                gpui_kit::init(cx);
                crate::init(cx);
            });
            let directory = tempfile::tempdir().unwrap();
            let gravatar = HttpServer::start(vec![(asked(), status, body)]);
            let mut profile = Profile::scratch(directory.path());
            profile.gravatar = Gravatar::via(&gravatar.base());
            let mut store = Store::open(&profile.database, &profile.key).unwrap();
            for account in [FIRST, SECOND] {
                assert_eq!(crate::demo::seed(&mut store, 0).unwrap(), account);
            }
            prepare(&mut profile, &mut store);
            drop(store);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            mail.update(cx, |mail, cx| {
                for account in [FIRST, SECOND] {
                    mail.set_status(account, Status::UpToDate);
                }
                mail.reload(cx);
            });
            let opening = cx.update(|cx| {
                let mail = mail.clone();
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Inbox::new(mail, window, cx))
                })
            });
            let (window, inbox) = opening.await.expect("open the inbox window");
            Self {
                directory,
                mail,
                inbox,
                window,
                gravatar,
            }
        }

        /// Runs `step` in the window, then waits for what it started and for the dialog to move.
        fn run<R>(&self, cx: &mut TestAppContext, step: impl FnOnce(&mut Window, &mut App) -> R) -> R {
            let result = cx
                .update_window(self.window, |_, window, cx| {
                    window.render_frame(cx);
                    step(window, cx)
                })
                .unwrap();
            self.settle(cx);
            result
        }

        /// [`Demo::open`] where the first account signed in with Google, which gave it `token`.
        async fn open_with_google(
            cx: &mut TestAppContext,
            google: &Server,
            silent: &TcpListener,
            token: &str,
            prepare: impl FnOnce(&mut Store),
        ) -> Self {
            cx.executor().allow_parking();
            let demo = Self::open_with(cx, 404, Vec::new(), |profile, store| {
                let client = google.client();
                profile.oauth = Arc::new(move |_| Some(client.clone()));
                profile.google = Google::via(&google.base);
                let account = Account {
                    oauth: Some(Provider::Google),
                    host: "127.0.0.1".into(),
                    port: silent.local_addr().unwrap().port(),
                    ..store.accounts().unwrap()[0].clone()
                };
                store.save_account(&account).unwrap();
                profile
                    .passwords
                    .set(&account.host, &account.username, token)
                    .unwrap();
                prepare(store);
            })
            .await;
            demo.mail.update(cx, |mail, _| {
                mail.fake_imap = Some(FakeServer::new(FIRST_ADDRESS, MAIL_TOKEN));
            });
            demo
        }

        fn label(&self, cx: &mut TestAppContext, id: &'static str) -> String {
            self.run(cx, |window, _| {
                window.find(id).label().map_or_default(str::to_owned)
            })
        }

        /// Comes back from the page the browser was sent to with `answer`, and waits for what follows.
        fn answer_in_browser(&self, cx: &mut TestAppContext, answer: &str) {
            engine::testing::redirect_back(&cx.opened_url().unwrap(), answer);
            for _ in 0..1000 {
                self.settle(cx);
                if self.label(cx, "photo-google") != "Waiting for Google\u{2026}" {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("the dialog still waits for Google");
        }

        fn settle(&self, cx: &mut TestAppContext) {
            for _ in 0..2 {
                cx.run_until_parked();
                cx.executor().advance_clock(Duration::from_millis(500));
                cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
            }
        }

        fn click(&self, cx: &mut TestAppContext, id: &'static str) {
            self.run(cx, |window, cx| window.click(id, cx));
        }

        fn press(&self, cx: &mut TestAppContext, keys: &[&str]) {
            for key in keys {
                self.run(cx, |window, cx| window.press(key, cx));
            }
        }

        /// Opens the first account's dialog from the account button.
        fn open_dialog(&self, cx: &mut TestAppContext) {
            self.click(cx, "account");
            let item = match self.shows(cx, "account-add-photo") {
                true => "account-add-photo",
                false => "account-photo",
            };
            self.click(cx, item);
            assert!(self.shows(cx, "photo-circle"));
        }

        fn drop_files(&self, cx: &mut TestAppContext, files: &[&Path]) {
            let paths = ExternalPaths(files.iter().map(|&file| file.to_owned()).collect());
            self.run(cx, |window, cx| {
                let position = window.find("photo-circle").bounds().center();
                window.dispatch_event(FileDropEvent::Entered { position, paths }.to_platform_input(), cx);
                window.render_frame(cx);
                window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
            });
        }

        fn shows(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
            self.run(cx, |window, _| window.try_find(id).is_some())
        }

        fn focused(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
            self.run(cx, |window, _| window.find(id).focused() == Some(true))
        }

        /// What is said under the circle.
        fn problem(&self, cx: &mut TestAppContext) -> Option<String> {
            self.run(cx, |window, _| {
                window
                    .try_find("photo-problem")
                    .and_then(|problem| problem.label().map(str::to_owned))
            })
        }

        /// Where the placed picture starts from the circle's top left, and its width.
        fn placed(&self, cx: &mut TestAppContext) -> [Pixels; 3] {
            self.run(cx, |window, _| {
                let circle = window.find("photo-circle").bounds().origin;
                let picture = window.find("photo-placed").bounds();
                let from = picture.origin - circle;
                [from.x, from.y, picture.size.width]
            })
        }

        /// The photos the store has, and whether each account shows one.
        fn photos(&self, cx: &mut TestAppContext) -> [(Option<Vec<u8>>, bool); 2] {
            cx.update(|cx| {
                let mail = self.mail.read(cx);
                [FIRST, SECOND].map(|account| {
                    let mut states = mail.accounts().iter();
                    let state = states.find(|state| state.account.id == account).unwrap();
                    (
                        mail.store().account_photo(account).unwrap(),
                        state.photo.is_some(),
                    )
                })
            })
        }

        /// A file with a picture 400 pixels wide and 200 high.
        fn picture(&self) -> PathBuf {
            let path = self.directory.path().join("picture.png");
            std::fs::write(&path, png()).unwrap();
            path
        }
    }

    /// What is asked of gravatar.com for the first account.
    fn asked() -> String {
        format!("/gravatar.com/avatar/{}?s=256&d=404", code(FIRST_ADDRESS))
    }

    fn png() -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        RgbImage::from_pixel(400, 200, Rgb([31, 95, 166]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    #[gpui_kit::test]
    async fn only_use_my_gravatar_makes_a_request_and_makes_one(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 200, png()).await;
        demo.open_dialog(cx);
        demo.click(cx, "photo-file");
        let picture = demo.picture();
        cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.directories && !options.multiple);
            Some(vec![picture])
        });
        demo.settle(cx);
        assert!(demo.shows(cx, "photo-placed"));
        demo.click(cx, "photo-save");
        assert!(demo.photos(cx)[0].1 && !demo.shows(cx, "photo-circle"));
        demo.open_dialog(cx);
        assert_eq!(demo.gravatar.requested(), [""; 0]);
        demo.click(cx, "photo-gravatar");
        assert!(demo.shows(cx, "photo-placed"));
        assert_eq!(demo.gravatar.requested(), [asked()]);
    }

    #[gpui_kit::test]
    async fn what_became_of_the_gravatar_is_said_and_only_a_site_out_of_reach_is_tried_again(
        cx: &mut TestAppContext,
    ) {
        let mut said = Vec::new();
        for (status, body) in [(404, Vec::new()), (500, Vec::new()), (200, b"<html>".to_vec())] {
            let demo = Demo::open(cx, status, body).await;
            demo.open_dialog(cx);
            demo.click(cx, "photo-gravatar");
            let again = demo.shows(cx, "photo-again");
            if again {
                demo.click(cx, "photo-again");
            }
            said.push((demo.problem(cx).unwrap(), again, demo.gravatar.requested().len()));
        }
        let none = format!("There is no Gravatar for {FIRST_ADDRESS}.");
        let unreachable = "gravatar.com couldn't be reached.".to_owned();
        let unfit = "What gravatar.com sent isn't a picture Merle can open.".to_owned();
        assert_eq!(
            said,
            [(none, false, 1), (unreachable, true, 2), (unfit, false, 1),]
        );
    }

    #[gpui_kit::test]
    async fn a_picture_is_placed_by_dragging_the_arrow_keys_the_slider_plus_and_minus(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 404, Vec::new()).await;
        demo.open_dialog(cx);
        demo.drop_files(cx, &[&demo.picture()]);
        let drag = |cx: &mut TestAppContext, by: f32| {
            demo.run(cx, |window, cx| {
                let from = window.find("photo-circle").bounds().center();
                window.drag(from, point(from.x + px(by), from.y), cx);
            });
        };
        let dropped = demo.placed(cx);
        demo.press(cx, &["right"]);
        let nudged = demo.placed(cx);
        demo.press(cx, &["left"]);
        drag(cx, 20.);
        let dragged = demo.placed(cx);
        drag(cx, 500.);
        let to_its_edge = demo.placed(cx);
        demo.press(cx, &["+"]);
        let zoomed = demo.placed(cx);
        demo.press(cx, &["-", "-"]);
        let smallest = demo.placed(cx);
        demo.press(cx, &["tab", "end"]);
        let largest = demo.placed(cx);
        for (step, placed, expected) in [
            ("dropped", dropped, [-84., 0., 336.]),
            ("nudged", nudged, [-75.6, 0., 336.]),
            ("dragged", dragged, [-64., 0., 336.]),
            ("to its edge", to_its_edge, [0., 0., 336.]),
            ("zoomed", zoomed, [-8.4, -8.4, 369.6]),
            ("smallest", smallest, [0., 0., 336.]),
            ("largest", largest, [-252., -252., 1344.]),
        ] {
            // Layout snaps each edge to a device pixel.
            let near = |(at, expected): (Pixels, f32)| (f32::from(at) - expected).abs() < 1.;
            assert!(
                placed.into_iter().zip(expected).all(near),
                "{step}: {placed:?}, not {expected:?}"
            );
        }
    }

    #[gpui_kit::test]
    async fn a_drop_that_is_not_one_picture_says_so_and_keeps_the_one_before(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 404, Vec::new()).await;
        demo.open_dialog(cx);
        let picture = demo.picture();
        let text = demo.directory.path().join("notes.png");
        std::fs::write(&text, "Not a picture.").unwrap();
        demo.drop_files(cx, &[&picture]);
        demo.press(cx, &["right"]);
        let before = demo.placed(cx);
        assert_eq!(demo.problem(cx), None);
        let drops: [&[&Path]; 3] = [&[&picture, &text], &[demo.directory.path()], &[&text]];
        let said = drops.map(|files| {
            demo.drop_files(cx, files);
            assert_eq!(demo.placed(cx), before);
            demo.problem(cx).unwrap()
        });
        let not_a_picture = "That file isn't a picture Merle can open.";
        assert_eq!(
            said,
            ["Drop one picture at a time.", not_a_picture, not_a_picture]
        );
    }

    #[gpui_kit::test]
    async fn cancel_and_escape_change_nothing(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 404, Vec::new()).await;
        let leave: [&dyn Fn(&mut TestAppContext); 3] = [
            &|cx| demo.click(cx, "photo-cancel"),
            &|cx| demo.press(cx, &["escape"]),
            &|cx| {
                demo.press(cx, &["tab"; 4]);
                assert!(demo.focused(cx, "photo-cancel"));
                demo.press(cx, &["enter"]);
            },
        ];
        for leave in leave {
            demo.open_dialog(cx);
            demo.drop_files(cx, &[&demo.picture()]);
            leave(cx);
            assert!(!demo.shows(cx, "photo-circle"));
            assert_eq!(demo.photos(cx), [(None, false), (None, false)]);
        }
    }

    #[gpui_kit::test]
    async fn a_photo_is_saved_for_that_account_only_and_can_be_removed(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 404, Vec::new()).await;
        demo.open_dialog(cx);
        assert!(!demo.shows(cx, "photo-remove"));
        demo.drop_files(cx, &[&demo.picture()]);
        demo.click(cx, "photo-save");
        assert!(!demo.shows(cx, "photo-circle"));
        let [(kept, shown), other] = demo.photos(cx);
        let kept = image::load_from_memory(&kept.unwrap()).unwrap();
        assert_eq!((kept.width(), kept.height(), shown), (SIDE, SIDE, true));
        assert_eq!(other, (None, false));
        demo.open_dialog(cx);
        assert_eq!(demo.label(cx, "photo-circle"), "Your photo now");
        demo.click(cx, "photo-remove");
        assert!(!demo.shows(cx, "photo-circle"));
        assert_eq!(demo.photos(cx), [(None, false), (None, false)]);
    }

    #[gpui_kit::test]
    async fn add_a_photo_saves_one_for_the_account_shown_and_ends_the_offer(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 404, Vec::new()).await;
        demo.run(cx, |window, cx| {
            demo.inbox
                .update(cx, |inbox, cx| inbox.show_inbox_of(SECOND, window, cx));
        });
        demo.click(cx, "account");
        demo.click(cx, "account-add-photo");
        demo.drop_files(cx, &[&demo.picture()]);
        demo.click(cx, "photo-save");
        let photos = demo.photos(cx).map(|(kept, shown)| (kept.is_some(), shown));
        let badge = demo.shows(cx, "account-photo-badge");
        demo.click(cx, "account");
        assert_eq!(
            (photos, badge, demo.shows(cx, "account-photo-offer")),
            ([(false, false), (true, true)], false, false)
        );
    }

    #[gpui_kit::test]
    async fn offering_a_photo_asks_no_server(cx: &mut TestAppContext) {
        let demo = Demo::open(cx, 200, png()).await;
        assert!(demo.shows(cx, "account-photo-badge"));
        demo.open_dialog(cx);
        demo.press(cx, &["escape"]);
        demo.click(cx, "account");
        demo.click(cx, "account-no-thanks");
        assert!(!demo.shows(cx, "account-photo-badge"));
        assert_eq!(demo.gravatar.requested(), [""; 0]);
    }

    #[gpui_kit::test]
    async fn a_photo_is_set_by_keyboard_alone_and_the_focus_returns_to_the_account_button(
        cx: &mut TestAppContext,
    ) {
        let demo = Demo::open(cx, 200, png()).await;
        demo.click(cx, "account");
        demo.press(cx, &["down", "down", "enter"]);
        assert!(demo.focused(cx, "photo-gravatar"));
        demo.press(cx, &["enter"]);
        assert!(demo.focused(cx, "photo-circle"));
        demo.press(cx, &["tab"; 5]);
        assert!(demo.focused(cx, "photo-save"));
        demo.press(cx, &["enter"]);
        assert!(demo.photos(cx)[0].1);
        assert!(demo.focused(cx, "account"));
    }

    #[gpui_kit::test]
    async fn an_older_google_account_gets_its_photo_through_the_permission_page(cx: &mut TestAppContext) {
        let google = Server::start(vec![Answer::ada(), Answer::ok(PICTURE, png())]);
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let demo = Demo::open_with_google(cx, &google, &silent, MAIL_ONLY, |_| {}).await;
        demo.open_dialog(cx);
        assert_eq!(demo.label(cx, "photo-google"), "Use my Google photo");
        demo.click(cx, "photo-google");
        assert_eq!(demo.label(cx, "photo-google"), "Waiting for Google\u{2026}");
        let page = cx.opened_url().unwrap();
        assert!(page.contains("scope=mail%20profile&"), "{page}");
        demo.answer_in_browser(cx, "error=access_denied");
        assert_eq!(demo.label(cx, "photo-google"), "Use my Google photo");
        assert_eq!((demo.problem(cx), demo.photos(cx)[0].1), (None, false));
        assert_eq!(google.paths(), [""; 0]);
        demo.click(cx, "photo-google");
        demo.answer_in_browser(cx, "code=c0de");
        assert_eq!(demo.label(cx, "photo-circle"), "Your photo now, from Google");
        assert_eq!(demo.label(cx, "photo-google"), "Change it on Google");
        assert_eq!(demo.photos(cx).map(|(_, shown)| shown), [true, false]);
    }

    #[gpui_kit::test]
    async fn a_photo_from_google_is_changed_there_and_asked_for_again_on_return(cx: &mut TestAppContext) {
        let google = Server::start(vec![Answer::ada(), Answer::ok(PICTURE, png())]);
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let old = png();
        let demo = Demo::open_with_google(cx, &google, &silent, PERMITTED, |store| {
            store.set_google_photo(FIRST, &old, false).unwrap();
            store.set_google_asked(FIRST, Some(SystemTime::now())).unwrap();
        })
        .await;
        let come_back = |cx: &mut TestAppContext| {
            VisualTestContext::from_window(demo.window, cx).deactivate_window();
            demo.run(cx, |window, _| window.activate_window());
        };
        demo.open_dialog(cx);
        come_back(cx);
        assert_eq!(google.paths(), [""; 0]);
        demo.click(cx, "photo-google");
        assert_eq!(cx.opened_url().as_deref(), Some(PERSONAL_INFO));
        come_back(cx);
        come_back(cx);
        assert_eq!(google.paths(), [ABOUT, PICTURE]);
        let kept = demo.photos(cx)[0].0.take().unwrap();
        assert_ne!(kept, old);
        assert_eq!(demo.label(cx, "photo-circle"), "Your photo now, from Google");
    }

    #[gpui_kit::test]
    async fn googles_late_answer_changes_nothing_once_the_user_did_something_else(cx: &mut TestAppContext) {
        let chosen = png();
        for (button, kept) in [
            ("escape", Some(400)),
            ("photo-cancel", Some(400)),
            ("photo-remove", None),
            ("photo-save", Some(SIDE)),
        ] {
            let google = Server::start(vec![Answer::ada(), Answer::ok(PICTURE, png())]);
            let silent = TcpListener::bind("127.0.0.1:0").unwrap();
            let demo = Demo::open_with_google(cx, &google, &silent, PERMITTED, |store| {
                store.set_account_photo(FIRST, Some(&chosen)).unwrap();
                store.set_google_asked(FIRST, Some(SystemTime::now())).unwrap();
            })
            .await;
            demo.open_dialog(cx);
            if button == "photo-save" {
                demo.drop_files(cx, &[&demo.picture()]);
            }
            cx.update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                window.click("photo-google", cx);
            })
            .unwrap();
            while google.paths().len() < 2 {
                assert!(cx.executor().tick(), "{button}: Google was never asked");
            }
            match button {
                "escape" => demo.press(cx, &["escape"]),
                _ => demo.click(cx, button),
            }
            assert!(!demo.shows(cx, "photo-circle"), "{button}");
            let (photo, shown) = demo.photos(cx)[0].clone();
            let width = photo.map(|png| image::load_from_memory(&png).unwrap().width());
            assert_eq!((width, shown), (kept, kept.is_some()), "{button}");
            let is_chosen = cx.update(|cx| demo.mail.read(cx).store().photo_is_chosen(FIRST));
            assert!(is_chosen.unwrap(), "{button}");
        }
    }

    #[gpui_kit::test]
    async fn in_settings_only_a_google_account_is_offered_its_photo_and_the_focus_returns(
        cx: &mut TestAppContext,
    ) {
        let google = Server::start(Vec::new());
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let demo = Demo::open_with_google(cx, &google, &silent, MAIL_ONLY, |_| {}).await;
        demo.press(cx, &["ctrl-,"]);
        let offered =
            [("account-1", "photo-account-1"), ("account-2", "photo-account-2")].map(|(row, photo)| {
                demo.click(cx, row);
                demo.click(cx, photo);
                let offered = demo.shows(cx, "photo-google");
                demo.press(cx, &["escape"]);
                assert!(
                    !demo.shows(cx, "photo-circle") && demo.focused(cx, photo),
                    "{photo}"
                );
                offered
            });
        assert_eq!(offered, [true, false]);
    }

    /// Settings › Accounts with the first account open.
    async fn open_in_settings(cx: &mut TestAppContext, status: u16, body: Vec<u8>) -> Demo {
        let demo = Demo::open(cx, status, body).await;
        demo.press(cx, &["ctrl-,"]);
        demo.click(cx, "account-1");
        demo
    }

    const NOT_ASKED: &str = "Not looked up yet. Looking sends a code made from this address to gravatar.com.";
    const FOUND: &str = "Found for this address. Change it at gravatar.com.";
    const UNREACHABLE: &str = "gravatar.com couldn't be reached.";

    #[gpui_kit::test]
    async fn only_look_now_asks_gravatar_and_its_answer_is_kept(cx: &mut TestAppContext) {
        for (status, body, said, failed, asked_again) in [
            (200, png(), FOUND, None, false),
            (404, Vec::new(), "Not found.", None, true),
            (500, Vec::new(), NOT_ASKED, Some(UNREACHABLE), true),
        ] {
            let demo = open_in_settings(cx, status, body).await;
            let on_gravatar = |cx: &mut TestAppContext| {
                demo.click(cx, "account-1");
                demo.click(cx, "account-1");
                demo.label(cx, "on-gravatar-1")
            };
            assert_eq!(on_gravatar(cx), NOT_ASKED);
            assert_eq!(demo.gravatar.requested(), [""; 0]);
            demo.click(cx, "look-now-1");
            assert_eq!(on_gravatar(cx), said);
            let why = demo.run(cx, |window, _| {
                window
                    .try_find("gravatar-failed-1")
                    .and_then(|failed| failed.label().map(str::to_owned))
            });
            assert_eq!(why.as_deref(), failed, "{status}");
            assert_eq!(demo.shows(cx, "look-now-1"), asked_again, "{status}");
            assert_eq!(demo.gravatar.requested(), [asked()], "{status}");
            let kept = cx.update(|cx| demo.mail.read(cx).store().gravatar_answer(FIRST).unwrap());
            assert_eq!(
                kept.map(|answer| answer.png.is_some()),
                match status {
                    200 => Some(true),
                    404 => Some(false),
                    _ => None,
                }
            );
        }
    }

    /// What the circles of the first account show, and what each says.
    fn circles(demo: &Demo, cx: &mut TestAppContext) -> [(bool, String); 2] {
        demo.run(cx, |window, _| {
            ["seen-by-gravatar", "seen-by-others"].map(|id| {
                let circle = window.find(id);
                let photo = window
                    .find_all("avatar-photo")
                    .iter()
                    .any(|photo| circle.bounds().contains(&photo.bounds().center()));
                (photo, circle.label().unwrap_or_default().to_owned())
            })
        })
    }

    #[gpui_kit::test]
    async fn the_circles_have_a_photo_only_where_gravatar_answered_with_one(cx: &mut TestAppContext) {
        let letters = [
            (false, "Apps that ask Gravatar: See \u{201c}A\u{201d}".to_owned()),
            (false, "Everyone else: See \u{201c}A\u{201d}".to_owned()),
        ];
        let found = {
            let mut found = letters.clone();
            found[0] = (true, "Apps that ask Gravatar: See your photo".to_owned());
            found
        };
        for (status, body, after) in [(404, Vec::new(), &letters), (200, png(), &found)] {
            let demo = open_in_settings(cx, status, body).await;
            demo.click(cx, "photo-account-1");
            demo.drop_files(cx, &[&demo.picture()]);
            demo.click(cx, "photo-save");
            assert!(demo.photos(cx)[0].1);
            assert_eq!(circles(&demo, cx), letters, "{status}: before it was asked");
            assert!(!demo.shows(cx, "seen-by-key"));
            demo.click(cx, "look-now-1");
            assert_eq!(&circles(&demo, cx), after, "{status}");
            cx.simulate_window_resize(demo.window, crate::theme::narrow_window_size());
            let [gravatar, others] = demo.run(cx, |window, _| {
                ["seen-by-gravatar", "seen-by-others"].map(|id| window.find(id).bounds())
            });
            assert_eq!(gravatar.size.width, others.size.width, "{status}");
            assert!(
                others.right() <= crate::theme::narrow_window_size().width,
                "{others:?}"
            );
        }
    }

    #[gpui_kit::test]
    async fn what_use_my_gravatar_finds_shows_in_settings_until_the_address_changes(cx: &mut TestAppContext) {
        let demo = open_in_settings(cx, 200, png()).await;
        demo.click(cx, "photo-account-1");
        demo.click(cx, "photo-gravatar");
        demo.press(cx, &["escape"]);
        assert_eq!(demo.label(cx, "on-gravatar-1"), FOUND);
        demo.mail.update(cx, |mail, cx| {
            let other = Identity {
                email: "ada@example.net".into(),
                ..mail.identities(FIRST).unwrap().default_identity()
            };
            mail.save_identity(FIRST, Some(FIRST_ADDRESS), other, cx).unwrap();
        });
        demo.settle(cx);
        assert_eq!(demo.label(cx, "on-gravatar-1"), NOT_ASKED);
        assert!(!circles(&demo, cx)[0].0);
    }
}
