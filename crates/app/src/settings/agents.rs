//! Settings › Agents: what agents connected through MCP can do now, how far they may go with each
//! account, whom they may write to, and every call they made (ADR-0008).

use std::cell::Cell;
use std::rc::Rc;
use std::time::SystemTime;

use engine::{AccountId, AgentAccess, AgentTool, Mailbox, ToolAccess, is_valid_email};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Table, TableCell, TableHead, TableRow};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, Role, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText,
    Task, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};

use super::controls::{Choice, Group, Row, done, labelled, radios, reveal, rows};
use super::{Area, SettingsEvent, SettingsScreen};
use crate::agents::{self, Activity, LATELY, LOG_PAGE, folder_label, in_a_row};
use crate::components::{Avatar, muted_line, small_button};
use crate::mail::AccountState;
use crate::texts::paragraph;
use crate::theme::{self, StyledText as _, TextRole};
use crate::update::Install;

/// The control that keeps the addresses agents may write to.
const RECIPIENTS: &str = "agents-recipients";

/// The columns after an account's name, with the ids of their cells.
fn columns() -> [(&'static str, SharedString); 4] {
    [
        ("read", text!("agents.column.read")),
        ("draft", text!("agents.column.draft")),
        ("send", text!("agents.column.send")),
        ("change", text!("agents.column.change")),
    ]
}

/// The activity log as Agents shows it: `Lately`, or a page of `Show everything`.
#[derive(Default)]
pub(super) struct Log {
    /// The page shown, once read.
    lines: Option<Vec<Activity>>,
    /// Where the calls older than the page start, if there are any.
    older: Option<u64>,
    /// `Show everything`: where each page from the newest to the one shown starts. Empty: `Lately`.
    pages: Vec<Option<u64>>,
    /// The state of the log when it was last read.
    stamp: (u64, Option<u64>),
    reading: Option<Task<()>>,
    /// The last read failed, so there is no page to show.
    failed: bool,
}

/// A higher level picked for an account, which counts only once the user allows it.
pub(super) struct Widening {
    account: AccountId,
    level: AgentAccess,
    /// Whether what it adds, which stands under the levels, was scrolled into view.
    in_view: Rc<Cell<bool>>,
}

impl SettingsScreen {
    pub(super) fn agents(&mut self, cx: &Context<Self>) -> Vec<Group> {
        let mail = self.mail.read(cx);
        for state in mail.accounts() {
            self.rows
                .entry(state.account.id)
                .or_insert_with(|| cx.focus_handle());
        }
        let enabled = mail.settings().agents.enabled;
        let card = Group::default()
            .child(self.agents_now(cx))
            .children(self.waiting_strip(cx))
            .children((!enabled).then(|| sample_card(cx)));
        vec![
            card,
            self.agents_accounts(cx),
            self.allowlist(cx),
            self.lately(cx),
            self.connect_group(cx),
        ]
    }

    /// The card that says what agents can do, with the switch that lets them in, or while they are
    /// out the button that does.
    fn agents_now(&self, cx: &Context<Self>) -> Div {
        const SWITCH: &str = "agents-enabled";
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let mail = self.mail.read(cx);
        let agents = &mail.settings().agents;
        let enabled = agents.enabled;
        let accounts: Vec<_> = mail.accounts().iter().map(|state| state.account.id).collect();
        let now = agents::what_agents_can_do(agents, &accounts);
        let strong = now
            .strong
            .into_iter()
            .map(|part| (part, FontWeight::SEMIBOLD.into()));
        let switch = enabled.then(|| {
            self.toggle(
                SWITCH,
                true,
                true,
                |settings, on| settings.agents.enabled = on,
                cx,
            )
            .accessibility_label(text!("agents.let_in"))
        });
        let let_in = (!enabled).then(|| {
            h_flex().pt(space.md).child(
                Button::new(SWITCH)
                    .primary()
                    .label(text!("agents.let_in"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save(SWITCH, |settings| settings.agents.enabled = true, cx);
                    })),
            )
        });
        h_flex()
            .w_full()
            .items_start()
            .gap(space.xl)
            .px(space.xl)
            .py(space.lg + space.xs)
            .rounded(theme::sheet_radius())
            .bg(theme.muted)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("agents-now")
                            .test_support()
                            .aria_label(now.text.clone())
                            .text_role(TextRole::Lead)
                            .child(StyledText::new(now.text).with_highlights(strong)),
                    )
                    .children(let_in)
                    .children(self.failed(SWITCH, cx)),
            )
            .children(switch.map(|switch| {
                h_flex()
                    .flex_shrink_0()
                    .h(TextRole::Lead.line_height())
                    .child(switch)
            }))
    }

    /// The message an agent waits to send, said under the card; only its approval card, which
    /// `Read it` opens, can send it.
    fn waiting_strip(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let mail = self.mail.read(cx);
        let (send, draft) = mail.pending_agent_send()?;
        let waiting = mail.store().agent_sends_waiting().unwrap_or(1);
        let words = SharedString::from(agents::waiting_words(send, draft, waiting));
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        Some(
            h_flex()
                .id("agents-waiting")
                .role(Role::Status)
                .aria_label(words.clone())
                .test_support()
                .w_full()
                .px(space.md)
                .py(space.sm)
                .gap(space.md)
                .rounded(theme::accounts::note_radius())
                .bg(theme::selected_fill(theme))
                .child(Icon::new(IconName::Bot).flex_shrink_0().text_color(theme.primary))
                .child(div().flex_1().min_w_0().text_role(TextRole::List).child(words))
                .child(
                    Button::new("agents-read-send")
                        .primary()
                        .flex_shrink_0()
                        .label(text!("agents.read_it"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ReadAgentSend))),
                ),
        )
    }

    /// Where what they read goes, and a row for each account with how far agents may go.
    fn agents_accounts(&self, cx: &Context<Self>) -> Group {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let goes = div()
            .id("agents-where-mail-goes")
            .aria_label(text!("agents.where_mail_goes"))
            .max_w(theme::accounts::settings_note_width())
            .text_role(TextRole::Chrome)
            .child(text!("agents.where_mail_goes"))
            .test_support();
        let accounts = self.mail.read(cx).accounts();
        let group = Group::default().child(goes);
        if accounts.is_empty() {
            return group.child(muted_line(text!("agents.no_accounts"), cx));
        }
        let head = |column: usize, key: &str, name: SharedString| {
            TableHead::new(SharedString::from(format!("agents-column-{key}")), column)
                .aria_label(name.clone())
                .child(muted_line(name, cx).min_w_0())
        };
        let columns = h_flex().children(
            columns()
                .into_iter()
                .enumerate()
                .zip(theme::agents_columns())
                .map(|((at, (key, name)), width)| {
                    head(at + 2, key, name)
                        .w(width)
                        .flex()
                        .justify_center()
                        .text_center()
                }),
        );
        let above_chevrons = div().w(TextRole::List.size());
        let heads = TableRow::new("agents-columns", 1)
            .flex()
            .w_full()
            .gap(space.lg)
            .pb(space.sm)
            .border_b_1()
            .border_color(theme.border)
            .child(head(1, "account", text!("accounts.title")).flex_1())
            .child(columns)
            .child(above_chevrons);
        let listed = accounts.iter().map(|state| self.agents_account(state, cx));
        group.child(
            Table::new("agents-accounts")
                .accessibility_label(text!("agents.table"))
                .w_full()
                .child(heads)
                .child(rows(listed, cx)),
        )
    }

    /// How far agents may go with one account, at a glance, and open, to change.
    fn agents_account(&self, state: &AccountState, cx: &Context<Self>) -> Row {
        let theme = cx.theme();
        let mail = self.mail.read(cx);
        let agents = &mail.settings().agents;
        let id = state.account.id;
        let row = SharedString::from(format!("agents-account-{}", id.0));
        let open = self.opened.as_ref() == Some(&row);
        let shows_more = agents
            .mailboxes
            .iter()
            .any(|kept| kept.account == id && kept.visible);
        let folders: Vec<Mailbox> = match open || shows_more {
            true => mail.store().mailboxes(id).unwrap_or_default(),
            false => Vec::new(),
        }
        .into_iter()
        .map(|(_, mailbox)| mailbox)
        .collect();
        let shown: Vec<String> = folders
            .iter()
            .filter(|folder| agents::hidden_at_first(folder))
            .filter(|folder| agents.shows_mailbox(id, &folder.name, folder.purpose()))
            .map(folder_label)
            .collect();
        let allowed = [
            agents.allows(id, AgentAccess::Read),
            agents.allows(id, AgentAccess::Draft),
            agents.allows(id, AgentAccess::Send),
            AgentTool::ALL.iter().any(|&tool| agents.allows_tool(id, tool)),
        ];
        let cells = columns()
            .into_iter()
            .zip(theme::agents_columns())
            .zip(allowed)
            .enumerate()
            .map(|(at, (((key, name), width), allowed))| {
                let (icon, colour, said) = match allowed {
                    true => (
                        IconName::Check,
                        theme.primary,
                        text!("agents.column_allowed", column = name),
                    ),
                    false => (
                        IconName::Minus,
                        theme.muted_foreground,
                        text!("agents.column_not_allowed", column = name),
                    ),
                };
                TableCell::new(SharedString::from(format!("agents-{key}-{}", id.0)), at + 2)
                    .aria_label(said)
                    .w(width)
                    .flex()
                    .justify_center()
                    .child(Icon::new(icon).with_size(Size::Medium).text_color(colour))
            });
        let words = SharedString::from(agents::account_words(agents, id, &shown));
        let (this, opening) = (cx.weak_entity(), row.clone());
        Row::new(state.label())
            .lead(
                Avatar::new(&state.title(), &state.email())
                    .photo(state.photo.clone())
                    .diameter(theme::agents_avatar()),
            )
            .note(
                div()
                    .id(SharedString::from(format!("agents-words-{}", id.0)))
                    .aria_label(words.clone())
                    .child(words)
                    .test_support(),
            )
            .cells(h_flex().children(cells))
            .opens(
                row,
                open.then(|| self.agents_choices(state, &folders, &shown, cx)),
                move |open, _, _, cx| {
                    this.update(cx, |this, cx| {
                        this.opened = open.then(|| opening.clone());
                        (this.widening, this.extras_open) = (None, false);
                        cx.notify();
                    })
                    .ok();
                },
            )
            .focus(self.rows.get(&id))
    }

    /// The levels of an open account, what a higher one picked would add, and what no level allows.
    fn agents_choices(
        &self,
        state: &AccountState,
        folders: &[Mailbox],
        shown: &[String],
        cx: &Context<Self>,
    ) -> Div {
        let space = cx.theme().spacing_tokens();
        let agents = &self.mail.read(cx).settings().agents;
        let id = state.account.id;
        let control = SharedString::from(level_control(id));
        let access = agents.access(id);
        let widening = self.widening.as_ref().filter(|widening| widening.account == id);
        let picked = widening.map_or(access, |widening| widening.level);
        let choices = AgentAccess::ALL.iter().map(|&level| {
            Choice::new(
                format!("{control}-{}", level.key()),
                agents::level_name(agents, id, level),
                agents::level_line(agents, id, level, shown),
            )
        });
        let choose = cx.listener(move |this, &at: &usize, _, cx| {
            if let Some(&level) = AgentAccess::ALL.get(at) {
                this.choose_access(id, level, cx);
            }
        });
        v_flex()
            .w_full()
            .pl(theme::agents_indent())
            .pt(space.sm)
            .gap(space.lg)
            .child(
                radios(
                    control.clone(),
                    choices,
                    AgentAccess::ALL.iter().position(|&level| level == picked),
                    Rc::new(move |at, window, cx| choose(&at, window, cx)),
                    cx,
                )
                .flex_none(),
            )
            .children(self.failed(&control, cx))
            .children(widening.map(|widening| self.widening_strip(widening, state, cx)))
            .children((access > AgentAccess::Nothing).then(|| self.agents_extras(id, folders, cx)))
    }

    /// Saves a level below the one `account` has. A higher one waits for [`Self::allow_widening`].
    fn choose_access(&mut self, account: AccountId, level: AgentAccess, cx: &mut Context<Self>) {
        let access = self.mail.read(cx).settings().agents.access(account);
        self.widening = (level > access).then(|| Widening {
            account,
            level,
            in_view: Rc::default(),
        });
        if level < access {
            self.save_access(account, level, cx);
        }
        cx.notify();
    }

    fn save_access(&mut self, account: AccountId, level: AgentAccess, cx: &mut Context<Self>) {
        self.save(
            level_control(account),
            |settings| settings.agents.set_access(account, level),
            cx,
        );
    }

    /// Drops the higher level that waits, if one does, with the focus back on its account.
    pub(super) fn cancel_widening(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(widening) = self.widening.take() else {
            return false;
        };
        self.focus_account(widening.account, window, cx);
        cx.notify();
        true
    }

    fn focus_account(&self, account: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(&account) {
            row.focus(window, cx);
        }
    }

    /// Gives the account the higher level that waits, once the user agreed to let agents see it.
    fn allow_widening(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&Widening { account, level, .. }) = self.widening.as_ref() else {
            return;
        };
        // The buttons leave with the strip, and a dialog gives the focus back to where it was.
        self.focus_account(account, window, cx);
        let agreed = &self.mail.read(cx).settings().agents.agreed_accounts;
        if agreed.contains(&account) {
            self.widening = None;
            self.save_access(account, level, cx);
        } else {
            self.ask_to_show(account, level, label, window, cx);
        }
    }

    /// What the level picked adds, with the button that allows it.
    fn widening_strip(
        &self,
        widening: &Widening,
        state: &AccountState,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let agents = &self.mail.read(cx).settings().agents;
        let adds = agents::widening(agents, agents.access(widening.account), widening.level);
        let adds = SharedString::from(adds);
        let label = state.label();
        h_flex()
            .id("agents-widening")
            .role(Role::Status)
            .aria_label(adds.clone())
            .test_support()
            .ml(-space.md)
            .px(space.md)
            .py(space.sm)
            .gap(space.md)
            .rounded(theme::accounts::note_radius())
            .bg(theme::selected_fill(theme))
            .relative()
            .child(reveal(&self.scroll, &widening.in_view, Rems::default(), cx))
            .child(
                Icon::new(IconName::Info)
                    .flex_shrink_0()
                    .text_color(theme.primary),
            )
            .child(div().flex_1().min_w_0().text_role(TextRole::List).child(adds))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(space.xs)
                    .child(
                        Button::new("agents-allow")
                            .primary()
                            .label(text!("agents.allow"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.allow_widening(&label, window, cx);
                            })),
                    )
                    .child(
                        Button::new("agents-cancel")
                            .ghost()
                            .label(text!("dialog.cancel"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_widening(window, cx);
                            })),
                    ),
            )
    }

    /// What no level allows, behind a button: the folders agents see, encrypted mail and changes.
    fn agents_extras(&self, id: AccountId, folders: &[Mailbox], cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let open = self.extras_open;
        let icon = match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let button = Button::new(SharedString::from(format!("agents-extras-{}", id.0)))
            .ghost()
            .ml(-space.sm)
            .px(space.sm)
            .icon(Icon::new(icon))
            .label(text!("agents.extras"))
            .text_color(theme.muted_foreground)
            .aria_expanded(open)
            .on_click(cx.listener(|this, _, _, cx| {
                this.extras_open = !this.extras_open;
                cx.notify();
            }));
        v_flex()
            .w_full()
            .gap(space.lg)
            .child(h_flex().child(button))
            .when(open, |extras| extras.children(self.extras(id, folders, cx)))
    }

    fn extras(&self, id: AccountId, folders: &[Mailbox], cx: &Context<Self>) -> [Div; 3] {
        let space = cx.theme().spacing_tokens();
        let agents = &self.mail.read(cx).settings().agents;
        let control = SharedString::from(format!("agents-folders-{}", id.0));
        let folder_boxes = folders.iter().map(|folder| {
            let shown = agents.shows_mailbox(id, &folder.name, folder.purpose());
            let (name, control) = (folder.name.clone(), control.clone());
            let checkbox = Checkbox::new(SharedString::from(format!("agents-folder-{}-{name}", id.0)))
                .label(folder_label(folder))
                .checked(shown)
                .on_click(cx.listener(move |this, &on: &bool, _, cx| {
                    this.save(
                        control.clone(),
                        |settings| settings.agents.show_mailbox(id, &name, on),
                        cx,
                    );
                }));
            let warning = (shown && agents::hidden_at_first(folder)).then(|| {
                muted_line(text!("agents.hostile"), cx)
                    .pl(space.xl)
                    .id(SharedString::from(format!(
                        "agents-hostile-{}-{}",
                        id.0, folder.name
                    )))
                    .aria_label(text!("agents.hostile"))
                    .test_support()
            });
            v_flex()
                .gap(space.xs)
                .child(checkbox)
                .children(warning)
                .into_any_element()
        });
        let folder_boxes = checkboxes(
            text!("agents.folders"),
            text!("agents.folders_note"),
            folder_boxes,
            cx,
        )
        .children(self.failed(&control, cx));
        let decrypt = self
            .switch_row(
                format!("agents-decrypt-{}", id.0),
                text!("agents.open_encrypted"),
                agents.decrypt_accounts.contains(&id),
                true,
                move |settings, on| settings.agents.allow_decryption(id, on),
                cx,
            )
            .note(
                div()
                    .id(("agents-decrypt-note", id.0))
                    .aria_label(text!("agents.decrypted"))
                    .child(text!("agents.decrypted"))
                    .test_support(),
            );
        let control = SharedString::from(format!("agents-tools-{}", id.0));
        let tool_boxes = AgentTool::ALL.iter().map(|&tool| {
            let control = control.clone();
            Checkbox::new(SharedString::from(format!("agents-tool-{}-{}", id.0, tool.key())))
                .label(tool_label(tool))
                .checked(agents.tools.contains(&ToolAccess { account: id, tool }))
                .on_click(cx.listener(move |this, &on: &bool, _, cx| {
                    this.save(
                        control.clone(),
                        |settings| settings.agents.allow_tool(id, tool, on),
                        cx,
                    );
                }))
                .into_any_element()
        });
        let explained = div()
            .id(("agents-changes", id.0))
            .aria_label(text!("agents.changes_note"))
            .child(text!("agents.changes_note"))
            .test_support();
        let changes = checkboxes(text!("agents.changes"), explained, tool_boxes, cx)
            .children(self.failed(&control, cx));
        [folder_boxes, div().w_full().child(decrypt), changes]
    }

    /// Asks whether agents may see `account`, naming what they would; only agreeing changes anything.
    fn ask_to_show(
        &self,
        account: AccountId,
        level: AgentAccess,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = text!("agents.let_see_question", label = label);
        let description = SharedString::from(self.what_agents_would_see(account, level, cx));
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(title.clone())
                .description(
                    div()
                        .id("agents-ask-what")
                        .aria_label(description.clone())
                        .child(description.clone())
                        .test_support(),
                )
                .ok_text(text!("agents.let_see"))
                .cancel_text(text!("dialog.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.widening = None;
                        this.save_access(account, level, cx);
                    })
                    .ok();
                    true
                })
        });
    }

    fn what_agents_would_see(&self, account: AccountId, level: AgentAccess, cx: &App) -> String {
        let mail = self.mail.read(cx);
        let mut agreed = mail.settings().agents.clone();
        agreed.enabled = true;
        agreed.set_access(account, level);
        let mailboxes = mail.store().mailboxes(account).unwrap_or_default();
        let hidden: Vec<String> = mailboxes
            .iter()
            .filter(|(_, mailbox)| !agreed.sees_mailbox(account, &mailbox.name, mailbox.purpose()))
            .map(|(_, mailbox)| folder_label(mailbox))
            .collect();
        let sees = match hidden.is_empty() {
            false => text!("agents.would_see.except", folders = in_a_row(&hidden)),
            // Before the first sync there are no folders to name, only the ones hidden by default.
            true if mailboxes.is_empty() => text!("agents.would_see.usual"),
            true => text!("agents.would_see.all"),
        };
        let encrypted = match agreed.decrypts(account) {
            true => text!("agents.would_see.decrypted"),
            false => text!("agents.would_see.encrypted"),
        };
        paragraph(&[sees, encrypted, text!("agents.where_mail_goes")])
    }

    /// The addresses agents may draft or send to (ADR-0008), which only the user adds or removes.
    fn allowlist(&self, cx: &Context<Self>) -> Group {
        let space = cx.theme().spacing_tokens();
        let recipients = &self.mail.read(cx).settings().agents.recipients;
        let add = h_flex()
            .w_full()
            .gap(space.sm)
            .child(
                div()
                    .id("agents-recipient-address")
                    .test_support()
                    .flex_1()
                    .child(Input::new(&self.allow).min_h(theme::form_control_height())),
            )
            .child(
                Button::new("agents-recipient-add")
                    .outline()
                    .label(text!("agents.add"))
                    .on_click(cx.listener(|this, _, window, cx| this.allow_recipient(window, cx))),
            );
        let list = match recipients.is_empty() {
            true => muted_line(text!("agents.writes_to_nobody"), cx),
            false => h_flex()
                .w_full()
                .flex_wrap()
                .gap(space.sm)
                .children(recipients.iter().map(|email| self.recipient_chip(email, cx))),
        };
        Group::new(text!("agents.people"))
            .note(text!("agents.people_note"))
            .child(list)
            .child(labelled(text!("agents.address"), add, cx).children(self.failed(RECIPIENTS, cx)))
    }

    fn recipient_chip(&self, email: &str, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let removed = email.to_owned();
        h_flex()
            .max_w_full()
            .h(theme::agents_chip_height())
            .pl(space.md)
            .pr(space.xs)
            .gap(space.xs)
            .rounded_full()
            .bg(theme.secondary)
            .text_role(TextRole::Chrome)
            .child(div().min_w_0().truncate().child(email.to_owned()))
            .child(
                Button::new(SharedString::from(format!("agents-recipient-{email}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Close))
                    .tooltip(text!("dialog.remove"))
                    .accessibility_label(text!("agents.remove_person", email = email))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.save(
                            RECIPIENTS,
                            |settings| settings.agents.allow_recipient(&removed, false),
                            cx,
                        );
                    })),
            )
    }

    /// Adds the address typed in to the agents' recipient allowlist.
    fn allow_recipient(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.allow.read(cx).value().trim().to_owned();
        if !is_valid_email(&email) {
            return;
        }
        let added = self.save(
            RECIPIENTS,
            |settings| settings.agents.allow_recipient(&email, true),
            cx,
        );
        if added {
            self.allow.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Reads the log again if Agents shows and the log or the send that waits has changed.
    pub(super) fn follow_log(&mut self, cx: &mut Context<Self>) {
        let read = self.log.lines.is_some() || self.log.reading.is_some();
        if self.area == Area::Agents && !(read && self.log.stamp == self.mail.read(cx).agent_stamp()) {
            self.read_log(cx);
        }
    }

    /// Reads the page of the log to show, off the UI thread.
    fn read_log(&mut self, cx: &mut Context<Self>) {
        let mail = self.mail.read(cx);
        self.log.stamp = mail.agent_stamp();
        let before = self.log.pages.last().copied().flatten();
        let limit = match self.log.pages.is_empty() {
            true => LATELY,
            false => LOG_PAGE,
        };
        let reading = mail.read_agent_activity(before, limit, cx);
        self.log.reading = Some(cx.spawn(async move |this, cx| {
            let read = reading.await;
            this.update(cx, |this, cx| {
                this.log.reading = None;
                match read {
                    Ok((lines, older)) => (this.log.lines, this.log.older) = (Some(lines), older),
                    // With no lines kept, the next change in mail reads it again.
                    Err(error) => {
                        log::warn!("the agents' log wasn't read: {error}");
                        (this.log.lines, this.log.older) = (None, None);
                    }
                }
                this.log.failed = this.log.lines.is_none();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Turns `Lately` into `Show everything` and back, or goes a page on or back in it.
    fn turn_log(&mut self, turn: impl FnOnce(&mut Vec<Option<u64>>), cx: &mut Context<Self>) {
        turn(&mut self.log.pages);
        self.read_log(cx);
    }

    fn lately(&self, cx: &Context<Self>) -> Group {
        let theme = cx.theme();
        let (space, muted) = (theme.spacing_tokens(), theme.muted_foreground);
        let everything = !self.log.pages.is_empty();
        let lines = self.log.lines.as_deref().unwrap_or_default();
        let (now, zone) = (SystemTime::now(), jiff::tz::TimeZone::system());
        let rows = lines.iter().enumerate().map(|(index, line)| {
            let date = crate::format::short(line.at, now, &zone);
            let shown: Vec<String> = match everything {
                true => [
                    format!("{date} \u{b7} {} \u{b7} {}", line.client, line.tool),
                    line.summary.clone(),
                ]
                .into_iter()
                .chain(line.linked.clone())
                .collect(),
                false => {
                    let what = line
                        .linked
                        .clone()
                        .unwrap_or_else(|| format!("{} {}", line.tool, line.summary));
                    vec![format!("{date} \u{b7} {} \u{b7} {what}", line.client)]
                }
            };
            v_flex()
                .id(SharedString::from(format!("agent-call-{index}")))
                .aria_label(shown.join(" \u{b7} "))
                .w_full()
                .min_w_0()
                .gap(space.xs)
                .children(shown.into_iter().enumerate().map(|(at, text)| {
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_role(TextRole::Chrome)
                        .when(everything && at == 0, |line| line.text_color(muted))
                        .child(text)
                }))
                .test_support()
        });
        let empty = self.log.lines.as_ref().is_some_and(Vec::is_empty) && !everything;
        let failed = self.log.failed.then(|| {
            v_flex()
                .gap(space.sm)
                .child(
                    div()
                        .id("agents-log-failed")
                        .aria_label(text!("agents.log.unread"))
                        .text_role(TextRole::Chrome)
                        .text_color(theme.danger)
                        .child(text!("agents.log.unread"))
                        .test_support(),
                )
                .child(
                    h_flex().child(
                        small_button("agents-log-retry", text!("trouble.try_again"), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.read_log(cx))),
                    ),
                )
        });
        let reading = self.log.reading.is_some();
        let older = self.log.older;
        let controls = (!lines.is_empty() || everything).then(|| {
            let all = small_button(
                "agents-log-all",
                if everything {
                    text!("agents.log.less")
                } else {
                    text!("agents.log.everything")
                },
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.turn_log(
                    |pages| match everything {
                        true => pages.clear(),
                        false => pages.push(None),
                    },
                    cx,
                );
            }));
            let turns = everything.then(|| {
                [
                    small_button("agents-log-newer", text!("agents.log.newer"), cx)
                        .disabled(reading || self.log.pages.len() < 2)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.turn_log(
                                |pages| {
                                    pages.pop();
                                },
                                cx,
                            );
                        })),
                    small_button("agents-log-older", text!("agents.log.older"), cx)
                        .disabled(reading || older.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.turn_log(|pages| pages.push(older), cx);
                        })),
                ]
            });
            h_flex()
                .w_full()
                .gap(space.sm)
                .child(all)
                .children(turns.into_iter().flatten())
        });
        let (above, below) = match everything {
            true => (controls, None),
            false => (None, controls),
        };
        Group::new(text!("agents.log.lately"))
            .note(text!("agents.log.note"))
            .children(above)
            .child(
                v_flex()
                    .id("agent-activity")
                    .w_full()
                    .gap(space.md)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .id("agents-log-empty")
                                .aria_label(text!("agents.no_calls"))
                                .text_role(TextRole::Chrome)
                                .text_color(muted)
                                .child(text!("agents.no_calls"))
                                .test_support(),
                        )
                    })
                    .children(failed)
                    .children(rows),
            )
            .children(below)
    }

    /// The last switch, and how to connect an agent.
    fn connect_group(&self, cx: &Context<Self>) -> Group {
        let agents = &self.mail.read(cx).settings().agents;
        let attach = self
            .switch_row(
                "agents-executables",
                text!("agents.attach_switch"),
                agents.executable_attachments,
                agents.enabled,
                |settings, on| settings.agents.executable_attachments = on,
                cx,
            )
            .note(text!("agents.attach_note"));
        let connect = Row::new(text!("agents.connect.title"))
            .note(text!("agents.connect.note"))
            .control(
                small_button("agents-connect", text!("agents.connect.show"), cx)
                    .on_click(cx.listener(|this, _, _, cx| this.show_how(cx))),
            );
        Group::default()
            .child(rows([attach.into_any_element(), connect.into_any_element()], cx))
            .children(
                self.connect
                    .as_ref()
                    .map(|command| connect_block(command.as_ref(), cx)),
            )
    }

    /// Shows the command that starts Merle's MCP server here, and copies it.
    fn show_how(&mut self, cx: &mut Context<Self>) {
        let command = std::env::current_exe()
            .ok()
            .and_then(|exe| agents::connect_command(Install::detect(), &exe))
            .map(SharedString::from);
        if let Some(command) = &command {
            cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()));
        }
        self.connect = Some(command);
        cx.notify();
    }
}

