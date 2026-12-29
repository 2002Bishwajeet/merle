//! Settings › Encryption, the user's own keys: a row for each account with how its key stands and what
//! to do first (docs/DESIGN.md, "Settings"), then one for every other key, which still opens old mail.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use engine::Address;
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{IndentInline, Input, InputState, OutdentInline, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, svg,
};
use jiff::tz::TimeZone;
use jiff::{ToSpan as _, ZonedDateTime};
use mail_pgp::{Fingerprint, PublicKey};
use mail_smime::Certificate;

use super::SettingsScreen;
use super::accounts::item;
use super::contacts::CONTACT_KEYS;
use super::controls::{
    Choice, Group, Row, Standing, fingerprint_lines, form_buttons, labelled, on_screen, radios, rows, spaced,
};
use crate::assets::KEY_WAVES_PATH;
use crate::attachments::download_dir;
use crate::components::{Avatar, error_line, muted_line, small_button};
use crate::format;
use crate::openpgp::{self, Certified, KeyState, KeyStep, OwnKeys};
use crate::photo::Photo;
use crate::reasons::said;
use crate::theme::{self, StyledText as _, TextRole};

/// Where [`KeysNote`]s about reading the keys go.
pub(super) const OWN_KEYS: &str = "own-keys";

/// How long a key can be made to last from now, in years, or for ever.
const LASTS: [(Option<i64>, &str); 4] = [
    (Some(1), "one"),
    (Some(2), "two"),
    (Some(5), "five"),
    (None, "never"),
];
/// The one of [`LASTS`] that `Extend for two years` takes, and that is chosen at first.
const TWO_YEARS: usize = 1;

/// What the last action on a key or certificate did, said in the row or group `place`.
pub(super) struct KeysNote {
    place: SharedString,
    text: SharedString,
    failed: bool,
}

/// What is asked in place of the buttons of the row or group `place`.
pub(super) struct KeyForm {
    place: SharedString,
    asks: Asks,
}

enum Asks {
    /// Where to back a key up, and the passphrase that protects the file, twice.
    BackUp {
        fingerprint: Fingerprint,
        email: String,
        passphrase: Entity<InputState>,
        again: Entity<InputState>,
    },
    /// A key the user has: their own for the address `owner`, or a contact's when that is `None`.
    Import {
        owner: Option<String>,
        key: Entity<TextareaState>,
        passphrase: Entity<InputState>,
    },
    Expiry {
        fingerprint: Fingerprint,
        chosen: usize,
    },
}

/// A row of the user's keys: an account's, or a key no account uses.
struct OwnRow<'a> {
    id: SharedString,
    /// What its buttons are called after: the address of the account, or the key's fingerprint.
    called: String,
    title: String,
    photo: Option<Photo>,
    /// Who a new key would be for; `None` for a key no account uses.
    owner: Option<Address>,
    key: Option<&'a PublicKey>,
    state: KeyState,
    /// What S/MIME does for each of the user's addresses it is for, while no key can be used.
    certificate: Option<Certified>,
}

impl SettingsScreen {
    pub(super) fn own_keys(&self, cx: &Context<Self>) -> Group {
        let listed = self.own_rows(cx);
        let open = match self.key_opened {
            true => self.opened.clone(),
            false => first_open(&listed),
        };
        let listed = listed
            .iter()
            .map(|own| self.own_row(own, open.as_ref() == Some(&own.id), cx));
        Group::default()
            .child(rows(listed, cx))
            .children(self.said(OWN_KEYS, cx))
    }

