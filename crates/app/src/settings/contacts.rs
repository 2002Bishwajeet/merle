//! Settings › Encryption, other people's keys and certificates: a row a person, those who sent a new key
//! first (docs/DESIGN.md, "Settings"). A row opens to the fingerprint and what to do with the key, and
//! the field that finds a person looks online for a key nobody in the list has.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::SystemTime;

use engine::{Acceptance, is_valid_email};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, App, Bounds, ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Rems, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, canvas, div, prelude::FluentBuilder as _,
};
use jiff::tz::TimeZone;
use mail_pgp::Fingerprint;
use mail_service::correspondents::Correspondent;
use mail_service::keyring::ContactKey;
use mail_smime::Certificate;

use super::SettingsScreen;
use super::accounts::item;
use super::controls::{Group, Row, Standing, key_fingerprint, on_screen, reveal};
use super::encryption::{certificate_description, remove_certificate_button};
use crate::components::{Avatar, first_button, muted_line, small_button};
use crate::format;
use crate::openpgp::origin_label;
use crate::texts::paragraph;
use crate::theme::{self, StyledText as _, TextRole};

/// Where what came of an action on the list is said.
pub(super) const CONTACT_KEYS: &str = "contact-keys";

/// How many people show until the user asks for all.
const AT_FIRST: usize = 6;
/// How many rows are drawn past each end of the view, for Tab to go on to.
const BEYOND: f32 = 4.;

/// Everyone whose key or certificate is kept, and how their list is shown.
#[derive(Default)]
pub(super) struct People {
    listed: Vec<Correspondent>,
    /// Whether all of them show, not only the first.
    all: bool,
    laid: Rc<Cell<Laid>>,
    /// The row the keyboard went to last, and whether it was brought into view.
    tabbed: RefCell<Option<SharedString>>,
    in_view: Rc<Cell<bool>>,
}

/// Where the list was when it was last drawn, to draw only the rows in view the next time.
#[derive(Clone, Copy, Default)]
struct Laid {
    /// How far under the top of the view the list starts, before any scrolling.
    top: Pixels,
    /// The height of the view.
    view: Pixels,
    /// The height of the row that is open.
    open: Pixels,
}

impl People {
    pub(super) fn list(&mut self, people: Vec<Correspondent>) {
        self.listed = people;
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.listed.len()
    }

    /// Goes back to showing only the first.
    pub(super) fn close(&mut self) {
        self.all = false;
    }
}

impl SettingsScreen {
    pub(super) fn contacts(&self, window: &mut Window, cx: &mut Context<Self>) -> Group {
        let typed = self.find.read(cx).value();
        let typed = typed.trim();
        let sought = typed.to_lowercase();
        let listed = &self.people.listed;
        let mut shown: Vec<_> = listed.iter().filter(|person| person.matches(&sought)).collect();
        let opened = self.opened.as_ref().and_then(|id| id.strip_prefix(ROW));
        let is_open = |person: &Correspondent| opened == Some(&person.email);
        let some = sought.is_empty() && !self.people.all && shown.len() > AT_FIRST;
        if some {
            let rest = shown.split_off(AT_FIRST);
            shown.extend(rest.into_iter().find(|person| is_open(person)));
        }
        let open = shown.iter().position(|person| is_open(person));
        let list = self.people_list(&shown, open, window, cx);

        let cx = &*cx;
        let theme = cx.theme();
        let loading = listed.is_empty() && self.loading_contacts.is_some();
        let has_key = || {
            listed
                .iter()
                .any(|person| person.email == sought && person.key.is_some())
        };
        let lacking = !sought.is_empty() && (shown.is_empty() || is_valid_email(&sought) && !has_key());
        let none = listed.is_empty() && !loading && !lacking;
        let show_all = some.then(|| {
            let count = format::number(listed.len());
            small_button("show-all-keys", text!("contacts.show_all", count = count), cx).on_click(
                cx.listener(|this, _, window, cx| {
                    this.people.all = true;
                    this.focus.focus(window, cx);
                    cx.notify();
                }),
            )
        });
        let group = Group::new(text!("contacts.title")).aside(self.find_field(window, cx));
        let group = match summary(listed) {
            Some(summary) => group.note(summary),
            None => group,
        };
        group
            .children((!shown.is_empty()).then_some(list))
            .children(none.then(|| {
                muted_line(text!("contacts.none"), cx)
                    .id("no-keys")
                    .role(Role::Group)
                    .aria_label(text!("contacts.none"))
                    .test_support()
            }))
            .children((lacking && !loading).then(|| {
                let line = text!("contacts.no_key_for", typed = typed);
                h_flex()
                    .flex_wrap()
                    .gap(theme.spacing_tokens().md)
                    .child(
                        div()
                            .id("no-key-for")
                            .role(Role::Status)
                            .aria_label(line.clone())
                            .test_support()
                            .min_w_0()
                            .truncate()
                            .text_role(TextRole::List)
                            .child(line),
                    )
                    .child(self.look_button("find-key", cx))
            }))
            .children(self.said(CONTACT_KEYS, cx))
            .child(self.contact_key_import(show_all, cx))
    }

