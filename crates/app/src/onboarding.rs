//! The first launch of docs/DESIGN.md "Onboarding": a welcome over a full-bleed etching, then
//! four steps in a shell of a left column and an art panel: the address, the sign-in (both
//! [`AccountSetup`]), sealing letters with an OpenPGP key, and the first sync with Appearance and
//! Density. Only the print on screen is decoded, and the onboarding drops it when it closes.

use std::sync::Arc;
use std::time::SystemTime;

use engine::{AccountId, Address, Appearance, Density};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, Theme, ThemeStyled as _, h_flex,
    v_flex,
};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ObjectFit,
    ParentElement as _, PathPromptOptions, Pixels, Render, RenderImage, Role, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task, TestSupportExt as _,
    Toggled, Window, div, ease_out_quint, img, point, prelude::FluentBuilder as _, px, relative,
};
use mail_pgp::{PublicKey, own_encryption_key};

use crate::assets::Print;
use crate::components::{
    FetchBar, address_lines, first_sync, mark, muted_line, photo_offer, step_button, step_heading, wordmark,
};
use crate::mail::homebase::HomebaseAccount;
use crate::mail::{Mail, SyncProgress};
use crate::openpgp::{holds_secret_key, usable};
use crate::photo_dialog;
use crate::settings::{fingerprint, segment};
use crate::setup::homebase::summary;
use crate::setup::{AccountSetup, SetupEvent, SetupStage};
use crate::theme::{self, StyledText as _, Swatch, TextRole};

/// Where the first launch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Welcome,
    Address,
    SignIn,
    Seal,
    Sync,
}

impl Step {
    /// The etching the step shows.
    pub fn print(self) -> Print {
        match self {
            Self::Welcome => Print::PontAuChange,
            Self::Address => Print::PetitPont,
            Self::SignIn => Print::Galerie,
            Self::Seal => Print::Stryge,
            Self::Sync => Print::SaintEtienne,
        }
    }

    /// The step's place in the progress, 1 to 4; the welcome has none.
    fn number(self) -> usize {
        match self {
            Self::Welcome => 0,
            Self::Address => 1,
            Self::SignIn => 2,
            Self::Seal => 3,
            Self::Sync => 4,
        }
    }
}

const STEPS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingEvent {
    /// Open inbox.
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Welcome,
    Account,
    Seal,
    Sync,
}

/// What "Seal your letters" does with its primary button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SealChoice {
    Create,
    Import,
    Skip,
}

impl SealChoice {
    const ALL: [Self; 3] = [Self::Create, Self::Import, Self::Skip];

    fn button_label(self) -> &'static str {
        match self {
            Self::Create => "Create my key",
            Self::Import => "Choose key file…",
            Self::Skip => "Skip for now",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Create => "seal-create",
            Self::Import => "seal-import",
            Self::Skip => "seal-skip",
        }
    }

    /// The choice `by` places along from this one, held at the ends.
    fn moved(self, by: isize) -> Self {
        let index = Self::ALL
            .iter()
            .position(|choice| *choice == self)
            .unwrap_or_default();
        let last = Self::ALL.len() - 1;
        Self::ALL[index.saturating_add_signed(by).min(last)]
    }
}

/// A secret key file chosen to import, with the passphrase it may need.
struct KeyImport {
    armored: String,
    passphrase: Entity<InputState>,
    importing: Option<Task<()>>,
}

/// The key made, imported or already kept: its fingerprint, and whether it is for the account's
/// address, so mail sent from it carries the key in its Autocrypt header.
struct ReadyKey {
    fingerprint: String,
    for_owner: bool,
    already_kept: bool,
}

struct Seal {
    choice: SealChoice,
    /// The radio group of choices, which takes ↑ ↓ and Space.
    choices: FocusHandle,
    /// The file chooser and the reading of the file chosen.
    choosing: Option<Task<()>>,
    import: Option<KeyImport>,
    ready: Option<ReadyKey>,
    error: Option<SharedString>,
}

/// One etching in one light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plate {
    print: Print,
    night: bool,
}

struct Picture {
    plate: Plate,
    image: Arc<RenderImage>,
}

/// The print on screen and, for the length of a cross-fade, the one before it. Nothing else is
/// kept decoded.
#[derive(Default)]
struct Art {
    shown: Option<Picture>,
    leaving: Option<Picture>,
    loading: Option<(Plate, Task<()>)>,
    /// Counts cross-fades, so each animates afresh and only the latest drops its leaving print.
    fades: usize,
    fading: Option<Task<()>>,
}

impl Art {
    fn drop_images(&mut self, cx: &mut App) {
        for picture in [self.shown.take(), self.leaving.take()].into_iter().flatten() {
            cx.drop_image(picture.image, None);
        }
    }
}

pub struct Onboarding {
    mail: Entity<Mail>,
    stage: Stage,
    welcome: FocusHandle,
    setup: Option<Entity<AccountSetup>>,
    owner: Option<Address>,
    seal: Seal,
    button: FocusHandle,
    first_sync: Option<Entity<FirstSync>>,
    art: Art,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OnboardingEvent> for Onboarding {}

impl Focusable for Onboarding {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.stage {
            Stage::Welcome => self.welcome.clone(),
            Stage::Account => self
                .setup
                .as_ref()
                .map_or_else(|| self.welcome.clone(), |setup| setup.focus_handle(cx)),
            Stage::Seal if self.seal.ready.is_some() || self.homebase_added(cx).is_some() => {
                self.button.clone()
            }
            Stage::Seal => self.seal.choices.clone(),
            Stage::Sync => self
                .first_sync
                .as_ref()
                .map_or_else(|| self.button.clone(), |first_sync| first_sync.focus_handle(cx)),
        }
    }
}

impl Onboarding {
    /// Opens on the welcome, with Get started focused so Return goes on.
    pub fn new(mail: Entity<Mail>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let welcome = cx.focus_handle().tab_stop(true);
        welcome.focus(window, cx);
        let subscriptions = vec![
            cx.observe_global::<Theme>(Self::sync_art),
            cx.on_release(|this, cx| this.art.drop_images(cx)),
        ];
        let mut onboarding = Self {
            mail,
            stage: Stage::Welcome,
            welcome,
            setup: None,
            owner: None,
            seal: Seal {
                choice: SealChoice::Create,
                choices: cx.focus_handle().tab_stop(true),
                choosing: None,
                import: None,
                ready: None,
                error: None,
            },
            button: cx.focus_handle().tab_stop(true),
            first_sync: None,
            art: Art::default(),
            _subscriptions: subscriptions,
        };
        onboarding.sync_art(cx);
        onboarding
    }

    pub fn step(&self, cx: &App) -> Step {
        match self.stage {
            Stage::Welcome => Step::Welcome,
            Stage::Account => match self.setup.as_ref().and_then(|setup| setup.read(cx).stage()) {
                Some(SetupStage::SignIn | SetupStage::Homebase) => Step::SignIn,
                _ => Step::Address,
            },
            Stage::Seal => Step::Seal,
            Stage::Sync => Step::Sync,
        }
    }

    fn homebase_added(&self, cx: &App) -> Option<HomebaseAccount> {
        self.setup.as_ref()?.read(cx).homebase_added()
    }

    fn importing(&self) -> bool {
        self.seal
            .import
            .as_ref()
            .is_some_and(|import| import.importing.is_some())
    }

    /// Whether nothing is being decoded, looked up, checked or imported.
    pub fn settled(&self, cx: &App) -> bool {
        self.art.loading.is_none()
            && self.art.fading.is_none()
            && !self.importing()
            && self.setup.as_ref().is_none_or(|setup| {
                let setup = setup.read(cx);
                !setup.checking() && !setup.looking_up()
            })
    }

    /// Whether the account was added here, so the steps left are about it.
    pub fn has_account(&self) -> bool {
        matches!(self.stage, Stage::Seal | Stage::Sync)
    }

    /// Whether no account is in or being added here, so one added elsewhere ends the onboarding.
    pub fn idle(&self, cx: &App) -> bool {
        match self.stage {
            Stage::Welcome => true,
            Stage::Account => self.setup.as_ref().is_none_or(|setup| !setup.read(cx).checking()),
            Stage::Seal | Stage::Sync => false,
        }
    }