    fn own_rows(&self, cx: &App) -> Vec<OwnRow<'_>> {
        let accounts = self.mail.read(cx).accounts();
        let addresses: Vec<String> = accounts
            .iter()
            .flat_map(|state| state.account.identities.all())
            .map(|identity| identity.email)
            .collect();
        let own = OwnKeys {
            keys: &self.keys,
            backups: &self.backups,
            addresses: &addresses,
            now: SystemTime::now(),
        };
        let certified = |email: &str| {
            let has = |usable: fn(&Certificate) -> bool| {
                self.certificates
                    .iter()
                    .any(|cert| cert.has_email(email) && cert.valid_at(own.now) && usable(cert))
            };
            has(Certificate::signs).then(|| match has(Certificate::encrypts) {
                true => Certified::SignsAndEncrypts,
                false => Certified::Signs,
            })
        };
        let mut listed: Vec<OwnRow> = Vec::new();
        for state in accounts {
            let owner = state.account.identities.default_identity().address();
            if listed.iter().any(|row| row.called == owner.email) {
                continue;
            }
            let certificate = certified(&owner.email);
            let (key_state, key) = own.of(&owner.email, certificate);
            listed.push(OwnRow {
                id: row_id(&owner.email),
                called: owner.email.clone(),
                title: owner.email.clone(),
                photo: state.photo.clone(),
                owner: Some(owner),
                key,
                state: key_state,
                certificate,
            });
        }
        let used: Vec<_> = listed.iter().filter_map(|row| row.key).collect();
        for key in self.keys.iter().filter(|key| !used.contains(key)) {
            let Fingerprint(called) = key.fingerprint();
            listed.push(OwnRow {
                id: row_id(&called),
                called,
                title: key.emails().join(", "),
                photo: None,
                owner: None,
                key: Some(key),
                state: own.spare(key),
                certificate: addresses
                    .iter()
                    .filter(|email| key.has_email(email))
                    .map(|email| certified(email))
                    .min()
                    .flatten(),
            });
        }
        listed
    }

    fn own_row(&self, own: &OwnRow, open: bool, cx: &Context<Self>) -> Row {
        let space = cx.theme().spacing_tokens();
        let avatar = theme::accounts::button_avatar();
        let body = open.then(|| {
            let form = self.key_form.as_ref().filter(|form| form.place == own.id);
            h_flex()
                .track_focus(&self.key_focus)
                .w_full()
                .items_start()
                .pt(space.xs)
                .gap(space.md)
                .child(div().flex_none().w(avatar))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(space.lg)
                        .children(own.key.map(|key| self.key_card(own, key, cx)))
                        .child(match form {
                            Some(form) => self.key_form(form, cx).into_any_element(),
                            None => v_flex()
                                .gap(space.md)
                                .child(advice(own, cx))
                                .child(self.key_buttons(own, cx))
                                .into_any_element(),
                        })
                        .children(self.said(&own.id, cx)),
                )
        });
        let (this, id) = (cx.weak_entity(), own.id.clone());
        Row::new(own.title.clone())
            .lead(
                Avatar::new(&own.title, &own.title)
                    .diameter(avatar)
                    .photo(own.photo.clone()),
            )
            .state(standing(own.state))
            .opens(own.id.clone(), body, move |open, _, _, cx| {
                this.update(cx, |this, cx| {
                    this.opened = open.then(|| id.clone());
                    this.key_opened = true;
                    this.key_form = None;
                    this.keys_note = None;
                    cx.notify();
                })
                .ok();
            })
    }

    /// The key itself: whose it is, its fingerprint, its dates, and whether it is in use.
    fn key_card(&self, own: &OwnRow, key: &PublicKey, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let zone = TimeZone::system();
        let now = SystemTime::now();
        let (side, top) = theme::key_card_padding();
        let (waves_top, waves_width, waves_height) = theme::key_waves();
        let fingerprint = key.fingerprint();
        let backup = self.backups.get(&fingerprint).map_or_else(
            || text!("keys.no_backup_yet").to_string(),
            |at| format::date(*at, now, &zone),
        );
        let expires = own
            .state
            .ends()
            .or_else(|| {
                key.encrypts_until(now)
                    .into_iter()
                    .chain(key.signs_until(now))
                    .min()
            })
            .map_or_else(
                || text!("keys.never_expires_field").to_string(),
                |at| format::full_date(at, &zone),
            );
        let name = own.owner.as_ref().and_then(|owner| owner.name.clone());
        let email = key.emails().join(", ");
        let field = |id: &'static str, name: SharedString, value: String| {
            v_flex()
                .id(id)
                .role(Role::Group)
                .aria_label(format!("{name}: {value}"))
                .test_support()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_role(TextRole::Meta)
                        .text_color(theme.muted_foreground)
                        .child(name),
                )
                .child(div().text_role(TextRole::List).child(value))
        };
        let (icon, words, colour) = in_use(own.state, cx);
        div()
            .id("key-card")
            .test_support()
            .relative()
            .w_full()
            .overflow_hidden()
            .rounded(theme::sheet_radius())
            .bg(theme::selected_fill(theme))
            .px(side)
            .py(top)
            .child(
                svg()
                    .path(KEY_WAVES_PATH)
                    .absolute()
                    .top(waves_top)
                    .right_0()
                    .w(waves_width)
                    .h(waves_height)
                    .text_color(theme.primary),
            )
            .child(
                v_flex()
                    .relative()
                    .w_full()
                    .gap(space.lg)
                    .child(
                        h_flex()
                            .items_start()
                            .gap(space.lg)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_role(TextRole::PaneTitle)
                                            .truncate()
                                            .child(name.clone().unwrap_or_else(|| email.clone())),
                                    )
                                    .children(name.map(|_| muted_line(email, cx).truncate())),
                            )
                            .child(
                                h_flex()
                                    .id("key-state")
                                    .role(Role::Group)
                                    .aria_label(words.clone())
                                    .test_support()
                                    .flex_none()
                                    .gap(space.xs)
                                    .text_role(TextRole::Label)
                                    .text_color(colour)
                                    .children(icon.map(Icon::new))
                                    .child(words),
                            ),
                    )
                    .child(
                        h_flex().child(
                            div()
                                .id("key-fingerprint")
                                .role(Role::Group)
                                .aria_label(text!("keys.fingerprint", fingerprint = spaced(&fingerprint.0)))
                                .test_support()
                                .cursor_text()
                                .font_family(theme.mono_font_family.clone())
                                .text_role(TextRole::Fingerprint)
                                .child(SelectableText::new(
                                    "key-fingerprint-text",
                                    fingerprint_lines(&fingerprint.0).join("\n"),
                                )),
                        ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(space.lg)
                            .child(field(
                                "key-created",
                                text!("keys.created"),
                                format::full_date(key.created(), &zone),
                            ))
                            .child(field("key-expires", text!("keys.expires"), expires))
                            .child(field("key-backup", text!("keys.backup"), backup)),
                    ),
            )
    }

    /// What can be done with the row's key, what it needs first in `cta`.
    fn key_buttons(&self, own: &OwnRow, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let (id, called) = (&own.id, &own.called);
        let next = own.state.next();
        let button = |action: &str, label: SharedString, icon: Option<IconName>, first: bool| {
            let id = format!("{action}-key-{called}");
            let button = match first {
                true => first_button(id, label, cx),
                false => small_button(id, label, cx),
            };
            button.when_some(icon, |button, icon| button.icon(Icon::new(icon)))
        };
        let create = own
            .owner
            .clone()
            .filter(|_| next == Some(KeyStep::Create) || matches!(own.state, KeyState::Certificate(_)));
        let create = create.map(|owner| {
            let id = id.clone();
            button(
                "generate",
                text!("keys.create"),
                None,
                next == Some(KeyStep::Create),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.create_key(&id, &owner, window, cx)))
        });
        let buttons = h_flex().flex_wrap().gap(space.sm).children(create);
        let Some(key) = own.key else {
            return buttons.children(own.owner.clone().map(|owner| {
                let id = id.clone();
                button("bring", text!("keys.use_own"), None, false).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_for_key(&id, Some(owner.email.clone()), window, cx);
                    },
                ))
            }));
        };
        let extend = (next == Some(KeyStep::Extend)).then(|| {
            let (id, fingerprint) = (id.clone(), key.fingerprint());
            button("extend", text!("keys.extend"), None, true).on_click(cx.listener(
                move |this, _, window, cx| this.set_expiry(&id, &fingerprint, TWO_YEARS, window, cx),
            ))
        });
        let back_up = match self.backups.contains_key(&key.fingerprint()) {
            true => text!("keys.back_up_again"),
            false => text!("keys.back_up"),
        };
        let (backed_up, copied) = ((id.clone(), key.clone()), (id.clone(), key.clone()));
        buttons
            .children(extend)
            .child(
                button(
                    "export",
                    back_up,
                    Some(IconName::Save),
                    next == Some(KeyStep::BackUp),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let (id, key) = &backed_up;
                    this.ask_for_passphrase(id, key, window, cx);
                })),
            )
            .child(
                button("copy", text!("keys.copy"), Some(IconName::Copy), false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let (id, key) = &copied;
                        this.copy(id, key.to_armored().map_err(said), cx);
                    },
                )),
            )
            .child(key_menu(own, key, cx))
    }

    fn key_form(&self, form: &KeyForm, cx: &Context<Self>) -> Div {
        let working = self.key_work.is_some();
        let while_working = |words: SharedString| working.then_some(words);
        let secret = |id: &'static str, input: &Entity<InputState>| {
            div().id(id).test_support().w_full().child(
                Input::new(input)
                    .mask_toggle()
                    .min_h(theme::form_control_height()),
            )
        };
        let (named, busy) = match &form.asks {
            Asks::BackUp { .. } => (
                ("export", text!("keys.save")),
                while_working(text!("keys.saving")),
            ),
            Asks::Import { .. } => (
                ("import", text!("keys.import_button")),
                while_working(text!("keys.importing")),
            ),
            Asks::Expiry { .. } => (
                ("expiry", text!("keys.set_expiry")),
                while_working(text!("keys.setting")),
            ),
        };
        let asked = v_flex().w_full().gap(cx.theme().spacing_tokens().lg);
        let asked = match &form.asks {
            Asks::BackUp {
                passphrase, again, ..
            } => asked
                .child(muted_line(text!("keys.back_up_note"), cx))
                .child(labelled(
                    text!("keys.passphrase"),
                    secret("export-key-passphrase", passphrase),
                    cx,
                ))
                .child(labelled(
                    text!("keys.passphrase_again"),
                    secret("export-key-again", again),
                    cx,
                )),
            Asks::Import {
                owner,
                key,
                passphrase,
            } => {
                let label = match owner {
                    Some(owner) => text!("keys.your_secret_key", owner = owner),
                    None => text!("keys.armored_key"),
                };
                asked
                    .child(labelled(
                        label,
                        div()
                            .id("import-key-text")
                            .test_support()
                            .w_full()
                            .h(theme::quote_height())
                            // The field would take Tab as an indent, which keeps the keyboard in it.
                            .capture_action(|_: &IndentInline, window, cx| {
                                cx.stop_propagation();
                                window.focus_next(cx);
                            })
                            .capture_action(|_: &OutdentInline, window, cx| {
                                cx.stop_propagation();
                                window.focus_prev(cx);
                            })
                            .child(Textarea::new(key).h_full()),
                        cx,
                    ))
                    .child(labelled(
                        text!("keys.passphrase"),
                        secret("import-key-passphrase", passphrase),
                        cx,
                    ))
            }
            Asks::Expiry { chosen, .. } => {
                let choices = LASTS.iter().map(|&(years, key)| {
                    let until = match years {
                        Some(years) => {
                            text!(
                                "keys.until",
                                date = format::full_date(in_years(years), &TimeZone::system())
                            )
                        }
                        None => text!("keys.date_later"),
                    };
                    Choice::new(format!("expiry-{key}"), lasts_name(years), until)
                });
                let this = cx.weak_entity();
                let choose = Rc::new(move |at, _: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| {
                        if let Some(KeyForm {
                            asks: Asks::Expiry { chosen, .. },
                            ..
                        }) = &mut this.key_form
                        {
                            *chosen = at;
                            cx.notify();
                        }
                    })
                    .ok();
                });
                asked
                    .child(labelled(
                        text!("keys.when_expires"),
                        radios("key-expiry", choices, Some(*chosen), choose, cx),
                        cx,
                    ))
                    .child(muted_line(text!("keys.expiry_note"), cx))
            }
        };
        asked.child(form_buttons(
            named,
            busy,
            |this, window, cx| {
                let place = this.key_form.take().map(|form| form.place);
                this.keys_note = None;
                this.focus_in(place.as_ref(), window, cx);
                cx.notify();
            },
            Self::finish_key_form,
            cx,
        ))
    }

    /// The button that asks for a contact's key, or what it asks.
    pub(super) fn contact_key_import(&self, cx: &Context<Self>) -> AnyElement {
        match self.key_form.as_ref().filter(|form| form.place == CONTACT_KEYS) {
            Some(form) => self.key_form(form, cx).into_any_element(),
            None => h_flex()
                .child(
                    Button::new("import-key")
                        .outline()
                        .label(text!("keys.import"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_for_key(&CONTACT_KEYS.into(), None, window, cx);
                        })),
                )
                .into_any_element(),
        }
    }

    /// The last [`KeysNote`], when it belongs in `place`.
    pub(super) fn said(&self, place: &str, cx: &App) -> Option<impl IntoElement + use<>> {
        let note = self.keys_note.as_ref().filter(|note| note.place == place)?;
        let line = match note.failed {
            true => error_line(note.text.clone(), cx),
            false => muted_line(note.text.clone(), cx),
        };
        Some(
            line.id("keys-note")
                .role(Role::Status)
                .aria_label(note.text.clone())
                .test_support(),
        )
    }

    /// Says in `place` what an action on a key came to, or why it failed.
    pub(super) fn note(
        &mut self,
        place: impl Into<SharedString>,
        said: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        let failed = said.is_err();
        let (Ok(text) | Err(text)) = said;
        self.keys_note = Some(KeysNote {
            place: place.into(),
            text: text.into(),
            failed,
        });
        cx.notify();
    }

    /// Puts the focus in the open row `place`, where Tab goes on to its buttons, or else in the view.
    fn focus_in(&self, place: Option<&SharedString>, window: &mut Window, cx: &mut App) {
        let focus = match self.opened.as_ref() == place && place.is_some() {
            true => &self.key_focus,
            false => &self.focus,
        };
        focus.focus(window, cx);
    }

    /// Keeps the row `place` open, with nothing asked or said in it.
    fn stay_in(&mut self, place: &SharedString, cx: &mut Context<Self>) {
        if place != CONTACT_KEYS {
            self.opened = Some(place.clone());
            self.key_opened = true;
        }
        self.keys_note = None;
        cx.notify();
    }

    /// Says in `place` what `work` on a key comes to, and shows the keys as they are after it. `work`
    /// that was called off says nothing.
    fn work_on_keys(
        &mut self,
        place: &SharedString,
        work: Task<Result<Option<String>, String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stay_in(place, cx);
        let place = place.clone();
        self.key_work = Some(cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.key_work = None;
                match done {
                    Ok(None) => {}
                    Ok(Some(said)) => {
                        if this.key_form.as_ref().is_none_or(|form| form.place == place) {
                            this.key_form = None;
                            this.focus_in(Some(&place), window, cx);
                        }
                        this.stamp(cx);
                        this.note(place, Ok(said), cx);
                    }
                    Err(error) => this.note(place, Err(error), cx),
                }
                this.reload_keys(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn create_key(
        &mut self,
        place: &SharedString,
        owner: &Address,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.key_work.is_some() {
            return;
        }
        let made = self.mail.update(cx, |mail, _| mail.generate_key(owner));
        let said = made
            .map(|_| Some(text!("keys.mail_uses_new", owner = owner.email).into()))
            .map_err(|error| text!("keys.not_created", error = error).into());
        self.work_on_keys(place, Task::ready(said), window, cx);
    }

    /// Copies the public key `armored` and says so in `place`.
    pub(super) fn copy(&mut self, place: &str, armored: Result<String, String>, cx: &mut Context<Self>) {
        let place = SharedString::from(place.to_owned());
        self.stay_in(&place, cx);
        let said = armored
            .map(|armored| {
                cx.write_to_clipboard(ClipboardItem::new_string(armored));
                text!("keys.copied").to_string()
            })
            .map_err(|error| text!("keys.not_copied", error = error).into());
        self.note(place, said, cx);
    }

    fn save_public_key(
        &mut self,
        place: &SharedString,
        key: &PublicKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.key_work.is_some() {
            return;
        }
        let armored = key.to_armored().map_err(said);
        let to = ask_where(&format!("{}-public-key.asc", file_name(key)), cx);
        let saving = cx.background_spawn(async move {
            let Some(to) = to.await? else {
                return Ok(None);
            };
            armored
                .and_then(|armored| std::fs::write(&to, armored).map_err(said))
                .map(|()| Some(text!("keys.public_saved", path = to.display()).into()))
                .map_err(|error| text!("keys.not_saved", error = error).into())
        });
        self.work_on_keys(place, saving, window, cx);
        self.focus_in(Some(place), window, cx);
    }

    fn set_expiry(
        &mut self,
        place: &SharedString,
        fingerprint: &Fingerprint,
        lasts: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.key_work.is_some() {
            return;
        }
        let until = LASTS[lasts].0.map(in_years);
        let setting = self.mail.read(cx).set_key_expiry(fingerprint.clone(), until, cx);
        let setting = cx.background_spawn(async move {
            setting
                .await
                .map_err(|error| text!("keys.expiry_not_set", error = error).to_string())?;
            let done = match until {
                Some(until) => {
                    let until = format::full_date(until, &TimeZone::system());
                    text!("keys.now_expires", until = until)
                }
                None => text!("keys.no_longer_expires"),
            };
            Ok(Some(done.into()))
        });
        self.work_on_keys(place, setting, window, cx);
    }

    fn ask(&mut self, place: &SharedString, asks: Asks, cx: &mut Context<Self>) {
        self.stay_in(place, cx);
        self.key_form = Some(KeyForm {
            place: place.clone(),
            asks,
        });
    }

    fn ask_for_passphrase(
        &mut self,
        place: &SharedString,
        key: &PublicKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let passphrase = cx.new(|cx| InputState::new(window, cx).masked(true));
        let again = cx.new(|cx| InputState::new(window, cx).masked(true));
        passphrase.update(cx, |passphrase, cx| passphrase.focus(window, cx));
        let asks = Asks::BackUp {
            fingerprint: key.fingerprint(),
            email: file_name(key),
            passphrase,
            again,
        };
        self.ask(place, asks, cx);
    }

    fn ask_for_key(
        &mut self,
        place: &SharedString,
        owner: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (block, passphrase) = match owner {
            Some(_) => (
                "-----BEGIN PGP PRIVATE KEY BLOCK-----".into(),
                text!("keys.empty_if_none"),
            ),
            None => (text!("keys.armored_hint"), text!("keys.secret_only")),
        };
        let key = cx.new(|cx| TextareaState::new(window, cx).placeholder(block));
        let passphrase = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(passphrase));
        key.update(cx, |key, cx| key.focus(window, cx));
        let asks = Asks::Import {
            owner,
            key,
            passphrase,
        };
        self.ask(place, asks, cx);
    }

    fn finish_key_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.key_form.as_ref().filter(|_| self.key_work.is_none()) else {
            return;
        };
        let place = form.place.clone();
        match &form.asks {
            Asks::BackUp {
                fingerprint,
                email,
                passphrase,
                again,
            } => {
                let passphrase = passphrase.read(cx).value().to_string();
                let refused = if passphrase.is_empty() {
                    Some(text!("keys.choose_passphrase"))
                } else if *again.read(cx).value() != *passphrase {
                    Some(text!("keys.passphrases_differ"))
                } else {
                    None
                };
                if let Some(refused) = refused {
                    self.note(place, Err(refused.into()), cx);
                    return;
                }
                let (fingerprint, name) = (fingerprint.clone(), format!("{email}-secret-key.asc"));
                self.back_up(&place, fingerprint, passphrase, &name, window, cx);
            }
            Asks::Import {
                owner,
                key,
                passphrase,
            } => {
                let (armored, passphrase) = (key.read(cx).value(), passphrase.read(cx).value());
                let importing =
                    self.import_key(owner.clone(), armored.to_string(), passphrase.to_string(), cx);
                self.work_on_keys(&place, importing, window, cx);
            }
            Asks::Expiry { fingerprint, chosen } => {
                let (fingerprint, chosen) = (fingerprint.clone(), *chosen);
                self.set_expiry(&place, &fingerprint, chosen, window, cx);
            }
        }
    }

    /// Asks where to save the secret key, then writes it there protected with `passphrase`.
    fn back_up(
        &mut self,
        place: &SharedString,
        fingerprint: Fingerprint,
        passphrase: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = ask_where(name, cx);
        let mail = self.mail.downgrade();
        let saving = cx.spawn(async move |_, cx| {
            let Some(to) = to.await? else {
                return Ok(None);
            };
            let saving = mail.read_with(cx, |mail, cx| {
                mail.export_secret_key(fingerprint, passphrase, to.clone(), cx)
            });
            saving
                .map_err(|error| error.to_string())?
                .await
                .map(|()| Some(text!("keys.saved_to", path = to.display()).into()))
                .map_err(|error| text!("keys.not_saved", error = error).into())
        });
        self.work_on_keys(place, saving, window, cx);
    }

    /// Imports `armored`: a contact's key, or one of the user's own for the address `owner`, which its
    /// mail then uses if it can.
    fn import_key(
        &self,
        owner: Option<String>,
        armored: String,
        passphrase: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<Option<String>, String>> {
        let Some(owner) = owner else {
            let importing = self.mail.read(cx).import_key(armored, passphrase, cx);
            return cx.background_spawn(async move { importing.await.map(Some) });
        };
        if !openpgp::holds_secret_key(&armored) {
            return Task::ready(Err(text!("keys.not_a_secret_key").into()));
        }
        let importing = self.mail.read(cx).import_secret_key(armored, passphrase, cx);
        let mail = self.mail.downgrade();
        cx.spawn(async move |_, cx| {
            let key = importing.await?;
            let now = SystemTime::now();
            if key.signs_for(&owner, now) && key.encrypts_for(&owner, now) {
                mail.update(cx, |mail, _| mail.put_key_first(&key.fingerprint()))
                    .map_err(|error| error.to_string())??;
                return Ok(Some(text!("keys.mail_uses_this", owner = owner).into()));
            }
            let kept = match key.has_email(&owner) {
                true => text!("keys.kept_unusable", owner = owner),
                false => text!(
                    "keys.kept_for_other",
                    addresses = key.emails().join(", "),
                    owner = owner
                ),
            };
            Ok(Some(kept.into()))
        })
    }
}

/// The row that is open until the user opens or closes one: the first account's that needs something,
/// else the first.
fn first_open(listed: &[OwnRow]) -> Option<SharedString> {
    let needy = listed
        .iter()
        .find(|row| row.owner.is_some() && row.state.next().is_some());
    needy.or(listed.first()).map(|row| row.id.clone())
}

fn row_id(called: &str) -> SharedString {
    format!("key-row-{called}").into()
}

/// What a file with `key` is called after.
fn file_name(key: &PublicKey) -> String {
    key.emails()
        .into_iter()
        .next()
        .unwrap_or_else(|| key.fingerprint().0)
}

fn in_years(years: i64) -> SystemTime {
    ZonedDateTime::now()
        .checked_add(years.years())
        .ok()
        .and_then(|until| until.try_into().ok())
        .expect("a day a few years from now is well before the last one jiff knows")
}

/// Asks where to save a file called `name` at first; `None` when the user calls it off.
fn ask_where(name: &str, cx: &App) -> impl Future<Output = Result<Option<PathBuf>, String>> + Send + use<> {
    let chosen = cx.prompt_for_new_path(&download_dir(), Some(name));
    async move {
        match chosen.await {
            Ok(Ok(to)) => Ok(to),
            Ok(Err(error)) => Err(text!("keys.not_saved", error = error).into()),
            Err(_) => Ok(None),
        }
    }
}

/// The one filled button of a row, for what its key needs first.
fn first_button(id: String, label: SharedString, cx: &App) -> Button {
    Button::new(SharedString::from(id))
        .primary()
        .h(theme::control_height())
        .px(cx.theme().spacing_tokens().md)
        .rounded(theme::accounts::small_radius())
        .label(label)
}

/// What a choice of [`LASTS`] is called.
fn lasts_name(years: Option<i64>) -> SharedString {
    match years {
        Some(1) => text!("keys.lasts_one"),
        Some(2) => text!("keys.lasts_two"),
        Some(_) => text!("keys.lasts_five"),
        None => text!("keys.never_expires"),
    }
}

/// How it stands with a key, as its row says it.
fn standing(state: KeyState) -> Standing {
    let date = |at| format::date(at, SystemTime::now(), &TimeZone::system());
    let words = match state {
        KeyState::NoKey => text!("keys.state.no_key"),
        KeyState::Certificate(Certified::SignsAndEncrypts) => text!("keys.state.smime"),
        KeyState::Certificate(Certified::Signs) => text!("keys.state.smime_signs"),
        KeyState::NotBackedUp => text!("keys.state.not_backed_up"),
        KeyState::BackedUp(at) => text!("keys.state.backed_up", date = date(at)),
        KeyState::Expires(at) | KeyState::SigningExpires(at) => text!("keys.state.expires", date = date(at)),
        KeyState::Expired(at) | KeyState::EncryptionExpired(at) | KeyState::SigningExpired(at) => {
            text!("keys.state.expired_on", date = date(at))
        }
        KeyState::CannotEncrypt => text!("keys.state.cannot_encrypt"),
        KeyState::CannotSign => text!("keys.state.cannot_sign"),
        KeyState::Revoked => text!("keys.state.revoked"),
        KeyState::OtherAddress => text!("keys.state.other_address"),
        KeyState::Replaced => text!("keys.state.not_in_use"),
    };
    let icon = match state {
        KeyState::NoKey | KeyState::OtherAddress | KeyState::Replaced => None,
        KeyState::BackedUp(_) | KeyState::Certificate(Certified::SignsAndEncrypts) => {
            Some(IconName::CircleCheck)
        }
        _ => Some(IconName::TriangleAlert),
    };
    Standing {
        needs: icon == Some(IconName::TriangleAlert),
        icon,
        words,
    }
}

/// Whether a key is in use, as its card says it.
fn in_use(state: KeyState, cx: &App) -> (Option<IconName>, SharedString, Hsla) {
    let theme = cx.theme();
    let words = match state {
        KeyState::NotBackedUp
        | KeyState::BackedUp(_)
        | KeyState::Expires(_)
        | KeyState::SigningExpires(_) => {
            return (
                Some(IconName::CircleCheck),
                text!("keys.state.in_use"),
                theme.success,
            );
        }
        KeyState::OtherAddress => {
            return (
                None,
                text!("keys.state.for_other_address"),
                theme.muted_foreground,
            );
        }
        KeyState::NoKey | KeyState::Certificate(_) | KeyState::Replaced => {
            return (None, text!("keys.state.not_in_use"), theme.muted_foreground);
        }
        KeyState::Expired(_) => text!("keys.state.expired"),
        KeyState::EncryptionExpired(_) | KeyState::CannotEncrypt => text!("keys.state.cannot_encrypt"),
        KeyState::SigningExpired(_) | KeyState::CannotSign => text!("keys.state.cannot_sign"),
        KeyState::Revoked => text!("keys.state.revoked"),
    };
    (Some(IconName::TriangleAlert), words, theme.danger)
}

/// One line on what to do next, and for an account without a key what one does.
fn advice(own: &OwnRow, cx: &App) -> Div {
    let theme = cx.theme();
    let spare = own.owner.is_none();
    let line = match own.state {
        KeyState::NoKey => text!("keys.no_key_advice"),
        KeyState::OtherAddress if spare => {
            text!("keys.advice.spare")
        }
        KeyState::OtherAddress => {
            text!("keys.advice.other_address")
        }
        KeyState::Certificate(Certified::Signs) => {
            text!("keys.advice.smime_signs")
        }
        KeyState::Certificate(Certified::SignsAndEncrypts) => {
            text!("keys.advice.smime")
        }
        KeyState::NotBackedUp => {
            text!("keys.advice.not_backed_up")
        }
        KeyState::BackedUp(_) => {
            text!("keys.advice.backed_up")
        }
        KeyState::Expires(_) => {
            text!("keys.advice.expires")
        }
        KeyState::SigningExpires(_) => {
            text!("keys.advice.signing_expires")
        }
        KeyState::Expired(_) if own.certificate == Some(Certified::Signs) => {
            text!("keys.advice.expired_smime_signs")
        }
        KeyState::Expired(_) if own.certificate.is_some() => {
            text!("keys.advice.expired_smime")
        }
        KeyState::Expired(_) => {
            text!("keys.advice.expired")
        }
        KeyState::EncryptionExpired(_) => {
            text!("keys.advice.encryption_expired")
        }
        KeyState::SigningExpired(_) => {
            text!("keys.advice.signing_expired")
        }
        KeyState::CannotEncrypt => {
            text!("keys.advice.cannot_encrypt")
        }
        KeyState::CannotSign => {
            text!("keys.advice.cannot_sign")
        }
        KeyState::Revoked if own.certificate == Some(Certified::Signs) => {
            text!("keys.advice.revoked_smime_signs")
        }
        KeyState::Revoked if own.certificate.is_some() => {
            text!("keys.advice.revoked_smime")
        }
        KeyState::Revoked => {
            text!("keys.advice.revoked")
        }
        KeyState::Replaced => text!("keys.advice.replaced"),
    };
    let explains = own.key.is_none() && !matches!(own.state, KeyState::Certificate(_));
    v_flex()
        .max_w(theme::accounts::settings_note_width())
        .gap(theme.spacing_tokens().sm)
        .child(
            div()
                .id("key-advice")
                .role(Role::Group)
                .aria_label(line.clone())
                .test_support()
                .text_role(TextRole::List)
                .text_color(theme.muted_foreground)
                .child(line),
        )
        .when(explains, |advice| {
            advice.child(
                muted_line(text!("keys.any_provider"), cx)
                    .id("key-any-provider")
                    .role(Role::Group)
                    .aria_label(text!("keys.any_provider"))
                    .test_support(),
            )
        })
}

/// The `⋯` of what else can be done with a key.
fn key_menu(own: &OwnRow, key: &PublicKey, cx: &Context<SettingsScreen>) -> impl IntoElement + use<> {
    let this = cx.weak_entity();
    let (id, called, key) = (own.id.clone(), own.called.clone(), key.clone());
    let owner = own.owner.as_ref().map(|owner| owner.email.clone());
    let can_expire = own.state != KeyState::Revoked;
    Button::new(SharedString::from(format!("key-menu-{called}")))
        .ghost()
        .size(theme::control_height())
        .rounded(theme::accounts::small_radius())
        .icon(Icon::new(IconName::Ellipsis))
        .accessibility_label(text!("keys.more"))
        .tooltip(text!("keys.more"))
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
            let named =
                |action: &str, icon, label| item(format!("{action}-key-{called}"), icon, label, false);
            let (saved, expiring) = ((id.clone(), key.clone()), (id.clone(), key.fingerprint()));
            menu.item(
                named("save-public", IconName::Save, text!("keys.save_public")).on_click(on_screen(
                    &this,
                    move |this, window, cx| {
                        this.save_public_key(&saved.0, &saved.1, window, cx);
                    },
                )),
            )
            .when(can_expire, |menu| {
                menu.item(
                    named("expiry", IconName::CalendarClock, text!("keys.set_an_expiry")).on_click(
                        on_screen(&this, move |this, window, cx| {
                            let asks = Asks::Expiry {
                                fingerprint: expiring.1.clone(),
                                chosen: TWO_YEARS,
                            };
                            this.ask(&expiring.0, asks, cx);
                            this.focus_in(Some(&expiring.0), window, cx);
                        }),
                    ),
                )
            })
            .when_some(owner.clone(), |menu, owner| {
                let id = id.clone();
                menu.item(
                    named("bring", IconName::KeyRound, text!("keys.use_another")).on_click(on_screen(
                        &this,
                        move |this, window, cx| {
                            this.ask_for_key(&id, Some(owner.clone()), window, cx);
                        },
                    )),
                )
            })
        })
}
