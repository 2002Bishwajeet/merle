//! Contacts (docs/DESIGN.md, "Contacts"): the address book in the place of the mail, its list beside the
//! contact open on the sheet, which can be edited there.

use std::path::PathBuf;

use engine::{Address, BookContact, ContactId, is_valid_email, one_line};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::list::{List, ListDelegate, ListEvent, ListItem, ListState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IndexPath, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _,
};
use mail_service::contacts::Error;
use mail_service::correspondents;
use mail_store::{BookImport, BookRow, KeptContact};

use crate::attachments::{download_dir, sanitize_filename};
use crate::components::{
    Avatar, Hint, Hinted as _, MessageRow, SyncStrip, error_line, labelled_field, muted_line, page_button,
    page_cancel, page_field, small_button, status_toast,
};
use crate::inbox::{FocusSearch, LIST_KEY_CONTEXT, sheet};
use crate::mail::{Mail, MailEvent};
use crate::quiet::{Quiet, QuietPage};
use crate::reasons::said;
use crate::settings::controls::{Group, Row, Standing, rows};
use crate::settings::standing;
use crate::texts::paragraph;
use crate::theme::{self, StyledText as _, TextRole};

/// What an item of the menu does.
type Act = fn(&mut ContactsScreen, &mut Window, &mut Context<ContactsScreen>);

pub(crate) enum ContactsEvent {
    Close,
    /// The user wants to write to this address.
    Write(Address),
}

/// The contacts that match the search.
#[derive(Default)]
struct Contacts {
    rows: Vec<BookRow>,
    cursor: Option<usize>,
    focus: Option<FocusHandle>,
}

impl ListDelegate for Contacts {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }

    fn render_item(
        &mut self,
        index: IndexPath,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let row = self.rows.get(index.row)?;
        let focused = self.focus.as_ref().is_some_and(|focus| focus.is_focused(window));
        let label = match row.detail.is_empty() {
            true => row.name.clone(),
            false => format!("{}, {}", row.name, row.detail),
        };
        let address = Some(&row.detail).filter(|detail| detail.contains('@'));
        let item = MessageRow::new(row.name.clone(), "", "")
            .snippet(row.detail.clone())
            .address(address.cloned().unwrap_or_default())
            .density(crate::settings::density(cx))
            .cursor(self.cursor == Some(index.row))
            .list_focused(focused)
            .focused(focused && window.last_input_was_keyboard())
            .list_item(("contact", row.id.0), cx);
        Some(item.accessibility_label(label))
    }

    fn render_empty(&mut self, _: &mut Window, _: &mut Context<ListState<Self>>) -> impl IntoElement {
        div()
    }

    fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.cursor = index.map(|index| index.row);
    }
}

/// A contact being written.
struct Form {
    /// The contact as it was when the form opened; `None` for a new one.
    edited: Option<KeptContact>,
    name: Entity<InputState>,
    emails: Vec<Entity<InputState>>,
    phone: Entity<InputState>,
    organisation: Entity<InputState>,
    notes: Entity<TextareaState>,
    failed: Option<SharedString>,
    events: Vec<Subscription>,
}

/// The contact on the sheet, and how it stands with the key of each address, once that is read.
struct Shown {
    kept: KeptContact,
    keys: Vec<Option<Standing>>,
    _reading: Task<()>,
}

pub(crate) struct ContactsScreen {
    mail: Entity<Mail>,
    list: Entity<ListState<Contacts>>,
    search: Entity<InputState>,
    shown: Option<Shown>,
    form: Option<Form>,
    /// Where one pane is all that fits, whether it is the sheet.
    reading: bool,
    sheet: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<ContactsEvent> for ContactsScreen {}

impl Focusable for ContactsScreen {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.form {
            Some(form) => form.name.focus_handle(cx),
            None if self.reading => self.sheet.clone(),
            None => self.list.focus_handle(cx),
        }
    }
}