    fn get_started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.is_none() {
            let mail = self.mail.clone();
            let setup = cx.new(|cx| AccountSetup::first_run(mail, window, cx));
            self._subscriptions.push(cx.observe(&setup, |this, _, cx| {
                this.sync_art(cx);
                cx.notify();
            }));
            self._subscriptions.push(cx.subscribe_in(
                &setup,
                window,
                |this, _, event: &SetupEvent, window, cx| {
                    if *event == SetupEvent::Added {
                        this.added(window, cx);
                    }
                },
            ));
            self.setup = Some(setup);
        }
        self.enter(Stage::Account, window, cx);
    }

    /// The account is in: on to sealing letters, for its address, or to what Homebase set up.
    fn added(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.owner = self
            .mail
            .read(cx)
            .accounts()
            .last()
            .map(|state| state.account.identities.default_identity().address());
        self.keep_own_key(cx);
        self.enter(Stage::Seal, window, cx);
    }

    /// Readies the usable key the store already has for the account's address, as an account
    /// removed leaves its key: mail goes out with that one, whatever is made after it.
    fn keep_own_key(&mut self, cx: &mut Context<Self>) -> bool {
        let email = self.owner_email();
        let keys = self
            .mail
            .update(cx, |mail, _| mail.public_keys())
            .inspect_err(|error| log::warn!("the secret keys can't be read: {error}"))
            .unwrap_or_default();
        let Some(key) = own_encryption_key(&keys, &email, SystemTime::now()) else {
            return false;
        };
        self.seal.ready = Some(ReadyKey {
            fingerprint: key.fingerprint().0,
            for_owner: true,
            already_kept: true,
        });
        true
    }

    fn enter(&mut self, stage: Stage, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = stage;
        self.seal.choosing = None;
        if stage == Stage::Sync && self.first_sync.is_none() {
            self.open_first_sync(window, cx);
        }
        self.focus_handle(cx).focus(window, cx);
        self.sync_art(cx);
        cx.notify();
    }

    fn open_first_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.mail.read(cx).accounts().last().map(|state| state.account.id) else {
            return;
        };
        let mail = self.mail.clone();
        let first_sync = cx.new(|cx| FirstSync::new(mail, account, window, cx));
        self._subscriptions
            .push(cx.subscribe(&first_sync, |this, _, _: &FirstSyncEvent, cx| {
                this.mail.update(cx, Mail::give_memory_back_soon);
                cx.emit(OnboardingEvent::Done);
            }));
        self.first_sync = Some(first_sync);
    }

    /// Back from the step shown: the sign-in to the address, the address to the welcome, and the
    /// first sync to the seal step. The account added can't be taken back from the seal step.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step(cx) {
            Step::SignIn => {
                if let Some(setup) = &self.setup {
                    setup.update(cx, |setup, cx| setup.back_to_address(window, cx));
                }
            }
            Step::Address => {
                if let Some(setup) = &self.setup {
                    setup.update(cx, |setup, _| setup.stop_advancing());
                }
                self.enter(Stage::Welcome, window, cx);
            }
            Step::Sync => self.enter(Stage::Seal, window, cx),
            Step::Welcome | Step::Seal => {}
        }
    }

    fn can_go_back(&self, cx: &App) -> bool {
        match self.step(cx) {
            Step::Address | Step::Sync => true,
            Step::SignIn => self.setup.as_ref().is_some_and(|setup| {
                let setup = setup.read(cx);
                !setup.checking() || setup.signing_in()
            }),
            Step::Welcome | Step::Seal => false,
        }
    }

    /// Decodes the step's print in the theme's light, unless it is on screen or on its way.
    fn sync_art(&mut self, cx: &mut Context<Self>) {
        let plate = Plate {
            print: self.step(cx).print(),
            night: cx.theme().mode.is_dark(),
        };
        if self
            .art
            .shown
            .as_ref()
            .is_some_and(|picture| picture.plate == plate)
        {
            self.art.loading = None;
            return;
        }
        if self
            .art
            .loading
            .as_ref()
            .is_some_and(|(loading, _)| *loading == plate)
        {
            return;
        }
        let decoding = cx.background_spawn(async move { decode(plate.print.jpeg(plate.night)) });
        let task = cx.spawn(async move |this, cx| {
            let image = decoding.await;
            this.update(cx, |this, cx| this.show_art(plate, image, cx)).ok();
        });
        self.art.loading = Some((plate, task));
    }

    fn show_art(&mut self, plate: Plate, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        self.art.loading = None;
        let Some(image) = image else {
            log::warn!("the onboarding print {plate:?} doesn't decode");
            return;
        };
        if let Some(leaving) = self.art.leaving.take() {
            cx.drop_image(leaving.image, None);
        }
        self.art.leaving = self.art.shown.replace(Picture { plate, image });
        self.art.fades += 1;
        let fades = self.art.fades;
        let fade = theme::art_fade();
        self.art.fading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(fade).await;
            this.update(cx, |this, cx| {
                if this.art.fades == fades {
                    this.art.fading = None;
                    if let Some(leaving) = this.art.leaving.take() {
                        cx.drop_image(leaving.image, None);
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Chooses what to do about a key, giving up a file being chosen for another choice. An import
    /// that runs is waited for.
    fn pick(&mut self, choice: SealChoice, cx: &mut Context<Self>) {
        if self.importing() {
            return;
        }
        if choice != self.seal.choice {
            self.seal.choosing = None;
            self.seal.import = None;
        }
        self.seal.choice = choice;
        self.seal.error = None;
        cx.notify();
    }

    fn on_choices_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "up" => self.pick(self.seal.choice.moved(-1), cx),
            "down" => self.pick(self.seal.choice.moved(1), cx),
            "enter" => self.seal_go(window, cx),
            "space" => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The seal step's primary button: as the choice says, or Continue once a key is ready.
    fn seal_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.seal.ready.is_some() || self.homebase_added(cx).is_some() {
            return self.enter(Stage::Sync, window, cx);
        }
        if self.seal.import.is_some() {
            return self.import_key(window, cx);
        }
        if self.seal.choice != SealChoice::Skip && self.keep_own_key(cx) {
            self.button.focus(window, cx);
            return cx.notify();
        }
        match self.seal.choice {
            SealChoice::Create => self.create_key(window, cx),
            SealChoice::Import => self.choose_key_file(window, cx),
            SealChoice::Skip => self.enter(Stage::Sync, window, cx),
        }
    }

    fn create_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.clone() else {
            return;
        };
        match self.mail.update(cx, |mail, _| mail.generate_key(&owner)) {
            Ok(key) => self.key_ready(&key, window, cx),
            Err(error) => {
                self.seal.error = Some(error.into());
                cx.notify();
            }
        }
    }

    fn key_ready(&mut self, key: &PublicKey, window: &mut Window, cx: &mut Context<Self>) {
        self.seal.ready = Some(ReadyKey {
            fingerprint: key.fingerprint().0,
            for_owner: key.encrypts_for(&self.owner_email(), SystemTime::now()),
            already_kept: false,
        });
        self.seal.import = None;
        self.seal.error = None;
        self.button.focus(window, cx);
        cx.notify();
    }

    fn choose_key_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        self.seal.choosing = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked
                .await
                .map(|picked| picked.map(|paths| paths?.into_iter().next()))
            else {
                return;
            };
            let read = cx
                .background_spawn(async move { std::fs::read_to_string(&path) })
                .await;
            this.update_in(cx, |this, window, cx| this.key_file_read(read, window, cx))
                .ok();
        }));
    }

    fn key_file_read(&mut self, read: std::io::Result<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Stage::Seal || self.seal.choice != SealChoice::Import || self.seal.ready.is_some() {
            return;
        }
        match read {
            Ok(armored) if holds_secret_key(&armored) => {
                let passphrase = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("Empty if it has none")
                });
                passphrase.update(cx, |passphrase, cx| passphrase.focus(window, cx));
                self._subscriptions.push(cx.subscribe_in(
                    &passphrase,
                    window,
                    |this, _, event: &gpui_kit::component::input::InputEvent, window, cx| {
                        if let gpui_kit::component::input::InputEvent::PressEnter { .. } = event {
                            this.import_key(window, cx);
                        }
                    },
                ));
                self.seal.import = Some(KeyImport {
                    armored,
                    passphrase,
                    importing: None,
                });
                self.seal.error = None;
            }
            Ok(_) => {
                self.seal.error = Some(
                    "That file holds no secret key. Choose the .asc file you exported your secret key to."
                        .into(),
                );
            }
            Err(error) => self.seal.error = Some(format!("Couldn't read the file: {error}.").into()),
        }
        cx.notify();
    }

    fn import_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(import) = self
            .seal
            .import
            .as_mut()
            .filter(|import| import.importing.is_none())
        else {
            return;
        };
        let passphrase = import.passphrase.read(cx).value().to_string();
        let importing = self
            .mail
            .read(cx)
            .import_secret_key(import.armored.clone(), passphrase, cx);
        import.importing = Some(cx.spawn_in(window, async move |this, cx| {
            let imported = importing.await;
            this.update_in(cx, |this, window, cx| this.key_imported(imported, window, cx))
                .ok();
        }));
        self.seal.error = None;
        cx.notify();
    }

    /// The address of the account just added.
    fn owner_email(&self) -> String {
        self.owner.as_ref().map_or_default(|owner| owner.email.clone())
    }

    fn key_imported(
        &mut self,
        imported: Result<PublicKey, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match imported {
            Ok(key) if usable(&key, PublicKey::encrypts_for) => self.key_ready(&key, window, cx),
            Ok(key) => {
                self.seal.import = None;
                self.pick(SealChoice::Create, cx);
                self.seal.error = Some(if usable(&key, PublicKey::signs_for) {
                    "That key can sign your mail but can't encrypt, so replies can't come back sealed. Merle \
                     keeps it. Create a new key, or import another."
                        .into()
                } else {
                    "That key can't be used for new mail: it has expired, was revoked or can't sign or \
                     encrypt. Merle keeps it to open your old mail. Create a new key, or import another."
                        .into()
                });
                self.seal.choices.focus(window, cx);
            }
            Err(error) => {
                self.seal.error = Some(error.into());
                if let Some(import) = &mut self.seal.import {
                    import.importing = None;
                }
                cx.notify();
            }
        }
    }
}