/// What `Show how…` shows: the command, which is on the clipboard by now, or why there is none.
fn connect_block(command: Option<&SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let Some(command) = command else {
        return v_flex().child(muted_line(text!("agents.connect.appimage"), cx));
    };
    let other = |id: &'static str, copy: &'static str, said: SharedString, form: String| {
        let form = SharedString::from(form);
        v_flex()
            .w_full()
            .gap(space.sm)
            .child(muted_line(said, cx))
            .child(command_line(id, form.clone(), cx))
            .child(
                h_flex().child(small_button(copy, text!("agents.connect.copy"), cx).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(form.to_string()));
                    },
                )),
            )
    };
    v_flex()
        .w_full()
        .gap(space.sm)
        .child(muted_line(text!("agents.connect.give"), cx))
        .child(command_line("agents-command", command.clone(), cx))
        .child(h_flex().child(done("agents-copied", text!("agents.connect.copied"), cx)))
        .children(agents::in_a_shell(command).map(|form| {
            other(
                "agents-command-shell",
                "agents-copy-shell",
                text!("agents.connect.shell"),
                form,
            )
        }))
        .children(agents::in_json(command).map(|form| {
            other(
                "agents-command-json",
                "agents-copy-json",
                text!("agents.connect.json"),
                form,
            )
        }))
}