    fn find_field(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let icon_and_padding =
            theme::control_height().to_pixels(window.rem_size()) + theme.spacing_tokens().md * 2.;
        let words = theme::widest_label([text!("contacts.find_by")], window);
        div()
            .id("find-key-address")
            .test_support()
            .flex_none()
            .w(theme::find_key_width())
            .min_w(words + icon_and_padding)
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.find.read(cx).value().is_empty() {
                    cx.propagate();
                    return;
                }
                this.keys_note = None;
                this.find.update(cx, |find, cx| find.set_value("", window, cx));
                cx.notify();
            }))
            .child(
                Input::new(&self.find)
                    .min_h(theme::control_height())
                    .rounded(theme::field_radius())
                    .bg(theme.muted)
                    .border_color(theme.transparent)
                    .prefix(
                        Icon::new(IconName::Search)
                            .small()
                            .text_color(theme.muted_foreground),
                    )
                    .aria_label(text!("contacts.find_by")),
            )
    }

    fn look_button(&self, id: &'static str, cx: &Context<Self>) -> Button {
        let looking = self.finding.is_some();
        let label = match looking {
            true => text!("contacts.looking"),
            false => text!("contacts.look"),
        };
        small_button(id, label, cx)
            .disabled(looking)
            .on_click(cx.listener(|this, _, window, cx| this.find_key(window, cx)))
    }

    /// Looks up online the key of the address typed to find a person.
    fn find_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finding.is_some() {
            return;
        }
        let email = self.find.read(cx).value().trim().to_owned();
        if !is_valid_email(&email) {
            self.note(CONTACT_KEYS, Err(text!("contacts.type_address").into()), cx);
            return;
        }
        // The button goes once there is a key.
        self.find.update(cx, |find, cx| find.focus(window, cx));
        let finding = self.mail.read(cx).find_key(email, cx);
        self.finding = Some(cx.spawn(async move |this, cx| {
            let found = finding.await;
            this.update(cx, |this, cx| {
                this.note(CONTACT_KEYS, found, cx);
                this.finding = None;
                this.reload_keys(cx);
                cx.notify();
            })
            .ok();
        }));
        self.keys_note = None;
        cx.notify();
    }

    /// The rows of `shown`, whose one at `open` is open. Of a long list only those in view are drawn.
    fn people_list(
        &self,
        shown: &[&Correspondent],
        open: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let row = theme::person_row_height(window.rem_size());
        let laid = self.people.laid.get();
        let is_long = shown.len() > AT_FIRST + 1;
        let view = match is_long {
            true => {
                let top = -self.scroll.offset().y - laid.top;
                top - row * BEYOND..top + laid.view + row * BEYOND
            }
            false => Pixels::ZERO..Pixels::MAX,
        };
        let taller = open.map(|at| (at, (laid.open - row).max(Pixels::ZERO)));
        let (drawn, above, below) = in_view(shown.len(), row, taller, &view);
        let mut tabbed = None;
        let rows: Vec<_> = drawn
            .map(|at| {
                let person = shown[at];
                let id = row_id(&person.email);
                let focus = window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle());
                let focus = focus.read(cx).clone();
                let has_focus = focus.is_focused(window) && window.last_input_was_keyboard();
                let is_open = open == Some(at);
                div()
                    .relative()
                    .w_full()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .when(!is_open, |line| line.h(row))
                    .child(self.person_row(person, is_open, cx).focus(Some(&focus)))
                    .when(is_long && is_open, |line| {
                        line.child(self.measured(row, |laid, covered, _| laid.open = covered.size.height))
                    })
                    .when(has_focus, |line| {
                        if self.people.tabbed.borrow().as_ref() != Some(&id) {
                            self.people.in_view.set(false);
                        }
                        tabbed = Some(id);
                        line.child(reveal(&self.scroll, &self.people.in_view, Rems::default(), cx))
                    })
            })
            .collect();
        self.people.tabbed.replace(tabbed);
        v_flex()
            .relative()
            .w_full()
            .child(div().flex_none().h(above))
            .children(rows)
            .child(div().flex_none().h(below))
            .when(is_long, |list| {
                list.child(self.measured(row, |laid, covered, scroll| {
                    laid.top = covered.top() - scroll.bounds().top() - scroll.offset().y;
                    laid.view = scroll.bounds().size.height;
                }))
            })
    }

    /// Keeps what `measure` reads of the bounds this covers and of the scrolled view, and draws again
    /// when the rows drawn for what was known before may not fill the view.
    fn measured(
        &self,
        row: Pixels,
        measure: fn(&mut Laid, Bounds<Pixels>, &ScrollHandle),
    ) -> impl IntoElement + use<> {
        let (laid, scroll) = (self.people.laid.clone(), self.scroll.clone());
        let scrolled = scroll.offset().y;
        canvas(
            move |covered, window, _| {
                let before = laid.get();
                let mut now = before;
                measure(&mut now, covered, &scroll);
                laid.set(now);
                let moved = [
                    now.top - before.top,
                    now.view - before.view,
                    now.open - before.open,
                    scroll.offset().y - scrolled,
                ];
                if moved.into_iter().any(|by| by.abs() > row) {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn person_row(&self, person: &Correspondent, open: bool, cx: &Context<Self>) -> Row {
        let avatar = theme::accounts::button_avatar();
        let id = row_id(&person.email);
        let state = standing(person);
        let body = open.then(|| {
            let space = cx.theme().spacing_tokens();
            h_flex()
                .track_focus(&self.key_focus)
                .w_full()
                .items_start()
                .pt(space.xs)
                .gap(space.md)
                .child(div().flex_none().w(avatar))
                .child(self.opened_person(person, &id, cx))
        });
        let address = person.name.is_some().then(|| person.email.clone().into());
        let spoken = match &person.name {
            Some(name) => format!("{name}, {}, {}", person.email, state.words),
            None => format!("{}, {}", person.email, state.words),
        };
        let (this, opens) = (cx.weak_entity(), id.clone());
        Row::new(person.called().to_owned())
            .beside(address)
            .lead(Avatar::new(person.called(), &person.email).diameter(avatar))
            .state(state)
            .spoken(spoken)
            .opens(id, body, move |open, _, _, cx| {
                this.update(cx, |this, cx| this.open_key(&opens, open, cx)).ok();
            })
    }

    /// What the open row `id` of `person` holds: their key and their certificate, with what to do about
    /// each.
    fn opened_person(&self, person: &Correspondent, id: &SharedString, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let both = person.key.is_some() && person.certificate.is_some();
        v_flex()
            .flex_1()
            .min_w_0()
            .gap(space.lg)
            .children(person.key.as_ref().map(|key| self.their_key(person, key, id, cx)))
            .children(
                person
                    .certificate
                    .as_ref()
                    .map(|certificate| self.their_certificate(person, certificate, cx)),
            )
            .children(both.then(|| muted_line(text!("contacts.key_and_certificate"), cx)))
            .children(self.failed(id, cx))
            .children(self.said(id, cx))
    }

    fn their_key(
        &self,
        person: &Correspondent,
        key: &ContactKey,
        id: &SharedString,
        cx: &Context<Self>,
    ) -> Div {
        let space = cx.theme().spacing_tokens();
        let advice = advice(person, key);
        let kept = match key.pending {
            Some(_) => text!("contacts.old_key"),
            None => text!("contacts.key_from", origin = origin_label(key.origin)),
        };
        let new = key.pending.as_ref().map(|pending| {
            card(text!("contacts.new_key"), cx)
                .id("new-key")
                .test_support()
                .child(key_fingerprint(
                    "new-key-fingerprint",
                    Some(&text!("contacts.new_key")),
                    &pending.0,
                    cx,
                ))
        });
        let buttons = match &key.pending {
            Some(pending) => self.new_key_buttons(&key.email, pending, id, cx),
            None => self.kept_key_buttons(key, id, cx),
        };
        // Removing the old key now would let the new one in without anyone comparing it.
        let menu = key
            .pending
            .is_none()
            .then(|| self.contact_key_menu(person, key, id, cx));
        v_flex()
            .w_full()
            .gap(space.md)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap(space.md)
                    .child(
                        card(kept.clone(), cx)
                            .id("kept-key")
                            .test_support()
                            .child(key_fingerprint(
                                "kept-key-fingerprint",
                                Some(&kept),
                                &key.fingerprint.0,
                                cx,
                            )),
                    )
                    .children(new),
            )
            .child(
                div()
                    .id("contact-key-advice")
                    .role(Role::Group)
                    .aria_label(advice.clone())
                    .test_support()
                    .max_w(theme::accounts::settings_note_width())
                    .text_role(TextRole::List)
                    .text_color(cx.theme().muted_foreground)
                    .child(advice),
            )
            .child(buttons.children(menu))
    }

    /// Whether the kept keys are being read again, so a row may still show a key as it was before the
    /// last decision on it.
    fn rereading(&self) -> bool {
        self.loading_contacts.is_some()
    }

    fn new_key_buttons(
        &self,
        email: &str,
        pending: &Fingerprint,
        id: &SharedString,
        cx: &Context<Self>,
    ) -> Div {
        let decide = |use_it: bool| {
            let (email, pending, id) = (email.to_owned(), pending.clone(), id.clone());
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                if this.rereading() {
                    return;
                }
                let decided = this
                    .mail
                    .update(cx, |mail, _| mail.decide_pending_key(&email, &pending, use_it));
                this.decided_key(&id, decided, window, cx);
            })
        };
        h_flex()
            .flex_wrap()
            .gap(cx.theme().spacing_tokens().sm)
            .child(
                first_button(format!("use-pending-key-{email}"), text!("contacts.use_new"), cx)
                    .disabled(self.rereading())
                    .on_click(decide(true)),
            )
            .child(
                small_button(
                    format!("dismiss-pending-key-{email}"),
                    text!("contacts.keep_old"),
                    cx,
                )
                .disabled(self.rereading())
                .on_click(decide(false)),
            )
    }

    fn kept_key_buttons(&self, key: &ContactKey, id: &SharedString, cx: &Context<Self>) -> Div {
        let decide = |acceptance: Acceptance, label: SharedString| {
            let (key, id) = (key.clone(), id.clone());
            small_button(format!("{}-{}", acceptance.key(), key.email), label, cx)
                .disabled(self.rereading())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_acceptance(&key, acceptance, &id, window, cx);
                }))
        };
        let checked = key.acceptance == Acceptance::Verified;
        let used = key.acceptance.encrypts(key.origin);
        let (email, place) = (key.email.clone(), id.clone());
        h_flex()
            .flex_wrap()
            .gap(cx.theme().spacing_tokens().sm)
            .children((!checked).then(|| decide(Acceptance::Verified, text!("contacts.mark_checked"))))
            .children((!used).then(|| decide(Acceptance::Accepted, text!("contacts.use_unchecked"))))
            .child(
                small_button(format!("copy-key-{email}"), text!("keys.copy"), cx)
                    .icon(Icon::new(IconName::Copy))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let armored = this.mail.read(cx).armored_contact_key(&email);
                        this.copy(&place, armored, cx);
                    })),
            )
    }

    /// The `⋯` of what else can be done with the key kept for a person.
    fn contact_key_menu(
        &self,
        person: &Correspondent,
        key: &ContactKey,
        id: &SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let (key, id, called) = (
            key.clone(),
            id.clone(),
            SharedString::from(person.called().to_owned()),
        );
        Button::new(SharedString::from(format!("key-menu-{}", key.email)))
            .ghost()
            .size(theme::control_height())
            .rounded(theme::accounts::small_radius())
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(text!("keys.more"))
            .tooltip(text!("keys.more"))
            .disabled(self.rereading())
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                let decide = |acceptance: Acceptance, icon, label| {
                    let (key, id) = (key.clone(), id.clone());
                    item(format!("{}-{}", acceptance.key(), key.email), icon, label, false).on_click(
                        on_screen(&this, move |this, window, cx| {
                            this.set_acceptance(&key, acceptance, &id, window, cx);
                        }),
                    )
                };
                let (email, called) = (key.email.clone(), called.clone());
                menu.when(key.acceptance == Acceptance::Verified, |menu| {
                    let label = text!("contacts.mark_unchecked");
                    menu.item(decide(Acceptance::Accepted, IconName::ShieldQuestionMark, label))
                })
                .when(key.acceptance != Acceptance::Rejected, |menu| {
                    let label = text!("contacts.reject");
                    menu.item(decide(Acceptance::Rejected, IconName::Ban, label))
                })
                .item(
                    item(
                        format!("remove-key-{email}"),
                        IconName::Trash,
                        text!("contacts.remove_key"),
                        true,
                    )
                    .on_click(on_screen(&this, move |this, window, cx| {
                        this.confirm_remove_contact_key(&email, &called, window, cx);
                    })),
                )
            })
    }

    fn their_certificate(
        &self,
        person: &Correspondent,
        certificate: &Certificate,
        cx: &Context<Self>,
    ) -> Div {
        let space = cx.theme().spacing_tokens();
        let (email, called) = (person.email.clone(), person.called().to_owned());
        v_flex()
            .w_full()
            .gap(space.md)
            .child(
                card(text!("contacts.certificate"), cx)
                    .id("contact-certificate")
                    .test_support()
                    .child(
                        div()
                            .text_role(TextRole::List)
                            .child(certificate_description(certificate)),
                    ),
            )
            .child(h_flex().child(
                remove_certificate_button(certificate, text!("contacts.remove_certificate"), cx).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.confirm_remove_contact_certificate(&email, &called, window, cx);
                    }),
                ),
            ))
    }

    fn set_acceptance(
        &mut self,
        key: &ContactKey,
        acceptance: Acceptance,
        id: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let decided = self.mail.update(cx, |mail, _| {
            mail.set_acceptance(&key.email, &key.fingerprint, acceptance)
        });
        self.decided_key(id, decided, window, cx);
    }

    /// Stamps a decision on the key in the row `id` "Saved", or says there why it wasn't.
    fn decided_key(
        &mut self,
        id: &SharedString,
        decided: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keys_note = None;
        self.report(id.clone(), decided, cx);
        self.focus_in(Some(id), window, cx);
        self.reload_keys(cx);
    }

    fn confirm_remove_contact_key(
        &mut self,
        email: &str,
        called: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let email = email.to_owned();
        self.confirm_remove_key(
            (
                text!("contacts.remove_key_question", name = called),
                text!("contacts.remove_key_note"),
            ),
            move |this, cx| {
                let removed = this.mail.update(cx, |mail, _| mail.remove_contact_key(&email));
                this.removed(CONTACT_KEYS, removed, text!("contacts.key_removed"), cx);
            },
            window,
            cx,
        );
    }

    fn confirm_remove_contact_certificate(
        &mut self,
        email: &str,
        called: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let email = email.to_owned();
        self.confirm_remove_key(
            (
                text!("contacts.remove_certificate_question", name = called),
                text!("contacts.remove_certificate_note"),
            ),
            move |this, cx| {
                let removed = this
                    .mail
                    .update(cx, |mail, _| mail.remove_smime_certificate(&email));
                this.removed(CONTACT_KEYS, removed, text!("smime.removed"), cx);
            },
            window,
            cx,
        );
    }
}