/// `bytes`, a JPEG, decoded as GPUI draws it.
fn decode(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    Some(crate::attachments::render_image(image.into_rgba8()))
}

/// Where an image of `image` pixels draws to cover `container`, cropped around `anchor`: 0 is the
/// left or top edge, 1 the right or bottom.
fn cover(container: Size<Pixels>, image: Size<f32>, anchor: (f32, f32)) -> Bounds<Pixels> {
    let (width, height) = (f32::from(container.width), f32::from(container.height));
    let scale = (width / image.width.max(1.)).max(height / image.height.max(1.));
    let (drawn_width, drawn_height) = (image.width * scale, image.height * scale);
    Bounds {
        origin: point(
            px((width - drawn_width) * anchor.0),
            px((height - drawn_height) * anchor.1),
        ),
        size: Size {
            width: px(drawn_width),
            height: px(drawn_height),
        },
    }
}

fn image_size(image: &RenderImage) -> Size<f32> {
    let size = image.size(0);
    #[allow(clippy::cast_precision_loss)] // guard: a print is a few thousand pixels across
    Size {
        width: size.width.0 as f32,
        height: size.height.0 as f32,
    }
}

/// Whether the window is wide enough for the art panel beside a step.
fn has_room_for_art(window: &Window) -> bool {
    window.viewport_size().width >= theme::step_art_below().to_pixels(window.rem_size())
}

/// "this Mac" on macOS, "this computer" elsewhere.
fn this_computer() -> &'static str {
    if cfg!(target_os = "macos") {
        "this Mac"
    } else {
        "this computer"
    }
}