/// A line to copy, as code.
fn command_line(id: &'static str, line: SharedString, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    div()
        .id(id)
        .aria_label(line.clone())
        .w_full()
        .px(space.md)
        .py(space.sm)
        .rounded(theme::accounts::note_radius())
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_role(TextRole::Chrome)
        .child(line)
        .test_support()
}

/// What turning agents on brings: the approval card every send waits on, with nothing on it that
/// works.
fn sample_card(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    let muted = theme.muted_foreground;
    let field = |name: SharedString, value: SharedString| {
        h_flex()
            .gap(space.sm)
            .text_role(TextRole::Chrome)
            .child(div().flex_shrink_0().text_color(muted).child(name))
            .child(div().min_w_0().truncate().child(value))
    };
    v_flex()
        .id("agents-sample")
        .role(Role::Group)
        .aria_label(text!("agents.sample.about"))
        .w_full()
        .p(space.xl)
        .gap(space.md)
        .border_1()
        .border_color(theme.border)
        .rounded(theme::sheet_radius())
        .child(
            h_flex().child(
                h_flex()
                    .h(theme::chip_height())
                    .px(space.sm)
                    .rounded(theme::chip_radius())
                    .bg(theme.secondary)
                    .text_role(TextRole::Chip)
                    .child(text!("agents.sample.chip")),
            ),
        )
        .child(
            div()
                .text_role(TextRole::SectionTitle)
                .child(text!("agents.sample.title", agent = "my-agent")),
        )
        .child(
            v_flex()
                .gap(space.xs)
                .child(field(text!("agents.sample.to"), "grace@example.org".into()))
                .child(field(
                    text!("agents.sample.subject"),
                    text!("agents.sample.subject_line"),
                )),
        )
        .child(
            div()
                .text_role(TextRole::Chrome)
                .child(text!("agents.sample.body")),
        )
        .child(
            h_flex()
                .gap(space.sm)
                .child(
                    Button::new("agents-sample-approve")
                        .primary()
                        .small()
                        .label(text!("agents.sample.approve"))
                        .disabled(true),
                )
                .child(
                    Button::new("agents-sample-reject")
                        .outline()
                        .small()
                        .label(text!("agents.sample.reject"))
                        .disabled(true),
                ),
        )
        .test_support()
}