impl ContactsScreen {
    pub(crate) fn new(mail: Entity<Mail>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list = cx.new(|cx| ListState::new(Contacts::default(), window, cx));
        list.update(cx, |list, cx| {
            list.delegate_mut().focus = Some(list.focus_handle(cx));
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(text!("address_book.search")));
        let subscriptions = [
            cx.subscribe_in(&mail, window, |this, _, event: &MailEvent, window, cx| {
                if matches!(event, MailEvent::Contacts) {
                    this.reload(None, window, cx);
                }
            }),
            cx.subscribe_in(
                &list,
                window,
                |this, _, event: &ListEvent, window, cx| match event {
                    ListEvent::Select(_) => this.show_selected(cx),
                    ListEvent::Confirm(_) => {
                        this.show_selected(cx);
                        this.open_sheet(window, cx);
                    }
                    ListEvent::Cancel => {}
                },
            ),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.reload(None, window, cx),
                    InputEvent::PressEnter { .. } => {
                        this.list.update(cx, |list, cx| list.focus(window, cx));
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
        ];
        let mut screen = Self {
            mail,
            list,
            search,
            shown: None,
            form: None,
            reading: false,
            sheet: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        screen.reload(None, window, cx);
        screen
    }

    /// Lists the contacts as they are now, with `select` selected or else the one that was. Without that one
    /// the row that took its place is.
    fn reload(&mut self, select: Option<ContactId>, window: &mut Window, cx: &mut Context<Self>) {
        let listed = |this: &Self, cx: &App| {
            let typed = this.search.read(cx).value();
            this.mail.read(cx).store().book(&typed)
        };
        let mut found = listed(self, cx);
        let lacks = |id: ContactId| !matches!(&found, Ok(rows) if rows.iter().any(|row| row.id == id));
        if select.is_some_and(lacks) && !self.search.read(cx).value().is_empty() {
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            found = listed(self, cx);
        }
        let rows = found.unwrap_or_else(|error| {
            log::warn!("the contacts can't be read: {error}");
            Vec::new()
        });
        let wanted = select.or(self.shown.as_ref().map(|shown| shown.kept.id));
        self.list.update(cx, |list, cx| {
            let before = list.delegate().cursor.unwrap_or(0);
            let at = rows
                .iter()
                .position(|row| Some(row.id) == wanted)
                .or_else(|| rows.len().checked_sub(1).map(|last| before.min(last)));
            list.delegate_mut().rows = rows;
            let index = at.map(|at| IndexPath::default().row(at));
            list.set_selected_index(index, window, cx);
            if let Some(index) = index.filter(|_| select.is_some()) {
                list.scroll_to_item(index, ScrollStrategy::Nearest, window, cx);
            }
            cx.notify();
        });
        self.show_selected(cx);
    }

    /// Puts the selected contact on the sheet, and looks up the keys of its addresses off the UI thread.
    fn show_selected(&mut self, cx: &mut Context<Self>) {
        let list = self.list.read(cx).delegate();
        let id = list.cursor.and_then(|at| list.rows.get(at)).map(|row| row.id);
        let mail = self.mail.read(cx);
        let kept = id.and_then(|id| mail.store().book_contact(id).ok().flatten());
        let had = self.shown.take();
        self.shown = kept.map(|kept| {
            let emails = kept.contact.emails.clone();
            let keys = match had {
                Some(had) if had.kept.contact.emails == emails => had.keys,
                _ => Vec::new(),
            };
            let bodies = mail.bodies();
            let finding = cx.background_spawn(async move {
                let found = bodies.with_store(|store| {
                    let keys = emails.iter().map(|email| correspondents::of(store, email));
                    Ok(keys.collect::<Vec<_>>())
                });
                found.unwrap_or_default()
            });
            let reading = cx.spawn(async move |this, cx| {
                let found = finding.await;
                this.update(cx, |this, cx| {
                    if let Some(shown) = &mut this.shown {
                        shown.keys = found.iter().map(|person| person.as_ref().map(standing)).collect();
                        cx.notify();
                    }
                })
                .ok();
            });
            Shown {
                kept,
                keys,
                _reading: reading,
            }
        });
        if self.shown.is_none() && self.form.is_none() {
            self.reading = false;
        }
        cx.notify();
    }

    fn open_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.is_some() {
            self.reading = theme::one_pane(window);
            self.sheet.focus(window, cx);
            cx.notify();
        }
    }

    /// One step back, as Esc asks: out of the form, from the sheet to the list, out of a search, and then
    /// back to the mail.
    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.take().is_some() {
            self.reading &= self.shown.is_some();
        } else if self.reading {
            self.reading = false;
        } else if !self.search.read(cx).value().is_empty() {
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            self.reload(None, window, cx);
        } else if self.sheet.contains_focused(window, cx) {
            self.list.update(cx, |list, cx| list.focus(window, cx));
            return;
        } else {
            return cx.emit(ContactsEvent::Close);
        }
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Opens the form for a new contact.
    pub(crate) fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(None, window, cx);
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kept = self.shown.as_ref().map(|shown| shown.kept.clone());
        if kept.is_some() {
            self.open_form(kept, window, cx);
        }
    }

    fn open_form(&mut self, edited: Option<KeptContact>, window: &mut Window, cx: &mut Context<Self>) {
        let contact = edited.as_ref().map_or_default(|kept| kept.contact.clone());
        let notes = cx.new(|cx| TextareaState::new(window, cx).default_value(contact.notes));
        let mut events = Vec::new();
        let [name, phone, organisation] = [contact.name, contact.phone, contact.organisation]
            .map(|value| Self::field(value, &mut events, window, cx));
        let mut emails = contact.emails;
        if emails.is_empty() {
            emails.push(String::new());
        }
        let emails = emails.into_iter();
        let emails = emails
            .map(|email| Self::field(email, &mut events, window, cx))
            .collect();
        name.update(cx, |name, cx| name.focus(window, cx));
        self.form = Some(Form {
            edited,
            name,
            emails,
            phone,
            organisation,
            notes,
            failed: None,
            events,
        });
        self.reading = theme::one_pane(window);
        cx.notify();
    }

    /// A field of the form on one line, in which Return saves the contact.
    fn field(
        value: String,
        events: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let field = cx.new(|cx| InputState::new(window, cx).default_value(value));
        events.push(cx.subscribe_in(
            &field,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                InputEvent::Change => {}
            },
        ));
        field
    }