impl Onboarding {
    fn render_welcome(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (left, top) = theme::welcome_inset();
        let (side, radius) = theme::welcome_mark_size();
        let viewport = window.viewport_size();
        let ink = theme::welcome_art_opacity(window.rem_size());
        let return_key = if cfg!(target_os = "macos") {
            "Return"
        } else {
            "Enter"
        };
        div()
            .id("welcome")
            .test_support()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.sidebar)
            .text_color(theme.foreground)
            .children(self.art.shown.as_ref().map(|picture| {
                let bounds = cover(
                    viewport,
                    image_size(&picture.image),
                    theme::welcome_art_anchor(!has_room_for_art(window)),
                );
                img(picture.image.clone())
                    .id("welcome-art")
                    .absolute()
                    .left(bounds.origin.x)
                    .top(bounds.origin.y)
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .object_fit(ObjectFit::Fill)
                    .with_animation(
                        ("welcome-art", self.art.fades),
                        Animation::new(theme::art_fade()).with_easing(ease_out_quint()),
                        move |art, shown| art.opacity(shown * ink),
                    )
            }))
            .child(
                v_flex()
                    .absolute()
                    .left(left)
                    .top(top)
                    .right(left)
                    .max_w(theme::welcome_text_width())
                    .child(
                        h_flex()
                            .gap(space.md)
                            .child(mark(side, radius, cx).id("welcome-mark").test_support())
                            .child(
                                div()
                                    .id("welcome-wordmark")
                                    .aria_label("merle")
                                    .child(wordmark(theme::welcome_wordmark_height(), cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("welcome-title")
                            .test_support()
                            .mt(space.xxl)
                            .text_role(TextRole::Display)
                            .child(div().child("Open code."))
                            .child(div().child("Sealed letters.")),
                    )
                    .child(
                        div()
                            .id("welcome-note")
                            .test_support()
                            .mt(space.lg)
                            .text_role(TextRole::Lead)
                            .child(format!(
                                "All your mail in one fast inbox, encrypted on {}. Agents read it only where \
                                 you let them.",
                                this_computer()
                            )),
                    )
                    .child(
                        h_flex()
                            .mt(space.xxl)
                            .gap(space.lg)
                            .child(
                                step_button("welcome-get-started", "Get started")
                                    .track_focus(&self.welcome)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.get_started(window, cx)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap(space.sm)
                                    .text_role(TextRole::Chrome)
                                    .text_color(theme.muted_foreground)
                                    .child("or press")
                                    .child(Kbd::label(return_key)),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The progress: four 28×4 segments, `cta` up to the step shown.
    fn progress(step: Step, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let segment = theme::step_segment_size();
        let label = format!("Step {} of {STEPS}", step.number());
        h_flex()
            .id("onboarding-progress")
            .test_support()
            .role(Role::ProgressIndicator)
            .aria_label(label)
            .gap(theme.spacing_tokens().xs)
            .children((1..=STEPS).map(|number| {
                div()
                    .w(segment.width)
                    .h(segment.height)
                    .rounded_full()
                    .bg(if number <= step.number() {
                        theme.primary
                    } else {
                        theme.border
                    })
            }))
    }

    fn render_seal(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let email = self.owner_email();
        if let Some(added) = self.homebase_added(cx) {
            return v_flex()
                .id("homebase-ready")
                .test_support()
                .gap(space.xl)
                .child(step_heading(text!("homebase.added_title"), None, cx))
                .child(
                    v_flex()
                        .gap(space.sm)
                        .child(
                            address_lines(&email)
                                .text_role(TextRole::List)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(summary(&added, cx)),
                )
                .child(
                    step_button("homebase-done", "Continue")
                        .track_focus(&self.button)
                        .on_click(cx.listener(|this, _, window, cx| this.seal_go(window, cx))),
                )
                .into_any_element();
        }
        let error = self.seal.error.clone().map(|error| {
            div()
                .id("seal-error")
                .test_support()
                .text_role(TextRole::Chrome)
                .text_color(theme.danger)
                .child(error)
        });
        if let Some(ready) = &self.seal.ready {
            let kept = ready.already_kept.then(|| {
                SharedString::from(format!(
                    "Merle already had one for {email}, so mail from it uses that key."
                ))
            });
            let sent = match ready.for_owner {
                true => "Mail you send now carries your public key, so replies can come back sealed.".into(),
                false => format!(
                    "This key isn't for {email}, so mail from there won't carry it. Settings \u{203a} \
                     Encryption can make one that is."
                ),
            };
            return v_flex()
                .id("seal-ready")
                .test_support()
                .gap(space.xl)
                .child(step_heading("Your key is ready", kept, cx))
                .child(
                    v_flex()
                        .id("seal-fingerprint")
                        .test_support()
                        .aria_label(ready.fingerprint.clone())
                        .p(space.lg)
                        .rounded(theme.radius_lg)
                        .bg(theme.muted)
                        .child(fingerprint(&ready.fingerprint, cx)),
                )
                .child(
                    v_flex()
                        .gap(space.sm)
                        .child(
                            div()
                                .id("seal-ready-note")
                                .test_support()
                                .aria_label(sent.clone())
                                .child(muted_line(sent, cx)),
                        )
                        .child(muted_line("Back it up any time from Settings › Encryption.", cx)),
                )
                .child(
                    step_button("seal-continue", "Continue")
                        .track_focus(&self.button)
                        .on_click(cx.listener(|this, _, window, cx| this.seal_go(window, cx))),
                )
                .into_any_element();
        }
        let importing = self.importing();
        let cards = [
            (
                SealChoice::Create,
                "Create a key for me",
                SharedString::from(format!("Recommended. Ready in a second, for {email}.")),
            ),
            (
                SealChoice::Import,
                "Use a key I already have",
                "Import an .asc file.".into(),
            ),
            (
                SealChoice::Skip,
                "Not now",
                "Mail stays readable as usual. Settings › Encryption has this later.".into(),
            ),
        ];
        let keyboard_focus = self.seal.choices.is_focused(window) && window.last_input_was_keyboard();
        let label = match &self.seal.import {
            Some(_) => "Import key",
            None => self.seal.choice.button_label(),
        };
        v_flex()
            .id("seal")
            .test_support()
            .gap(space.xl)
            .child(step_heading(
                "Seal your letters",
                Some(
                    format!(
                        "With an OpenPGP key, people can send you mail only you can read, and your mail \
                         carries a signature they can check. Its secret half never leaves {}.",
                        this_computer()
                    )
                    .into(),
                ),
                cx,
            ))
            .child(
                v_flex()
                    .id("seal-choices")
                    .role(Role::RadioGroup)
                    .aria_label("Seal your letters")
                    .track_focus(&self.seal.choices)
                    .on_key_down(cx.listener(Self::on_choices_key))
                    .gap(space.sm)
                    .children(cards.into_iter().map(|(choice, title, description)| {
                        let chosen = choice == self.seal.choice;
                        v_flex()
                            .id(choice.id())
                            .test_support()
                            .role(Role::RadioButton)
                            .aria_label(title)
                            .aria_toggled(if chosen { Toggled::True } else { Toggled::False })
                            .gap(space.xxs)
                            .p(space.lg)
                            .rounded(theme.radius_lg)
                            .border_1()
                            .cursor_pointer()
                            .map(|card| match chosen {
                                true => card.bg(theme::selected_fill(theme)).border_color(theme.primary),
                                false => card
                                    .bg(theme.muted)
                                    .border_color(theme.muted)
                                    .hover(|card| card.bg(theme.accent)),
                            })
                            .when(chosen && keyboard_focus, |card| card.focus_ring_style(window, cx))
                            .child(div().text_role(TextRole::Label).child(title))
                            .child(muted_line(description, cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick(choice, cx);
                                this.seal.choices.focus(window, cx);
                            }))
                    })),
            )
            .when_some(self.seal.import.as_ref(), |seal, import| {
                seal.child(
                    v_form().child(
                        field().label("Passphrase").child(
                            div()
                                .id("seal-passphrase")
                                .test_support()
                                .child(gpui_kit::Styled::h(
                                    Input::new(&import.passphrase)
                                        .large()
                                        .mask_toggle()
                                        .disabled(importing),
                                    theme::onboarding_input_height(),
                                )),
                        ),
                    ),
                )
            })
            .children(error)
            .child(
                step_button("seal-go", label)
                    .track_focus(&self.button)
                    .loading(importing)
                    .disabled(importing)
                    .on_click(cx.listener(|this, _, window, cx| this.seal_go(window, cx))),
            )
            .into_any_element()
    }

    /// The art panel: the step's print covering a 16 px-radius panel inset 8 px, cross-fading
    /// from the one before.
    fn art_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let radius = theme::sheet_radius();
        let in_panel = |picture: &&Picture| picture.plate.print != Print::PontAuChange;
        let picture = |picture: &Picture| {
            img(picture.image.clone())
                .absolute()
                .inset_0()
                .size_full()
                .rounded(radius)
                .object_fit(ObjectFit::Cover)
        };
        div()
            .id("onboarding-art")
            .test_support()
            .relative()
            .flex_1()
            .h_full()
            .p(theme.spacing_tokens().sm)
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(radius)
                    .bg(theme.muted)
                    .children(self.art.leaving.as_ref().filter(in_panel).map(picture))
                    .children(self.art.shown.as_ref().filter(in_panel).map(|shown| {
                        picture(shown).with_animation(
                            ("onboarding-art", self.art.fades),
                            Animation::new(theme::art_fade()).with_easing(ease_out_quint()),
                            gpui_kit::Styled::opacity,
                        )
                    })),
            )
    }

    fn render_step(&self, step: Step, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (top, left, right) = theme::step_column_padding();
        let with_art = has_room_for_art(window);
        let content = match step {
            Step::Address | Step::SignIn => self.setup.as_ref().map_or_else(
                || div().into_any_element(),
                |setup| setup.clone().into_any_element(),
            ),
            Step::Seal => self.render_seal(window, cx),
            Step::Sync => self.first_sync.as_ref().map_or_else(
                || div().into_any_element(),
                |sync| sync.clone().into_any_element(),
            ),
            Step::Welcome => div().into_any_element(),
        };
        let (rise, duration) = theme::step_rise();
        let content_key = (step.number() * 2) + usize::from(self.seal.ready.is_some());
        h_flex()
            .id("onboarding")
            .test_support()
            .size_full()
            .bg(theme.sidebar)
            .text_color(theme.foreground)
            .child(
                v_flex()
                    .h_full()
                    .flex_none()
                    .map(|column| match with_art {
                        true => column.w(theme::step_column_width()),
                        false => column.w_full(),
                    })
                    .pt(top)
                    .child(
                        h_flex()
                            .ml(left)
                            .mr(right)
                            .max_w(theme::step_content_width())
                            .justify_between()
                            .child(
                                Button::new("onboarding-back")
                                    .ghost()
                                    .ml(-space.md)
                                    .icon(IconName::ChevronLeft)
                                    .label("Back")
                                    .when(!self.can_go_back(cx), |back| back.invisible().disabled(true))
                                    .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                            )
                            .child(Self::progress(step, cx)),
                    )
                    .child(
                        div()
                            .id("onboarding-scroll")
                            .test_support()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scroll()
                            .child(
                                v_flex()
                                    .min_h_full()
                                    .justify_center()
                                    .pl(left)
                                    .pr(right)
                                    .py(space.xxl)
                                    .child(
                                        div()
                                            .relative()
                                            .w_full()
                                            .max_w(theme::step_content_width())
                                            .child(content)
                                            .with_animation(
                                                ("onboarding-step", content_key),
                                                Animation::new(duration).with_easing(ease_out_quint()),
                                                move |content, delta| {
                                                    content.opacity(delta).top(rise * (1. - delta))
                                                },
                                            ),
                                    ),
                            ),
                    ),
            )
            .when(with_art, |shell| shell.child(self.art_panel(cx)))
            .into_any_element()
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.step(cx) {
            Step::Welcome => self.render_welcome(window, cx),
            step => self.render_step(step, window, cx),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstSyncEvent {
    Continue,
}

/// "Getting your mail": the new account's first sync at its true ratio, with Appearance and
/// Density applied and saved as they are picked. Open inbox is there from the start, since the
/// newest mail is fetched first.
pub struct FirstSync {
    mail: Entity<Mail>,
    account: AccountId,
    button: FocusHandle,
    _observing: Subscription,
}

impl EventEmitter<FirstSyncEvent> for FirstSync {}

impl Focusable for FirstSync {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.button.clone()
    }
}

impl FirstSync {
    /// Follows `account`'s sync, with Open inbox focused so Return goes on.
    pub fn new(mail: Entity<Mail>, account: AccountId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let button = cx.focus_handle().tab_stop(true);
        button.focus(window, cx);
        let observing = cx.observe(&mail, |_, _, cx| cx.notify());
        Self {
            mail,
            account,
            button,
            _observing: observing,
        }
    }

    /// The bar and the line under it, from the account's last progress report.
    fn progress(&self, cx: &App) -> (Option<FetchBar>, String) {
        let mail = self.mail.read(cx);
        let Some(state) = mail
            .accounts()
            .iter()
            .find(|state| state.account.id == self.account)
        else {
            return (None, String::new());
        };
        first_sync(state, SyncProgress::first_line, "Up to date")
    }

    fn save(&self, change: impl FnOnce(&mut engine::Settings), cx: &mut Context<Self>) {
        if let Err(error) = self.mail.update(cx, |mail, cx| mail.change_settings(change, cx)) {
            log::warn!("can't save the settings: {error}");
        }
    }

    fn swatch(&self, appearance: Appearance, label: &'static str, cx: &Context<Self>) -> Button {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let settings = self.mail.read(cx).settings();
        let chosen = settings.appearance == appearance;
        let sets = theme::swatches(appearance, settings.accent);
        let last = sets.len().saturating_sub(1);
        let radius = theme.radius_lg;
        // The halves are rounded themselves and the edge drawn over them, since clipping keeps
        // square corners.
        let preview = h_flex()
            .relative()
            .w_full()
            .h(theme::swatch_height())
            .children(sets.into_iter().enumerate().map(|(index, set): (usize, Swatch)| {
                h_flex()
                    .flex_1()
                    .h_full()
                    .items_start()
                    .gap(space.xs)
                    .p(space.sm)
                    .bg(set.frame)
                    .when(index == 0, |half| half.rounded_l(radius))
                    .when(index == last, |half| half.rounded_r(radius))
                    .child(
                        div()
                            .w(relative(0.3))
                            .h(space.sm)
                            .rounded(theme.radius)
                            .bg(set.cta),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .rounded(theme.radius)
                            .bg(set.sheet)
                            .border_1()
                            .border_color(set.line),
                    )
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .map(|edge| match chosen {
                        true => edge.border_2().border_color(theme.primary),
                        false => edge.border_1().border_color(theme.border),
                    }),
            );
        Button::new(format!("first-sync-appearance-{}", appearance.key()))
            .ghost()
            .selected(chosen)
            .accessibility_label(label)
            .flex_1()
            .h_auto()
            .p_0()
            .bg(theme.sidebar)
            .child(
                v_flex().w_full().gap(space.sm).child(preview).child(
                    div()
                        .w_full()
                        .text_center()
                        .text_role(TextRole::List)
                        .text_color(if chosen {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(label),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.save(|settings| settings.appearance = appearance, cx);
            }))
    }
}

impl Render for FirstSync {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (bar, line) = self.progress(cx);
        let density = self.mail.read(cx).settings().density;
        let section = |title: &'static str| {
            v_flex()
                .gap(space.sm)
                .child(div().text_role(TextRole::Label).child(title))
        };
        let densities = [
            (Density::Comfortable, "Comfortable"),
            (Density::Compact, "Compact"),
        ];
        v_flex()
            .id("first-sync")
            .test_support()
            .w_full()
            .gap(space.xl)
            .child(step_heading("Getting your mail", None, cx))
            .child(
                v_flex()
                    .gap(space.sm)
                    .child(div().h(theme::first_sync_bar_height()).children(bar.map(|bar| {
                        bar.progress("first-sync-bar", "Getting your mail")
                            .with_size(theme::first_sync_bar_height())
                    })))
                    .child(
                        div()
                            .id("first-sync-line")
                            .test_support()
                            .aria_label(line.clone())
                            .text_role(TextRole::Chrome)
                            .tabular_figures()
                            .text_color(theme.muted_foreground)
                            .child(line),
                    ),
            )
            .child(
                section("Appearance").child(
                    h_flex()
                        .gap(space.sm)
                        .child(self.swatch(Appearance::Light, "Light", cx))
                        .child(self.swatch(Appearance::Dark, "Dark", cx))
                        .child(self.swatch(Appearance::System, "System", cx)),
                ),
            )
            .child(
                section("Density").child(
                    ButtonGroup::new("first-sync-density")
                        .outline()
                        .w_full()
                        .children(densities.map(|(value, label)| {
                            segment(
                                format!("first-sync-density-{}", value.key()),
                                label.into(),
                                value == density,
                                cx,
                            )
                            .large()
                            .flex_1()
                            .h(theme::form_control_height())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save(|settings| settings.density = value, cx);
                            }))
                        })),
                ),
            )
            .children(
                self.mail
                    .read(cx)
                    .accounts()
                    .iter()
                    .find(|state| state.account.id == self.account)
                    .and_then(|state| {
                        let open = cx.listener(|this, _, window, cx| {
                            photo_dialog::open(this.mail.clone(), this.account, &this.button, window, cx);
                        });
                        photo_offer(state, "first-sync-add-photo", open, cx)
                    }),
            )
            .child(
                h_flex().child(
                    step_button("first-sync-continue", "Open inbox")
                        .track_focus(&self.button)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(FirstSyncEvent::Continue))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use engine::SyncEvent;
    use engine::autoconfig::{ISPDB, Net};
    use engine::oauth::Client;
    use engine::testing::{FakeServer, TokenEndpoint, test_client};
    use gpui_kit::component::ThemeMode;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};

    use super::*;
    use crate::fake_homebase::{FRODO, FakeHomebase};
    use crate::mail::Status;
    use crate::memory::{QUIET, given_back};

    /// The provider database knows gmail.com and nothing else; example.net's mail goes to Google.
    struct GmailNet;

    impl Net for GmailNet {
        fn get(&self, url: &str) -> Option<String> {
            (url == format!("{ISPDB}gmail.com")).then(|| {
                "<clientConfig version=\"1.1\"><emailProvider id=\"googlemail.com\"><incomingServer \
                 type=\"imap\"><hostname>imap.gmail.com</hostname><port>993</port><socketType>SSL\
                 </socketType><username>%EMAILADDRESS%</username></incomingServer>\
                 </emailProvider></clientConfig>"
                    .to_owned()
            })
        }

        fn mx(&self, domain: &str) -> Option<String> {
            (domain == "example.net").then(|| "aspmx.l.gmail.com".to_owned())
        }
    }

    struct Opened {
        _directory: tempfile::TempDir,
        mail: Entity<Mail>,
        window: AnyWindowHandle,
        view: Entity<Onboarding>,
        /// Where the new account's sync connects: a server that never answers.
        _silent: std::net::TcpListener,
        port: u16,
    }

    /// The onboarding of a profile without accounts, whose IMAP server takes ada's "secret", in a
    /// build whose OAuth client for every provider is `oauth`.
    async fn open(cx: &mut TestAppContext, oauth: Option<Client>) -> Opened {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let mut profile = crate::Profile::scratch(directory.path());
        profile.autoconfig = Arc::new(GmailNet);
        profile.homebase = Arc::new(FakeHomebase::new("ada@gmail.com", "secret"));
        profile.oauth = Arc::new(move |_| oauth.clone());
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        mail.update(cx, |mail, _| {
            mail.fake_imap = Some(FakeServer::new("ada", "secret"));
        });
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| Onboarding::new(shared, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the onboarding window");
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let opened = Opened {
            _directory: directory,
            mail,
            window,
            view,
            _silent: silent,
            port,
        };
        opened.settle(cx);
        opened
    }

    impl Opened {
        fn step(&self, cx: &mut TestAppContext) -> Step {
            cx.update(|cx| self.view.read(cx).step(cx))
        }

        /// Waits until nothing is looked up, checked, imported or decoded.
        fn settle(&self, cx: &mut TestAppContext) {
            for _ in 0..1000 {
                cx.run_until_parked();
                if cx.update(|cx| self.view.read(cx).settled(cx)) {
                    return;
                }
                cx.executor().advance_clock(Duration::from_millis(50));
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("the onboarding never settled");
        }

        fn with_window<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .unwrap()
        }

        fn press(&self, cx: &mut TestAppContext, key: &str) {
            self.with_window(cx, |window, cx| window.press(key, cx));
            self.settle(cx);
        }

        fn click(&self, cx: &mut TestAppContext, id: &'static str) {
            self.with_window(cx, |window, cx| window.click(id, cx));
            self.settle(cx);
        }

        fn type_in(&self, cx: &mut TestAppContext, id: &'static str, text: &str) {
            self.with_window(cx, |window, cx| {
                window.click(id, cx);
                window.press("ctrl-a", cx);
                window.input(text, cx);
            });
        }

        fn label(&self, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
            self.with_window(cx, |window, _| window.try_find(id)?.label().map(str::to_owned))
        }

        fn shows(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
            self.with_window(cx, |window, _| window.try_find(id).is_some())
        }

        /// Return on the welcome, then `email` and Continue.
        fn enter_address(&self, cx: &mut TestAppContext, email: &str) {
            self.press(cx, "enter");
            self.with_window(cx, |window, cx| window.input(email, cx));
            self.press(cx, "enter");
        }

        /// Through the address and the sign-in, with the servers typed in since nothing is found
        /// for example.org, to the seal step.
        fn sign_in(&self, cx: &mut TestAppContext) {
            self.enter_address(cx, "ada@example.org");
            self.type_in(cx, "setup-host", "127.0.0.1");
            self.type_in(cx, "setup-port", &self.port.to_string());
            self.type_in(cx, "setup-username", "ada");
            self.type_in(cx, "setup-password", "secret");
            self.click(cx, "add-account");
        }
    }

    #[gpui_kit::test]
    async fn the_first_launch_adds_a_homebase_account_too(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        opened.mail.update(cx, |mail, _| {
            mail.fake_imap = Some(FakeServer::new("ada@gmail.com", "secret"));
        });
        opened.press(cx, "enter");
        opened.click(cx, "setup-homebase");
        let asked = (opened.step(cx), opened.shows(cx, "setup-identity"));
        opened.click(cx, "onboarding-back");
        let back = opened.step(cx);
        opened.click(cx, "setup-homebase");
        opened.with_window(cx, |window, cx| window.input(FRODO, cx));
        opened.press(cx, "enter");
        let ready = (opened.step(cx), opened.shows(cx, "homebase-ready"));
        opened.press(cx, "enter");
        assert_eq!(
            (asked, back, ready, opened.step(cx)),
            (
                (Step::SignIn, true),
                Step::Address,
                (Step::Seal, true),
                Step::Sync
            )
        );
    }

    /// Ada's secret keys that expired long ago and that she revoked.
    fn unusable_keys() -> [mail_pgp::testing::TestKey; 2] {
        let key = || mail_pgp::testing::TestKey::new(&["ada@example.org"]);
        [key().certify(1, Some(10)), key().revoke(1)]
    }

    #[gpui_kit::test]
    async fn an_address_without_settings_signs_in_with_the_servers_open_and_back_retraces(
        cx: &mut TestAppContext,
    ) {
        let opened = open(cx, None).await;
        opened.enter_address(cx, "ada");
        assert_eq!(
            (opened.step(cx), opened.shows(cx, "setup-error-email")),
            (Step::Address, true),
            "an address without an at sign"
        );
        opened.type_in(cx, "setup-email", "ada@example.org");
        opened.press(cx, "enter");
        let sign_in = (
            opened.step(cx),
            opened.label(cx, "add-account"),
            ["setup-lookup", "setup-host", "setup-smtp-host", "setup-password"]
                .map(|id| opened.shows(cx, id)),
        );
        opened.click(cx, "onboarding-back");
        let address = opened.step(cx);
        opened.click(cx, "onboarding-back");
        let welcome = opened.step(cx);
        assert_eq!(
            (sign_in, address, welcome),
            (
                (Step::SignIn, Some("Sign in".to_owned()), [true; 4]),
                Step::Address,
                Step::Welcome
            )
        );
    }

    #[gpui_kit::test]
    async fn a_gmail_address_signs_in_with_googles_own_button(cx: &mut TestAppContext) {
        let endpoint = TokenEndpoint::start(Vec::new());
        let opened = open(cx, Some(test_client(&endpoint))).await;
        opened.enter_address(cx, "ada@gmail.com");
        assert_eq!(
            (
                opened.step(cx),
                opened.label(cx, "add-account"),
                opened.shows(cx, "provider-logo"),
                opened.shows(cx, "setup-password")
            ),
            (Step::SignIn, Some("Sign in with Google".to_owned()), true, false)
        );
    }

    #[gpui_kit::test]
    async fn a_google_server_guessed_from_dns_is_trusted_before_its_button_opens_the_browser(
        cx: &mut TestAppContext,
    ) {
        let endpoint = TokenEndpoint::start(Vec::new());
        let opened = open(cx, Some(test_client(&endpoint))).await;
        opened.enter_address(cx, "ada@example.net");
        let shown =
            ["setup-found", "setup-untrusted", "setup-servers-checked"].map(|id| opened.shows(cx, id));
        let label = opened.label(cx, "add-account");
        opened.click(cx, "add-account");
        let refused = (
            opened.shows(cx, "setup-error-trust"),
            cx.update(|cx| opened.view.read(cx).setup.as_ref().unwrap().read(cx).signing_in()),
        );
        assert_eq!(
            (label, shown, refused),
            (Some("Sign in with Google".to_owned()), [true; 3], (true, false))
        );
    }

    #[gpui_kit::test]
    async fn signing_in_seals_letters_then_gets_the_mail_and_back_returns_to_the_seal(
        cx: &mut TestAppContext,
    ) {
        let opened = open(cx, None).await;
        opened.sign_in(cx);
        let seal = (opened.step(cx), opened.label(cx, "seal-go"));
        let labels = ["up", "down", "down", "down"].map(|key| {
            opened.press(cx, key);
            opened.label(cx, "seal-go")
        });
        opened.press(cx, "enter");
        let sync = opened.step(cx);
        opened.click(cx, "onboarding-back");
        let back = opened.step(cx);
        opened.click(cx, "seal-go");
        let (done, events) = async_channel::unbounded();
        cx.update(|cx| {
            cx.subscribe(&opened.view, move |_, event: &OnboardingEvent, _| {
                done.try_send(*event).ok();
            })
            .detach();
        });
        let kept = given_back();
        opened.press(cx, "enter");
        assert_eq!(
            (seal, labels, sync, back, opened.step(cx), events.try_recv()),
            (
                (Step::Seal, Some("Create my key".to_owned())),
                [
                    Some("Create my key".to_owned()),
                    Some("Choose key file…".to_owned()),
                    Some("Skip for now".to_owned()),
                    Some("Skip for now".to_owned())
                ],
                Step::Sync,
                Step::Seal,
                Step::Sync,
                Ok(OnboardingEvent::Done)
            )
        );
        cx.executor().advance_clock(QUIET);
        cx.run_until_parked();
        assert_eq!((kept, given_back()), (0, 1), "memory given back at the end");
    }

    #[gpui_kit::test]
    async fn create_my_key_generates_the_accounts_key_and_shows_its_fingerprint(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        opened.sign_in(cx);
        opened.click(cx, "seal-go");
        let keys = opened.mail.update(cx, |mail, _| mail.public_keys()).unwrap();
        let owned: Vec<String> = keys
            .iter()
            .filter(|key| key.has_email("ada@example.org"))
            .map(|key| key.fingerprint().0)
            .collect();
        let shown = cx.update(|cx| {
            let ready = opened.view.read(cx).seal.ready.as_ref()?;
            Some(ready.fingerprint.clone())
        });
        let label = opened.with_window(cx, |window, _| {
            window.find("seal-fingerprint").label().map(str::to_owned)
        });
        assert_eq!(owned.len(), 1);
        assert_eq!((shown.clone(), label), (owned.first().cloned(), shown));
        assert_eq!(opened.label(cx, "seal-continue"), Some("Continue".to_owned()));
    }

    /// The fingerprint shown as ready, with the note under it.
    fn ready(opened: &Opened, cx: &mut TestAppContext) -> (Option<String>, Option<String>) {
        (
            opened.label(cx, "seal-fingerprint"),
            opened.label(cx, "seal-ready-note"),
        )
    }

    /// Chooses to import a key and `path` as its file.
    fn choose_key_file(opened: &Opened, cx: &mut TestAppContext, path: PathBuf) {
        opened.click(cx, "seal-import");
        opened.click(cx, "seal-go");
        cx.simulate_path_prompt_response(|_| Some(vec![path]));
        opened.settle(cx);
    }

    fn key_fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pgp/tests/fixtures")
            .join(name)
    }

    /// Ada's secret key, made elsewhere and exported under "sesame", with its fingerprint.
    fn exported_key(directory: &Path) -> (PathBuf, String) {
        let profile = crate::Profile::scratch(&directory.join("elsewhere"));
        std::fs::create_dir_all(directory.join("elsewhere")).unwrap();
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let mut keys = crate::openpgp::Keys(&mut store);
        let ada = Address {
            name: None,
            email: "ada@example.org".into(),
        };
        let key = mail_pgp::generate_key(&ada, &mut keys).unwrap().fingerprint();
        let armored = mail_pgp::export_secret_key(&key, "sesame", &keys).unwrap();
        let path = directory.join("ada.asc");
        std::fs::write(&path, armored).unwrap();
        (path, key.0)
    }

    #[gpui_kit::test]
    async fn a_key_file_imports_with_its_passphrase_and_a_wrong_one_asks_again(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        let (path, fingerprint) = exported_key(opened._directory.path());
        opened.sign_in(cx);
        choose_key_file(&opened, cx, path);
        opened.with_window(cx, |window, cx| window.input("wrong", cx));
        opened.click(cx, "seal-go");
        let wrong = (
            opened.shows(cx, "seal-error"),
            opened.shows(cx, "seal-passphrase"),
            opened.shows(cx, "seal-ready"),
        );
        opened.type_in(cx, "seal-passphrase", "sesame");
        opened.with_window(cx, |window, cx| window.click("seal-go", cx));
        let picked_during_the_import = cx.update(|cx| {
            opened.view.update(cx, |view, cx| {
                view.pick(SealChoice::Skip, cx);
                (view.seal.choice, view.seal.import.is_some())
            })
        });
        opened.settle(cx);
        assert_eq!(wrong, (true, true, false));
        assert_eq!(picked_during_the_import, (SealChoice::Import, true));
        assert_eq!(
            ready(&opened, cx),
            (
                Some(fingerprint),
                Some(
                    "Mail you send now carries your public key, so replies can come back sealed.".to_owned()
                )
            )
        );
    }

    #[gpui_kit::test]
    async fn an_imported_key_for_another_address_is_the_one_shown_and_says_so(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        let carol = Address {
            name: None,
            email: "carol@example.org".into(),
        };
        opened
            .mail
            .update(cx, |mail, _| mail.generate_key(&carol))
            .unwrap();
        opened.sign_in(cx);
        choose_key_file(&opened, cx, key_fixture("alice.sec.asc"));
        opened.with_window(cx, |window, cx| window.input("alice-passphrase", cx));
        opened.press(cx, "enter");
        let (fingerprint, note) = ready(&opened, cx);
        assert_eq!(
            fingerprint.as_deref(),
            Some("63499363A41D974A4E82806E551D141741314832")
        );
        assert!(
            note.as_deref()
                .is_some_and(|note| note.starts_with("This key isn't for ada@example.org,")),
            "{note:?}"
        );
    }

    #[gpui_kit::test]
    async fn an_address_that_has_a_key_goes_straight_to_it(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        let ada = Address {
            name: None,
            email: "ada@example.org".into(),
        };
        let kept = opened.mail.update(cx, |mail, _| mail.generate_key(&ada)).unwrap();
        opened.sign_in(cx);
        let shown = (opened.step(cx), ready(&opened, cx).0);
        opened.press(cx, "enter");
        let keys = opened.mail.update(cx, |mail, _| mail.public_keys()).unwrap();
        assert_eq!(
            (shown, opened.step(cx), keys.len()),
            ((Step::Seal, Some(kept.fingerprint().0)), Step::Sync, 1)
        );
    }

    #[gpui_kit::test]
    async fn a_key_file_chosen_after_picking_not_now_is_ignored(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        opened.sign_in(cx);
        opened.click(cx, "seal-import");
        opened.click(cx, "seal-go");
        opened.click(cx, "seal-skip");
        cx.simulate_path_prompt_response(|_| Some(vec![key_fixture("alice.sec.asc")]));
        opened.settle(cx);
        let late = (
            opened.shows(cx, "seal-passphrase"),
            opened.shows(cx, "seal-error"),
            opened.label(cx, "seal-go"),
        );
        opened.click(cx, "seal-go");
        assert_eq!(
            (late, opened.step(cx)),
            ((false, false, Some("Skip for now".to_owned())), Step::Sync)
        );
    }

    #[gpui_kit::test]
    async fn each_step_shows_its_own_print_in_the_themes_light_and_no_more(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        let plate =
            |cx: &mut TestAppContext| cx.update(|cx| Some(opened.view.read(cx).art.shown.as_ref()?.plate));
        let decoded = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let art = &opened.view.read(cx).art;
                usize::from(art.shown.is_some()) + usize::from(art.leaving.is_some())
            })
        };
        cx.update(|cx| crate::theme::show_appearance(Appearance::Light, None, cx));
        opened.settle(cx);
        let welcome = plate(cx);
        cx.update(|cx| crate::theme::show_appearance(Appearance::Dark, None, cx));
        opened.settle(cx);
        let night = (plate(cx), cx.update(|cx| cx.theme().mode));
        opened.press(cx, "enter");
        let address = (plate(cx), decoded(cx));
        assert_eq!(
            (welcome, night, address),
            (
                Some(Plate {
                    print: Print::PontAuChange,
                    night: false
                }),
                (
                    Some(Plate {
                        print: Print::PontAuChange,
                        night: true
                    }),
                    ThemeMode::Dark
                ),
                (
                    Some(Plate {
                        print: Print::PetitPont,
                        night: true
                    }),
                    1
                )
            )
        );
    }

    struct Syncing {
        _directory: tempfile::TempDir,
        mail: Entity<Mail>,
        account: AccountId,
        window: AnyWindowHandle,
        view: Entity<FirstSync>,
    }

    /// The first sync step over a demo account, as if just added.
    async fn open_first_sync(cx: &mut TestAppContext) -> Syncing {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(move |cx| FirstSync::new(shared, account, window, cx))
            })
        });
        let (window, view) = opening.await.expect("open the first sync window");
        Syncing {
            _directory: directory,
            mail,
            account,
            window,
            view,
        }
    }

    impl Syncing {
        /// Reports `event` for the account and answers with the bar's percent and the shown line.
        fn report(&self, cx: &mut TestAppContext, event: SyncEvent) -> (f32, Option<String>) {
            self.mail
                .update(cx, |mail, cx| mail.report_sync(self.account, event, cx));
            let (bar, line) = self.shown(cx);
            let percent = match bar {
                Some(FetchBar::At(percent)) => percent,
                _ => f32::NAN,
            };
            (percent, line)
        }

        fn shown(&self, cx: &mut TestAppContext) -> (Option<FetchBar>, Option<String>) {
            cx.run_until_parked();
            let line = cx
                .update_window(self.window, |_, window, cx| {
                    window.render_frame(cx);
                    window.find("first-sync-line").label().map(str::to_owned)
                })
                .unwrap();
            (cx.update(|cx| self.view.read(cx).progress(cx).0), line)
        }

        fn click(&self, cx: &mut TestAppContext, id: &'static str) {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    fn progress(done: usize, total: usize) -> SyncEvent {
        SyncEvent::Progress {
            mailbox: "INBOX".into(),
            done,
            total,
        }
    }

    #[gpui_kit::test]
    async fn first_sync_keeps_its_count_while_it_waits_with_history_left(cx: &mut TestAppContext) {
        let opened = open_first_sync(cx).await;
        let set_left = |cx: &mut TestAppContext, names: &[&str]| {
            opened.mail.update(cx, |mail, _| {
                let store = mail.store_mut();
                for (id, mut mailbox) in store.mailboxes(opened.account).unwrap() {
                    let below = engine::Uid::new(1).filter(|_| names.contains(&mailbox.name.as_str()));
                    if let Some(sync) = &mut mailbox.sync {
                        sync.message_count = 5040;
                    }
                    store.save_mailbox(opened.account, &mailbox).unwrap();
                    engine::LocalStore::set_history_below(store, id, below).unwrap();
                }
            });
        };
        let archive = |done| SyncEvent::Progress {
            mailbox: "Archive".into(),
            done,
            total: 5040,
        };
        set_left(cx, &["Archive", "INBOX"]);
        let events = [
            progress(2000, 5040),
            SyncEvent::Watching,
            SyncEvent::Watching,
            progress(2200, 5040),
            archive(200),
            SyncEvent::Watching,
        ];
        let shown = events.map(|event| opened.report(cx, event));
        set_left(cx, &["INBOX"]);
        let archive_here = opened.report(cx, SyncEvent::Watching);
        set_left(cx, &[]);
        let all_here = opened.report(cx, SyncEvent::Watching);
        let said = |percent, counts: &str| (percent, Some(format!("{counts} · you can start reading now")));
        let first = said(39.6, "Inbox · 2,000 of 5,040");
        let second = said(43.6, "Inbox · 2,200 of 5,040");
        let other = said(3.9, "Archive · 200 of 5,040");
        assert_eq!(
            shown,
            [
                first.clone(),
                first.clone(),
                first,
                second.clone(),
                other.clone(),
                other
            ]
        );
        assert_eq!(
            [archive_here, all_here],
            [second, (100., Some("Up to date".to_owned()))]
        );
    }

    #[gpui_kit::test]
    async fn first_sync_appearance_and_density_apply_live_and_are_saved(cx: &mut TestAppContext) {
        let opened = open_first_sync(cx).await;
        opened.click(cx, "first-sync-appearance-dark");
        opened.click(cx, "first-sync-density-compact");
        let dark = cx.update(|cx| {
            let kept = opened.mail.read(cx).store().settings().unwrap();
            (
                Theme::global(cx).mode,
                kept.appearance,
                kept.density,
                crate::settings::density(cx),
            )
        });
        opened.click(cx, "first-sync-appearance-light");
        let light = cx.update(|cx| {
            let kept = opened.mail.read(cx).store().settings().unwrap();
            (Theme::global(cx).mode, kept.appearance)
        });
        assert_eq!(
            (dark, light),
            (
                (
                    ThemeMode::Dark,
                    Appearance::Dark,
                    Density::Compact,
                    Density::Compact
                ),
                (ThemeMode::Light, Appearance::Light)
            )
        );
    }

    #[gpui_kit::test]
    async fn first_sync_offers_a_photo_and_return_still_opens_the_inbox(cx: &mut TestAppContext) {
        let opened = open_first_sync(cx).await;
        let (continued, events) = async_channel::unbounded();
        cx.update(|cx| {
            cx.subscribe(&opened.view, move |_, event: &FirstSyncEvent, _| {
                continued.try_send(*event).ok();
            })
            .detach();
        });
        let offered = |cx: &mut TestAppContext| {
            cx.update_window(opened.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("first-sync-add-photo").is_some()
            })
            .unwrap()
        };
        let first = offered(cx);
        cx.update_window(opened.window, |_, window, cx| {
            window.render_frame(cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let returned = events.try_recv();
        opened.click(cx, "first-sync-add-photo");
        let dialog = cx
            .update_window(opened.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("photo-circle").is_some()
            })
            .unwrap();
        opened
            .mail
            .update(cx, |mail, cx| mail.decline_photo(opened.account, cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            (first, returned, dialog, offered(cx)),
            (true, Ok(FirstSyncEvent::Continue), true, false)
        );
    }

    #[gpui_kit::test]
    async fn first_sync_follows_the_count_and_opens_the_inbox_at_any_time(cx: &mut TestAppContext) {
        let opened = open_first_sync(cx).await;
        opened
            .mail
            .update(cx, |mail, _| mail.set_status(opened.account, Status::Syncing));
        let looking = Some("Signed in. Looking for your folders…".to_owned());
        assert_eq!(opened.shown(cx), (Some(FetchBar::Waiting), looking));

        opened.report(cx, progress(0, 5040));
        let (continued, events) = async_channel::unbounded();
        cx.update(|cx| {
            cx.subscribe(&opened.view, move |_, event: &FirstSyncEvent, _| {
                continued.try_send(*event).ok();
            })
            .detach();
        });
        let focused = cx
            .update_window(opened.window, |_, window, cx| {
                window.render_frame(cx);
                window.find("first-sync-continue").focused()
            })
            .unwrap();
        opened.click(cx, "first-sync-continue");
        assert_eq!(
            (focused, events.try_recv()),
            (Some(true), Ok(FirstSyncEvent::Continue))
        );

        let counted = [progress(3120, 5040), progress(4000, 5040), SyncEvent::Watching]
            .map(|event| opened.report(cx, event));
        let reading = |counts: &str| Some(format!("Inbox · {counts} of 5,040 · you can start reading now"));
        assert_eq!(
            counted,
            [
                (61.9, reading("3,120")),
                (79.3, reading("4,000")),
                (100., Some("Up to date".to_owned())),
            ]
        );

        let lost = SyncEvent::Retrying {
            after: Duration::from_secs(60),
            error: engine::Error::Network("down".into()),
        };
        opened.report(cx, lost);
        let offline = "Can't reach imap.example.org. Working offline; changes will sync when it's back.";
        assert_eq!(opened.shown(cx), (None, Some(offline.to_owned())));
    }

    #[gpui_kit::test]
    async fn an_address_with_only_expired_and_revoked_keys_is_offered_a_new_one(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        opened.mail.update(cx, |mail, _| {
            for key in unusable_keys() {
                key.save(&mut crate::openpgp::Keys(mail.store_mut()));
            }
        });
        opened.sign_in(cx);
        let offered = (opened.shows(cx, "seal-ready"), opened.label(cx, "seal-go"));
        opened.click(cx, "seal-go");
        let shown = ready(&opened, cx).0;
        let keys = opened.mail.update(cx, |mail, _| mail.public_keys()).unwrap();
        assert_eq!(offered, (false, Some("Create my key".to_owned())));
        assert_eq!(
            (keys.len(), shown),
            (3, keys.first().map(|key| key.fingerprint().0))
        );
    }

    #[gpui_kit::test]
    async fn a_key_file_that_cant_open_new_mail_says_why(cx: &mut TestAppContext) {
        let opened = open(cx, None).await;
        opened.sign_in(cx);
        let shown = |cx: &mut TestAppContext| {
            ["seal-error", "seal-passphrase", "seal-ready"].map(|id| opened.shows(cx, id))
        };
        choose_key_file(&opened, cx, key_fixture("alice.pub.asc"));
        assert_eq!(shown(cx), [true, false, false], "a public key");
        let [expired, revoked] = unusable_keys();
        let signs = mail_pgp::testing::TestKey::new(&["ada@example.org"]).bind(
            mail_pgp::testing::Subkey::Encryption,
            1,
            Some(10),
        );
        for (kept, (name, key)) in [("expired", expired), ("revoked", revoked), ("only signs", signs)]
            .into_iter()
            .enumerate()
        {
            let path = opened._directory.path().join("ada.asc");
            std::fs::write(&path, key.to_armored()).unwrap();
            choose_key_file(&opened, cx, path);
            opened.click(cx, "seal-go");
            let keys = opened.mail.update(cx, |mail, _| mail.public_keys()).unwrap();
            assert_eq!(
                (shown(cx), opened.label(cx, "seal-go"), keys.len()),
                ([true, false, false], Some("Create my key".to_owned()), kept + 1),
                "{name}"
            );
        }
        let said = cx.update(|cx| opened.view.read(cx).seal.error.clone());
        assert!(
            said.as_deref()
                .is_some_and(|said| said.starts_with("That key can sign your mail but can't encrypt,")),
            "{said:?}"
        );
    }
}
