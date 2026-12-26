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
use crate::dates;
use crate::openpgp::{self, Certified, KeyState, KeyStep, OwnKeys};
use crate::photo::Photo;
use crate::theme::{self, StyledText as _, TextRole};

/// Where [`KeysNote`]s about reading the keys go.
pub(super) const OWN_KEYS: &str = "own-keys";

const NO_KEY: &str =
    "With a key, people can send you mail only you can read, and check that yours is from you.";
const ANY_PROVIDER: &str = "It works with every provider, Gmail too, because Merle encrypts the mail itself. The \
                            sender, the recipients, the time and the subject stay readable to your provider.";

/// How long a key can be made to last from now, in years, or for ever.
const LASTS: [(Option<i64>, &str, &str); 4] = [
    (Some(1), "one", "One year"),
    (Some(2), "two", "Two years"),
    (Some(5), "five", "Five years"),
    (None, "never", "Never expires"),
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
        let backup = self
            .backups
            .get(&fingerprint)
            .map_or_else(|| "None yet".to_owned(), |at| dates::date(*at, now, &zone));
        let expires = own
            .state
            .ends()
            .or_else(|| {
                key.encrypts_until(now)
                    .into_iter()
                    .chain(key.signs_until(now))
                    .min()
            })
            .map_or_else(|| "Never".to_owned(), |at| dates::full_date(at, &zone));
        let name = own.owner.as_ref().and_then(|owner| owner.name.clone());
        let email = key.emails().join(", ");
        let field = |id: &'static str, name: &'static str, value: String| {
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
                                    .aria_label(words)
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
                                .aria_label(format!("Fingerprint {}", spaced(&fingerprint.0)))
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
                                "Created",
                                dates::full_date(key.created(), &zone),
                            ))
                            .child(field("key-expires", "Expires", expires))
                            .child(field("key-backup", "Backup", backup)),
                    ),
            )
    }

    /// What can be done with the row's key, what it needs first in `cta`.
    fn key_buttons(&self, own: &OwnRow, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let (id, called) = (&own.id, &own.called);
        let next = own.state.next();
        let button = |action: &str, label: &'static str, icon: Option<IconName>, first: bool| {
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
            button("generate", "Create a key", None, next == Some(KeyStep::Create))
                .on_click(cx.listener(move |this, _, window, cx| this.create_key(&id, &owner, window, cx)))
        });
        let buttons = h_flex().flex_wrap().gap(space.sm).children(create);
        let Some(key) = own.key else {
            return buttons.children(own.owner.clone().map(|owner| {
                let id = id.clone();
                button("bring", "Use my own key\u{2026}", None, false).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_for_key(&id, Some(owner.email.clone()), window, cx);
                    },
                ))
            }));
        };
        let extend = (next == Some(KeyStep::Extend)).then(|| {
            let (id, fingerprint) = (id.clone(), key.fingerprint());
            button("extend", "Extend for two years", None, true).on_click(cx.listener(
                move |this, _, window, cx| this.set_expiry(&id, &fingerprint, TWO_YEARS, window, cx),
            ))
        });
        let back_up = match self.backups.contains_key(&key.fingerprint()) {
            true => "Back up again\u{2026}",
            false => "Back up\u{2026}",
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
                button("copy", "Copy public key", Some(IconName::Copy), false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let (id, key) = &copied;
                        this.copy(id, key.to_armored().map_err(|error| error.to_string()), cx);
                    },
                )),
            )
            .child(key_menu(own, key, cx))
    }

    fn key_form(&self, form: &KeyForm, cx: &Context<Self>) -> Div {
        let working = self.key_work.is_some();
        let while_working = |words: &'static str| working.then_some(words);
        let secret = |id: &'static str, input: &Entity<InputState>| {
            div().id(id).test_support().w_full().child(
                Input::new(input)
                    .mask_toggle()
                    .min_h(theme::form_control_height()),
            )
        };
        let (named, busy) = match &form.asks {
            Asks::BackUp { .. } => (("export", "Save\u{2026}"), while_working("Saving\u{2026}")),
            Asks::Import { .. } => (("import", "Import"), while_working("Importing\u{2026}")),
            Asks::Expiry { .. } => (("expiry", "Set expiry"), while_working("Setting\u{2026}")),
        };
        let asked = v_flex().w_full().gap(cx.theme().spacing_tokens().lg);
        let asked = match &form.asks {
            Asks::BackUp { passphrase, again, .. } => asked
                .child(muted_line(
                    "Anyone with the file and its passphrase can read your mail and sign as you. Merle doesn't \
                     keep the passphrase, and the file can't be opened without it.",
                    cx,
                ))
                .child(labelled(
                    "Passphrase",
                    secret("export-key-passphrase", passphrase),
                    cx,
                ))
                .child(labelled(
                    "The same passphrase again",
                    secret("export-key-again", again),
                    cx,
                )),
            Asks::Import {
                owner,
                key,
                passphrase,
            } => {
                let label = match owner {
                    Some(owner) => format!("Your secret key for {owner}"),
                    None => "Armored public or secret key".to_owned(),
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
                        "Passphrase",
                        secret("import-key-passphrase", passphrase),
                        cx,
                    ))
            }
            Asks::Expiry { chosen, .. } => {
                let choices = LASTS.iter().map(|&(years, key, name)| {
                    let until = match years {
                        Some(years) => {
                            format!("Until {}.", dates::full_date(in_years(years), &TimeZone::system()))
                        }
                        None => "You can still set a date later.".to_owned(),
                    };
                    Choice::new(format!("expiry-{key}"), name, until)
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
                        "When the key expires",
                        radios("key-expiry", choices, Some(*chosen), choose, cx),
                        cx,
                    ))
                    .child(muted_line(
                        "The fingerprint stays the same. People get the new date with your next message.",
                        cx,
                    ))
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
                        .label("Import key")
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
            .map(|_| Some(format!("Mail from {} now uses your new key.", owner.email)))
            .map_err(|error| format!("No key was created: {error}"));
        self.work_on_keys(place, Task::ready(said), window, cx);
    }

    /// Copies the public key `armored` and says so in `place`.
    pub(super) fn copy(&mut self, place: &str, armored: Result<String, String>, cx: &mut Context<Self>) {
        let place = SharedString::from(place.to_owned());
        self.stay_in(&place, cx);
        let said = armored
            .map(|armored| {
                cx.write_to_clipboard(ClipboardItem::new_string(armored));
                "Copied the public key.".to_owned()
            })
            .map_err(|error| format!("The key wasn't copied: {error}"));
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
        let armored = key.to_armored().map_err(|error| error.to_string());
        let to = ask_where(&format!("{}-public-key.asc", file_name(key)), cx);
        let saving = cx.background_spawn(async move {
            let Some(to) = to.await? else {
                return Ok(None);
            };
            armored
                .and_then(|armored| std::fs::write(&to, armored).map_err(|error| error.to_string()))
                .map(|()| Some(format!("Saved the public key to {}.", to.display())))
                .map_err(|error| format!("The key wasn't saved: {error}"))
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
                .map_err(|error| format!("The expiry wasn't set: {error}"))?;
            Ok(Some(match until {
                Some(until) => {
                    let until = dates::full_date(until, &TimeZone::system());
                    format!("The key now expires on {until}.")
                }
                None => "The key no longer expires.".to_owned(),
            }))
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
            Some(_) => ("-----BEGIN PGP PRIVATE KEY BLOCK-----", "Empty if it has none"),
            None => (
                "-----BEGIN PGP PUBLIC KEY BLOCK----- or PRIVATE KEY BLOCK-----",
                "Secret keys only; empty if it has none",
            ),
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
                    Some("Choose a passphrase to protect the file.")
                } else if *again.read(cx).value() != *passphrase {
                    Some("The two passphrases aren't the same.")
                } else {
                    None
                };
                if let Some(refused) = refused {
                    self.note(place, Err(refused.to_owned()), cx);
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
                .map(|()| Some(format!("Saved your key to {}.", to.display())))
                .map_err(|error| format!("The key wasn't saved: {error}"))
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
            return Task::ready(Err(
                "That isn't a secret key. Paste the whole block, from its BEGIN line to its END line.".into(),
            ));
        }
        let importing = self.mail.read(cx).import_secret_key(armored, passphrase, cx);
        let mail = self.mail.downgrade();
        cx.spawn(async move |_, cx| {
            let key = importing.await?;
            let now = SystemTime::now();
            if key.signs_for(&owner, now) && key.encrypts_for(&owner, now) {
                mail.update(cx, |mail, _| mail.put_key_first(&key.fingerprint()))
                    .map_err(|error| error.to_string())??;
                return Ok(Some(format!("Mail from {owner} now uses this key.")));
            }
            Ok(Some(match key.has_email(&owner) {
                true => format!("Merle keeps the key, but it can't sign and encrypt new mail from {owner}."),
                false => format!(
                    "That key is for {}, so mail from {owner} can't use it. Merle keeps it to open old mail.",
                    key.emails().join(", ")
                ),
            }))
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
            Ok(Err(error)) => Err(format!("The key wasn't saved: {error}")),
            Err(_) => Ok(None),
        }
    }
}

/// The one filled button of a row, for what its key needs first.
fn first_button(id: String, label: &'static str, cx: &App) -> Button {
    Button::new(SharedString::from(id))
        .primary()
        .h(theme::control_height())
        .px(cx.theme().spacing_tokens().md)
        .rounded(theme::accounts::small_radius())
        .label(label)
}

/// How it stands with a key, as its row says it.
fn standing(state: KeyState) -> Standing {
    let date = |at| dates::date(at, SystemTime::now(), &TimeZone::system());
    let words = match state {
        KeyState::NoKey => "No key".into(),
        KeyState::Certificate(Certified::SignsAndEncrypts) => "S/MIME certificate".into(),
        KeyState::Certificate(Certified::Signs) => "S/MIME certificate, signs only".into(),
        KeyState::NotBackedUp => "Not backed up".into(),
        KeyState::BackedUp(at) => format!("Backed up on {}", date(at)),
        KeyState::Expires(at) | KeyState::SigningExpires(at) => format!("Expires on {}", date(at)),
        KeyState::Expired(at) | KeyState::EncryptionExpired(at) | KeyState::SigningExpired(at) => {
            format!("Expired on {}", date(at))
        }
        KeyState::CannotEncrypt => "Can't encrypt".into(),
        KeyState::CannotSign => "Can't sign".into(),
        KeyState::Revoked => "Revoked".into(),
        KeyState::OtherAddress => "Key for another address".into(),
        KeyState::Replaced => "Not in use".into(),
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
        words: words.into(),
    }
}

/// Whether a key is in use, as its card says it.
fn in_use(state: KeyState, cx: &App) -> (Option<IconName>, &'static str, Hsla) {
    let theme = cx.theme();
    let words = match state {
        KeyState::NotBackedUp
        | KeyState::BackedUp(_)
        | KeyState::Expires(_)
        | KeyState::SigningExpires(_) => {
            return (Some(IconName::CircleCheck), "In use", theme.success);
        }
        KeyState::OtherAddress => return (None, "For another address", theme.muted_foreground),
        KeyState::NoKey | KeyState::Certificate(_) | KeyState::Replaced => {
            return (None, "Not in use", theme.muted_foreground);
        }
        KeyState::Expired(_) => "Expired",
        KeyState::EncryptionExpired(_) | KeyState::CannotEncrypt => "Can't encrypt",
        KeyState::SigningExpired(_) | KeyState::CannotSign => "Can't sign",
        KeyState::Revoked => "Revoked",
    };
    (Some(IconName::TriangleAlert), words, theme.danger)
}

/// One line on what to do next, and for an account without a key what one does.
fn advice(own: &OwnRow, cx: &App) -> Div {
    let theme = cx.theme();
    let spare = own.owner.is_none();
    let line = match own.state {
        KeyState::NoKey => NO_KEY,
        KeyState::OtherAddress if spare => {
            "None of your accounts uses this address. The key stays to open mail encrypted to it."
        }
        KeyState::OtherAddress => {
            "Your key is for another address, so mail from this one can't use it. With a key of its own, people \
             can send you mail only you can read, and check that yours is from you."
        }
        KeyState::Certificate(Certified::Signs) => {
            "Mail from this address is signed with your S/MIME certificate, but the certificate can't encrypt. If \
             you create a key, mail uses the key instead."
        }
        KeyState::Certificate(Certified::SignsAndEncrypts) => {
            "Mail from this address is signed and encrypted with your S/MIME certificate. If you create a key, \
             mail uses the key instead."
        }
        KeyState::NotBackedUp => {
            "If you lose this computer without a backup of your key, the mail encrypted to it can't be read again."
        }
        KeyState::BackedUp(_) => {
            "Every message you send offers your public key, so people can encrypt their answer."
        }
        KeyState::Expires(_) => {
            "After that day nobody can encrypt to it. Extended, it is still the same key to everyone who has it."
        }
        KeyState::SigningExpires(_) => {
            "After that day it can't sign your mail. Extended, it is still the same key to everyone who has it."
        }
        KeyState::Expired(_) if own.certificate == Some(Certified::Signs) => {
            "Nobody can encrypt to it any more. Until it is extended, your mail is signed with your S/MIME \
             certificate but can't be encrypted."
        }
        KeyState::Expired(_) if own.certificate.is_some() => {
            "Nobody can encrypt to it any more. Until it is extended, your mail is signed and encrypted with your \
             S/MIME certificate."
        }
        KeyState::Expired(_) => {
            "Nobody can encrypt to it any more, and your mail goes out unsigned. Extended, it works again."
        }
        KeyState::EncryptionExpired(_) => {
            "Nobody can encrypt to it any more, though it still signs your mail. Extended, it works again."
        }
        KeyState::SigningExpired(_) => {
            "It can't sign your mail any more, though people can still encrypt to it. Extended, it works again."
        }
        KeyState::CannotEncrypt => {
            "People can't send you encrypted mail with this key. Create a new one, and this one stays to open old \
             mail."
        }
        KeyState::CannotSign => {
            "This key can't sign your mail. Create a new one, and this one stays to open old mail."
        }
        KeyState::Revoked if own.certificate == Some(Certified::Signs) => {
            "A revoked key can't be used again. Until you create a new one, your mail is signed with your S/MIME \
             certificate but can't be encrypted."
        }
        KeyState::Revoked if own.certificate.is_some() => {
            "A revoked key can't be used again. Until you create a new one, your mail is signed and encrypted with \
             your S/MIME certificate."
        }
        KeyState::Revoked => {
            "A revoked key can't be used again. Create a new one, and this one stays to open old mail."
        }
        KeyState::Replaced => "Your mail uses another key. This one stays to open mail encrypted to it.",
    };
    let explains = own.key.is_none() && !matches!(own.state, KeyState::Certificate(_));
    v_flex()
        .max_w(theme::accounts::settings_note_width())
        .gap(theme.spacing_tokens().sm)
        .child(
            div()
                .id("key-advice")
                .role(Role::Group)
                .aria_label(line)
                .test_support()
                .text_role(TextRole::List)
                .text_color(theme.muted_foreground)
                .child(line),
        )
        .when(explains, |advice| {
            advice.child(
                muted_line(ANY_PROVIDER, cx)
                    .id("key-any-provider")
                    .role(Role::Group)
                    .aria_label(ANY_PROVIDER)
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
        .accessibility_label("More for this key")
        .tooltip("More for this key")
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
            let named =
                |action: &str, icon, label| item(format!("{action}-key-{called}"), icon, label, false);
            let (saved, expiring) = ((id.clone(), key.clone()), (id.clone(), key.fingerprint()));
            menu.item(
                named("save-public", IconName::Save, "Save public key\u{2026}").on_click(on_screen(
                    &this,
                    move |this, window, cx| {
                        this.save_public_key(&saved.0, &saved.1, window, cx);
                    },
                )),
            )
            .when(can_expire, |menu| {
                menu.item(
                    named("expiry", IconName::CalendarClock, "Set an expiry\u{2026}").on_click(on_screen(
                        &this,
                        move |this, window, cx| {
                            let asks = Asks::Expiry {
                                fingerprint: expiring.1.clone(),
                                chosen: TWO_YEARS,
                            };
                            this.ask(&expiring.0, asks, cx);
                            this.focus_in(Some(&expiring.0), window, cx);
                        },
                    )),
                )
            })
            .when_some(owner.clone(), |menu, owner| {
                let id = id.clone();
                menu.item(
                    named("bring", IconName::KeyRound, "Use another key\u{2026}").on_click(on_screen(
                        &this,
                        move |this, window, cx| {
                            this.ask_for_key(&id, Some(owner.clone()), window, cx);
                        },
                    )),
                )
            })
        })
}