    fn add_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut events = Vec::new();
        let field = Self::field(String::new(), &mut events, window, cx);
        if let Some(form) = &mut self.form {
            field.update(cx, |field, cx| field.focus(window, cx));
            form.emails.push(field);
            form.events.extend(events);
            cx.notify();
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let line = |field: &Entity<InputState>| one_line(&field.read(cx).value());
        let mut contact = BookContact {
            name: line(&form.name),
            emails: Vec::new(),
            phone: line(&form.phone),
            organisation: line(&form.organisation),
            notes: form.notes.read(cx).value().trim().to_owned(),
        };
        let mut wrong = None;
        for email in form.emails.iter().map(line).filter(|email| !email.is_empty()) {
            if !is_valid_email(&email) {
                wrong.get_or_insert(text!("address_book.no_address", typed = email));
            } else if !contact.emails.iter().any(|had| had.eq_ignore_ascii_case(&email)) {
                contact.emails.push(email);
            }
        }
        if contact == BookContact::default() {
            wrong.get_or_insert(text!("address_book.nothing_typed"));
        }
        let saved = match wrong {
            Some(wrong) => Err(wrong),
            None => self
                .mail
                .update(cx, |mail, cx| {
                    mail.save_contact(form.edited.as_ref(), &contact, cx)
                })
                .map_err(SharedString::from),
        };
        match saved {
            Ok(id) => {
                self.form = None;
                self.reload(Some(id), window, cx);
                self.sheet.focus(window, cx);
            }
            Err(failed) => {
                if let Some(form) = &mut self.form {
                    form.failed = Some(failed);
                }
            }
        }
        cx.notify();
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kept) = self.shown.as_ref().map(|shown| shown.kept.clone()) else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let name = SharedString::from(kept.contact.called().to_owned());
        let warning = match kept.account {
            Some(_) => text!("address_book.delete_synced"),
            None => text!("address_book.delete_kept_here"),
        };
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, name) = (this.clone(), name.clone());
            alert
                .title(text!("address_book.delete_title", name = name))
                .description(warning.clone())
                .ok_text(text!("address_book.delete"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let (this, name) = (this.clone(), name.clone());
                    window.defer(cx, move |window, cx| {
                        this.update(cx, |this, cx| this.delete(kept.id, &name, window, cx))
                            .ok();
                    });
                    true
                })
        });
    }

    fn delete(&mut self, id: ContactId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let deleted = self.mail.update(cx, |mail, cx| mail.delete_contact(id, cx));
        let said = match deleted {
            Ok(()) => text!("address_book.deleted", name = name),
            Err(error) => error.into(),
        };
        self.reading = false;
        self.reload(None, window, cx);
        self.list.update(cx, |list, cx| list.focus(window, cx));
        say(said, window, cx);
    }

    fn choose_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(text!("address_book.import_prompt")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths = match picked.await {
                Ok(Ok(Some(paths))) => Ok(paths),
                Ok(Err(error)) => Err(error.to_string()),
                Ok(Ok(None)) | Err(_) => return,
            };
            let said = match paths {
                Ok(paths) => match this.update(cx, |this, cx| this.import(paths, cx)) {
                    Ok(importing) => importing.await,
                    Err(_) => return,
                },
                Err(error) => text!("address_book.not_imported", why = error),
            };
            cx.update(|window, cx| say(said, window, cx)).ok();
        })
        .detach();
    }

    /// Adds the contacts of the `.vcf` files at `paths`, and says what came in.
    fn import(&self, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Task<SharedString> {
        let importing = self.mail.update(cx, |mail, cx| mail.import_contacts(paths, cx));
        cx.spawn(async move |_, _| match importing.await {
            Ok(came) => imported(came),
            Err(error) => text!("address_book.not_imported", why = error),
        })
    }

    /// Asks where to save `contact`, or all of them, and writes them there.
    fn export(&self, contact: Option<&KeptContact>, window: &mut Window, cx: &mut Context<Self>) {
        let name = match contact {
            Some(kept) => sanitize_filename(kept.contact.called()),
            None => text!("address_book.title").to_string(),
        };
        let chosen = cx.prompt_for_new_path(&download_dir(), Some(&format!("{name}.vcf")));
        let id = contact.map(|kept| kept.id);
        cx.spawn_in(window, async move |this, cx| {
            let to = match chosen.await {
                Ok(Ok(Some(to))) => Ok(to),
                Ok(Err(error)) => Err(error.to_string()),
                Ok(Ok(None)) | Err(_) => return,
            };
            let written = match to {
                Ok(to) => {
                    let name = to.file_name().unwrap_or_default().display().to_string();
                    let writing = this.update(cx, |this, cx| {
                        this.mail.update(cx, |mail, cx| mail.export_contacts(id, to, cx))
                    });
                    let Ok(writing) = writing else { return };
                    writing.await.map(|()| name)
                }
                Err(error) => Err(error),
            };
            let said = match written {
                Ok(name) => text!("address_book.exported", file = name),
                Err(error) => text!("address_book.not_exported", why = error),
            };
            cx.update(|window, cx| say(said, window, cx)).ok();
        })
        .detach();
    }

    fn sync_now(&mut self, cx: &mut Context<Self>) {
        self.mail.update(cx, |mail, cx| {
            for account in mail.syncs_contacts() {
                mail.sync_contacts_of(account, cx);
            }
        });
    }

    /// What the user picks from the `⋯` of the list.
    fn list_menu(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.weak_entity();
        let syncs = !self.mail.read(cx).syncs_contacts().is_empty();
        let none = self.list.read(cx).delegate().rows.is_empty();
        move |menu, _, _| {
            let item = |label: SharedString, run: Act| {
                let this = this.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| run(this, window, cx)).ok();
                })
            };
            menu.item(item(text!("address_book.import"), Self::choose_import))
                .when(!none, |menu| {
                    menu.item(item(text!("address_book.export_all"), |this, window, cx| {
                        this.export(None, window, cx);
                    }))
                })
                .when(syncs, |menu| {
                    menu.separator()
                        .item(item(text!("address_book.sync_now"), |this, _, cx| {
                            this.sync_now(cx);
                        }))
                })
        }
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let count = self.list.read(cx).delegate().rows.len();
        let syncing = {
            let mail = self.mail.read(cx);
            let mut accounts = mail.accounts().iter();
            accounts.any(|state| mail.contacts_sync().running(state.account.id))
        };
        let status = match syncing {
            true => text!("address_book.syncing"),
            false if count == 0 => SharedString::default(),
            false => plural!("address_book.count", count),
        };
        let add = Button::new("new-contact")
            .ghost()
            .size(theme::control_height())
            .icon(Icon::new(IconName::Plus))
            .accessibility_label(text!("address_book.new"))
            .hint(Hint::new(text!("address_book.new")), cx)
            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)));
        let more = Button::new("contacts-options")
            .ghost()
            .size(theme::control_height())
            .icon(Icon::new(IconName::Ellipsis))
            .accessibility_label(text!("address_book.options"))
            .hint(Hint::new(text!("address_book.options")), cx)
            .dropdown_menu_with_anchor(Anchor::TopRight, self.list_menu(cx));
        h_flex()
            .flex_shrink_0()
            .items_start()
            .h(theme::list_header_height())
            .pt(space.md)
            .pl(theme::list_text_inset())
            .pr(space.sm)
            .gap(space.xs)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_role(TextRole::PaneTitle)
                            .truncate()
                            .child(text!("address_book.title")),
                    )
                    .child(
                        div()
                            .id("contacts-status")
                            .test_support()
                            .aria_label(status.clone())
                            .text_role(TextRole::Chrome)
                            .tabular_figures()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(status),
                    ),
            )
            .child(h_flex().flex_shrink_0().mt(-space.xs).child(add).child(more))
    }

    /// The first account whose contacts don't sync, with why and the way to try again.
    fn render_strip(&self, cx: &Context<Self>) -> Option<SyncStrip> {
        let mail = self.mail.read(cx);
        let (state, error) = mail
            .accounts()
            .iter()
            .find_map(|state| Some((state, mail.contacts_sync().failed(state.account.id)?)))?;
        let account = state.account.id;
        let again = Button::new("contacts-try-again")
            .label(text!("address_book.try_again"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.mail
                    .update(cx, |mail, cx| mail.sync_contacts_of(account, cx));
            }));
        let detail = paragraph(&[
            text!("address_book.not_synced", account = state.label()),
            reason(error),
        ]);
        let strip = match error {
            Error::Unreachable => SyncStrip::offline(text!("address_book.offline"), again),
            _ => SyncStrip::stopped(reason(error), again),
        };
        Some(strip.detail(Some(detail)))
    }

    fn render_list(&self, one_pane: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let none = self.list.read(cx).delegate().rows.is_empty();
        let searching = !self.search.read(cx).value().is_empty();
        let width = theme::message_list_width(self.mail.read(cx).settings().list_width);
        let find = Input::new(&self.search)
            .min_h(theme::control_height())
            .rounded(theme::field_radius())
            .bg(theme.muted)
            .border_color(theme.transparent)
            .prefix(
                Icon::new(IconName::Search)
                    .small()
                    .text_color(theme.muted_foreground),
            )
            .aria_label(text!("address_book.search"));
        v_flex()
            .id("contacts-column")
            .test_support()
            .map(|column| match one_pane {
                true => column.flex_1().min_w_0(),
                false => column.w(width).flex_shrink_0(),
            })
            .child(self.render_header(cx))
            .when(!none || searching, |column| {
                column.child(
                    div()
                        .id("contacts-search")
                        .test_support()
                        .flex_shrink_0()
                        .px(space.sm)
                        .pb(space.sm)
                        .child(find),
                )
            })
            .children(self.render_strip(cx))
            .child(
                div()
                    .key_context(LIST_KEY_CONTEXT)
                    .flex_1()
                    .min_h_0()
                    .map(|body| match (none, searching) {
                        (false, _) => body.child(
                            List::new(&self.list)
                                .size_full()
                                .px(theme::list_gutter())
                                .pb(theme::list_gutter()),
                        ),
                        (true, true) => body.track_focus(&self.list.focus_handle(cx)).child(
                            muted_line(text!("address_book.no_match"), cx)
                                .id("contacts-no-match")
                                .test_support()
                                .aria_label(text!("address_book.no_match"))
                                .px(theme::list_text_inset())
                                .py(space.sm),
                        ),
                        (true, false) => body
                            .track_focus(&self.list.focus_handle(cx))
                            .when(one_pane, |body| body.child(Self::render_empty(true, cx))),
                    }),
            )
    }

    fn render_empty(narrow: bool, cx: &Context<Self>) -> QuietPage {
        QuietPage::new(Quiet::Contacts, theme::quiet_inbox(narrow)).actions([
            small_button("first-contact", text!("address_book.new"), cx)
                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            small_button("first-import", text!("address_book.import"), cx)
                .on_click(cx.listener(|this, _, window, cx| this.choose_import(window, cx))),
        ])
    }

    fn render_sheet(&self, one_pane: bool, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let content = match (&self.form, &self.shown) {
            (Some(form), _) => self.render_form(form, window, cx),
            (None, Some(shown)) => self.render_contact(shown, cx),
            (None, None) if self.search.read(cx).value().is_empty() => {
                return Self::render_empty(false, cx).into_any_element();
            }
            (None, None) => return div().into_any_element(),
        };
        let back = one_pane.then(|| {
            h_flex().px(space.sm).pt(space.sm).child(
                Button::new("back-to-contacts")
                    .ghost()
                    .h(theme::control_height())
                    .px(space.sm)
                    .icon(Icon::new(IconName::ArrowLeft))
                    .label(text!("address_book.title"))
                    .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
            )
        });
        let column = |part: Div| {
            part.w_full()
                .max_w(theme::reader_column_width())
                .px(theme::reader_inset())
        };
        // Under the fields, and in view however far they reach.
        let end = self.form.as_ref().map(|form| {
            column(Self::render_form_end(form, cx))
                .flex_shrink_0()
                .pt(space.lg)
                .pb(space.xl)
        });
        v_flex()
            .id("contact-sheet")
            .test_support()
            .track_focus(&self.sheet)
            .size_full()
            .children(back)
            .child(
                div()
                    .id("contact-body")
                    .map(|body| match end {
                        Some(_) => body.flex_initial(),
                        None => body.flex_1(),
                    })
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        column(content)
                            .when(end.is_none(), |content| content.pb(space.xxl))
                            .pt(if one_pane {
                                space.md
                            } else {
                                theme::reader_inset().to_pixels(window.rem_size())
                            })
                            .gap(space.xl),
                    ),
            )
            .children(end)
            .into_any_element()
    }

    fn render_contact(&self, shown: &Shown, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let KeptContact { account, contact, .. } = &shown.kept;
        let name = SharedString::from(contact.called().to_owned());
        let address = contact.emails.first().map_or("", String::as_str);
        let organisation = Some(&contact.organisation)
            .filter(|organisation| !organisation.is_empty() && **organisation != *name)
            .cloned();
        let quiet = |id: &'static str, icon, label: SharedString| {
            Button::new(id)
                .ghost()
                .size(theme::control_height())
                .icon(Icon::new(icon))
                .accessibility_label(label.clone())
                .hint(Hint::new(label), cx)
        };
        let export = quiet("export-contact", IconName::Download, text!("address_book.export")).on_click(
            cx.listener(|this, _, window, cx| {
                let kept = this.shown.as_ref().map(|shown| shown.kept.clone());
                this.export(kept.as_ref(), window, cx);
            }),
        );
        let delete = quiet("delete-contact", IconName::Trash, text!("address_book.delete"))
            .on_click(cx.listener(|this, _, window, cx| this.confirm_delete(window, cx)));
        let edit = small_button("edit-contact", text!("address_book.edit"), cx)
            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)));
        let head = h_flex()
            .w_full()
            .gap(space.lg)
            .child(
                Avatar::of_sender(&name, address)
                    .large(theme::accounts::settings_photo(), TextRole::StepTitle),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space.xs)
                    .child(
                        div()
                            .id("contact-name")
                            .test_support()
                            .aria_label(name.clone())
                            .text_role(TextRole::Subject)
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(name.clone()),
                    )
                    .children(organisation.map(|organisation| {
                        div()
                            .text_role(TextRole::List)
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(organisation)
                    })),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(space.xs)
                    .child(export)
                    .child(delete)
                    .child(edit.ml(space.xs)),
            );
        let emails = contact.emails.iter().enumerate().map(|(at, email)| {
            let to = Address {
                name: Some(contact.name.clone()).filter(|name| !name.is_empty()),
                email: email.clone(),
            };
            let write = small_button(format!("write-{email}"), text!("address_book.write"), cx)
                .accessibility_label(text!("address_book.write_to", address = email))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ContactsEvent::Write(to.clone()))));
            let row = Row::new(email.clone()).control(write);
            match shown.keys.get(at) {
                Some(Some(key)) => row.note(key_line(at, key, cx)),
                _ => row,
            }
        });
        let fact = |title: SharedString, id: &'static str, value: &str| {
            let value = SharedString::from(value.to_owned());
            (!value.is_empty()).then(|| {
                Group::new(title).child(
                    div()
                        .id(id)
                        .test_support()
                        .aria_label(value.clone())
                        .text_role(TextRole::List)
                        .child(value),
                )
            })
        };
        let kept = match account.and_then(|account| self.server(account, cx)) {
            Some(server) => text!("address_book.synced_with", server = server),
            None => text!("address_book.kept_here"),
        };
        v_flex()
            .child(head)
            .children((!contact.emails.is_empty()).then(|| {
                Group::new(plural!("address_book.email", contact.emails.len())).child(rows(emails, cx))
            }))
            .children(fact(text!("address_book.phone"), "contact-phone", &contact.phone))
            .children(fact(text!("address_book.notes"), "contact-notes", &contact.notes))
            .child(
                muted_line(kept.clone(), cx)
                    .id("contact-kept")
                    .test_support()
                    .aria_label(kept),
            )
    }

    /// The host of the server `account`'s contacts sync with.
    fn server(&self, account: engine::AccountId, cx: &App) -> Option<String> {
        server_name(&self.mail.read(cx).store().contacts_server(account).ok()??)
    }

    fn render_form(&self, form: &Form, window: &Window, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let title = match form.edited {
            Some(_) => text!("address_book.edit_title"),
            None => text!("address_book.new"),
        };
        let wrong = |field: &Entity<InputState>| {
            let typed = one_line(&field.read(cx).value());
            form.failed.is_some() && !typed.is_empty() && !is_valid_email(&typed)
        };
        let field = |id: SharedString, label: SharedString, state: &Entity<InputState>, wrong: bool| {
            div()
                .id(id)
                .test_support()
                .w_full()
                .child(page_field(state, false, wrong, window, cx).aria_label(label))
        };
        let single = |id: &'static str, label: SharedString, state: &Entity<InputState>| {
            labelled_field(label.clone(), false, field(id.into(), label, state, false), cx)
        };
        let emails = form.emails.iter().enumerate().map(|(at, state)| {
            let label = text!("address_book.address_field");
            field(
                format!("contact-field-email-{at}").into(),
                label,
                state,
                wrong(state),
            )
        });
        let another = Button::new("another-address")
            .ghost()
            .h(theme::control_height())
            .px(space.sm)
            .icon(Icon::new(IconName::Plus))
            .label(text!("address_book.another_address"))
            .on_click(cx.listener(|this, _, window, cx| this.add_address(window, cx)));
        let notes = div()
            .id("contact-field-notes")
            .test_support()
            .w_full()
            .h(theme::signature_height())
            .child(
                Textarea::new(&form.notes)
                    .h_full()
                    .aria_label(text!("address_book.notes")),
            );
        v_flex()
            .child(
                div()
                    .id("contact-form-title")
                    .test_support()
                    .aria_label(title.clone())
                    .text_role(TextRole::Subject)
                    .child(title),
            )
            .child(
                v_flex()
                    .w_full()
                    .max_w(theme::step_content_width())
                    .gap(space.lg)
                    .child(single(
                        "contact-field-name",
                        text!("address_book.name"),
                        &form.name,
                    ))
                    .child(labelled_field(
                        plural!("address_book.email", form.emails.len()),
                        false,
                        v_flex()
                            .w_full()
                            .gap(space.sm)
                            .children(emails)
                            .child(h_flex().child(another)),
                        cx,
                    ))
                    .child(single(
                        "contact-field-phone",
                        text!("address_book.phone"),
                        &form.phone,
                    ))
                    .child(single(
                        "contact-field-organisation",
                        text!("address_book.organisation"),
                        &form.organisation,
                    ))
                    .child(labelled_field(text!("address_book.notes"), false, notes, cx)),
            )
    }

    /// What went wrong with the form, over its buttons.
    fn render_form_end(form: &Form, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        v_flex()
            .gap(space.lg)
            .children(form.failed.clone().map(|failed| {
                error_line(failed.clone(), cx)
                    .id("contact-failed")
                    .test_support()
                    .aria_label(failed)
            }))
            .child(
                h_flex()
                    .gap(space.sm)
                    .child(
                        page_button("save-contact", text!("dialog.save"), false, cx)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        page_cancel("cancel-contact", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                    ),
            )
    }
}