/// What the ids of the rows start with, before the address.
const ROW: &str = "person-";

fn row_id(email: &str) -> SharedString {
    format!("{ROW}{email}").into()
}

/// How many people mail can be encrypted to, and how many sent a new key. `None` when nobody is either.
fn summary(listed: &[Correspondent]) -> Option<String> {
    let encrypts = listed.iter().filter(|person| person.encrypts).count();
    let new = listed.iter().filter(|person| person.sent_new_key()).count();
    let encrypts = (encrypts > 0).then(|| plural!("contacts.can_encrypt", encrypts));
    let new = (new > 0).then(|| plural!("contacts.sent_new", new));
    let said: Vec<_> = encrypts.into_iter().chain(new).collect();
    (!said.is_empty()).then(|| paragraph(&said))
}

/// Which of `count` rows, each `row` high but the `taller` one by so much more, lie in `view`, a stretch
/// of their list, and how much room those above and below them take.
fn in_view(
    count: usize,
    row: Pixels,
    taller: Option<(usize, Pixels)>,
    view: &Range<Pixels>,
) -> (Range<usize>, Pixels, Pixels) {
    let top = |at: usize| {
        let more = taller.filter(|&(taller, _)| taller < at);
        row * at as f32 + more.map_or(Pixels::ZERO, |(_, more)| more)
    };
    let first = (0..count).find(|&at| top(at + 1) > view.start).unwrap_or(count);
    let last = (first..count).find(|&at| top(at) >= view.end).unwrap_or(count);
    (first..last, top(first), top(count) - top(last))
}