/// `boxes` in three columns under their name and a `note` on them.
fn checkboxes(
    name: SharedString,
    note: impl IntoElement,
    boxes: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let space = theme.spacing_tokens();
    v_flex()
        .w_full()
        .gap(space.sm)
        .child(
            v_flex()
                .child(div().text_role(TextRole::Label).child(name))
                .child(
                    div()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(note),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_start()
                .gap_y(space.sm)
                .children(
                    boxes
                        .into_iter()
                        .map(|checkbox| div().w_1_3().pr(space.sm).child(checkbox)),
                ),
        )
}

/// The control that sets how far agents may go with `account`.
fn level_control(account: AccountId) -> String {
    format!("agents-access-{}", account.0)
}

fn tool_label(tool: AgentTool) -> SharedString {
    match tool {
        AgentTool::MarkRead => text!("agents.tool.mark_read"),
        AgentTool::MarkUnread => text!("agents.tool.mark_unread"),
        AgentTool::Flag => text!("agents.tool.flag"),
        AgentTool::Unflag => text!("agents.tool.unflag"),
        AgentTool::Move => text!("agents.tool.move"),
        AgentTool::AddKeyword => text!("agents.tool.add_keyword"),
        AgentTool::RemoveKeyword => text!("agents.tool.remove_keyword"),
        AgentTool::Trash => text!("agents.tool.trash"),
    }
}