impl Render for ContactsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let one_pane = theme::one_pane(window);
        let open = self.reading || self.form.is_some();
        h_flex()
            .id("contacts")
            .test_support()
            .size_full()
            .items_stretch()
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search.update(cx, |search, cx| search.focus(window, cx));
            }))
            .when(!one_pane || !open, |screen| {
                screen.child(self.render_list(one_pane, cx))
            })
            .when(!one_pane || open, |screen| {
                screen.child(
                    sheet(cx.theme().border, cx)
                        .when(!one_pane, |sheet| sheet.ml(theme::list_gutter()))
                        .child(self.render_sheet(one_pane, window, cx)),
                )
            })
    }
}

fn say(said: SharedString, window: &mut Window, cx: &mut App) {
    let toast = status_toast(window, said, cx);
    window.push_notification(toast, cx);
}

/// How it stands with the key of an address, under it.
fn key_line(at: usize, key: &Standing, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let words = text!("address_book.key", state = &key.words);
    h_flex()
        .id(("contact-key", at))
        .test_support()
        .aria_label(words.clone())
        .gap(theme.spacing_tokens().xs)
        .when(key.needs, |line| line.text_color(theme.foreground))
        .children(key.icon.map(|icon| Icon::new(icon).small()))
        .child(words)
}