/// How it stands with a person's key, as their row says it. A key the user rejected isn't checked: its
/// row says so once it is open.
pub(crate) fn standing(person: &Correspondent) -> Standing {
    let both = person.certificate.is_some();
    let checked = |key: &ContactKey| key.acceptance == Acceptance::Verified;
    let (icon, words) = match &person.key {
        None => (None, text!("contacts.state.certificate")),
        Some(key) if key.pending.is_some() => (
            Some(IconName::TriangleAlert),
            match both {
                true => text!("contacts.state.new_key_and_certificate"),
                false => text!("contacts.state.new_key"),
            },
        ),
        Some(key) if checked(key) => (
            Some(IconName::CircleCheck),
            match both {
                true => text!("contacts.state.checked_and_certificate"),
                false => text!("contacts.state.checked"),
            },
        ),
        Some(_) => (
            None,
            match both {
                true => text!("contacts.state.not_checked_and_certificate"),
                false => text!("contacts.state.not_checked"),
            },
        ),
    };
    Standing {
        needs: person.sent_new_key(),
        icon,
        words,
    }
}

/// What there is to know and to do about a person's key.
fn advice(person: &Correspondent, key: &ContactKey) -> SharedString {
    let name = person.called();
    if key.pending.is_some() {
        return text!("contacts.compare_new", name = name);
    }
    let said = match (key.acceptance, key.checked_at) {
        (Acceptance::Verified, Some(at)) => {
            let date = format::date(at, SystemTime::now(), &TimeZone::system());
            text!("contacts.checked_on", date = date)
        }
        (Acceptance::Verified, None) => text!("contacts.checked"),
        (Acceptance::Rejected, _) => return text!("contacts.rejected"),
        (acceptance, _) if !acceptance.encrypts(key.origin) => {
            text!("contacts.found_online", name = name)
        }
        _ => text!("contacts.compare", name = name),
    };
    match key.encrypts || !key.acceptance.encrypts(key.origin) {
        true => said,
        false => paragraph(&[said, text!("contacts.cannot_encrypt")]).into(),
    }
}