/// What came of an import, a sentence for each thing it did.
fn imported(came: BookImport) -> SharedString {
    let mut said = Vec::new();
    if came.added > 0 {
        said.push(plural!("address_book.added", came.added));
    }
    if came.updated > 0 {
        said.push(plural!("address_book.updated", came.updated));
    }
    if said.is_empty() {
        said.push(match came.had {
            0 => text!("address_book.nothing_found"),
            _ => text!("address_book.nothing_new"),
        });
    }
    paragraph(&said).into()
}

/// The host in the `url` of a server.
pub(crate) fn server_name(url: &str) -> Option<String> {
    let host = url.split("://").nth(1)?.split('/').next()?;
    Some(host.to_owned())
}

/// Why contacts don't sync, in a sentence.
pub(crate) fn reason(error: &Error) -> SharedString {
    match error {
        Error::Address => text!("address_book.error.address"),
        Error::SignIn => text!("address_book.error.sign_in"),
        Error::Refused => text!("address_book.error.refused"),
        Error::Unreachable => text!("address_book.error.unreachable"),
        Error::Elsewhere(url) => {
            text!(
                "address_book.error.elsewhere",
                server = server_name(url).unwrap_or_default()
            )
        }
        Error::NoBook => text!("address_book.error.no_book"),
        Error::Status(status) => text!("address_book.error.status", status = status),
        Error::Incomplete => text!("address_book.error.incomplete"),
        Error::Keyring(error) => said(error).into(),
        Error::Store(error) => said(error).into(),
    }
}

#[cfg(test)]
mod tests;