/// A band under `title` for a key or a certificate.
fn card(title: SharedString, cx: &App) -> Div {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    v_flex()
        .flex_auto()
        .gap(space.xs)
        .px(space.lg)
        .py(space.md)
        .rounded(theme.radius_lg)
        .bg(theme.muted)
        .child(
            div()
                .text_role(TextRole::Meta)
                .text_color(theme.muted_foreground)
                .child(title),
        )
}

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::*;

    #[test]
    fn only_the_rows_in_view_are_drawn_with_room_for_the_rest() {
        let high = 10.;
        let rows = |taller: Option<(usize, f32)>, view: Range<f32>| {
            let taller = taller.map(|(at, more)| (at, px(more)));
            let (drawn, above, below) = in_view(2_000, px(high), taller, &(px(view.start)..px(view.end)));
            (drawn, f32::from(above), f32::from(below))
        };
        assert_eq!(
            rows(None, 95.0..125.),
            (9..13, 90., 19_870.),
            "rows cut off at either end are in view"
        );
        assert_eq!(
            rows(Some((3, 100.)), 95.0..125.),
            (3..4, 30., 19_960.),
            "the open row fills it"
        );
        assert_eq!(
            rows(Some((3, 100.)), 145.0..155.),
            (4..6, 140., 19_940.),
            "the rows after the open one are further down"
        );
        assert_eq!(rows(None, -50.0..0.), (0..0, 0., 20_000.));
        assert_eq!(rows(None, 30_000.0..30_100.), (2_000..2_000, 20_000., 0.));
    }
}
