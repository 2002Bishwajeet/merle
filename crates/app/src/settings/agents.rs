//! Settings › Agents: what agents connected through MCP can do now, how far they may go with each
//! account, whom they may write to, and every call they made (ADR-0008).

use std::cell::Cell;
use std::rc::Rc;

use engine::{AccountId, AgentAccess, AgentTool, Agents, Mailbox, ToolAccess, is_valid_email};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Table, TableCell, TableHead, TableRow};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, TestSupportExt as _,
    Window, canvas, div, point, prelude::FluentBuilder as _, px,
};

use super::SettingsScreen;
use super::controls::{Choice, Group, Row, labelled, radios, rows};
use crate::agents::{self, folder_label, in_a_row};
use crate::components::{Avatar, muted_line};
use crate::mail::AccountState;
use crate::theme::{self, StyledText as _, TextRole};

const AGENT_CHANGES: &str = "What agents may change in this account's mail; they never delete mail. Changes are logged, and an agent can undo most of them, but not every move.";

/// The control that keeps the addresses agents may write to.
const RECIPIENTS: &str = "agents-recipients";

/// Said before any account is shared, and again in the question (#744).
const WHERE_MAIL_GOES: &str = "What an agent reads goes to the company that runs it, under that company's terms. An agent that runs on your own computer keeps it there.";

const DECRYPTED: &str = "Agents see it decrypted, and that text goes to the same company. Off, they see only that it is encrypted.";

const HOSTILE: &str = "Mail in here may try to give agents orders.";

/// The columns after an account's name, with the ids of their cells.
const COLUMNS: [(&str, &str); 4] = [
    ("read", "Read"),
    ("draft", "Draft"),
    ("send", "Ask to send"),
    ("change", "Change"),
];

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
            self.menus
                .entry(state.account.id)
                .or_insert_with(|| cx.focus_handle());
        }
        let agents = &mail.settings().agents;
        let attach = self
            .switch_row(
                "agents-executables",
                "Let agents attach programs and scripts",
                agents.executable_attachments,
                agents.enabled,
                |settings, on| settings.agents.executable_attachments = on,
                cx,
            )
            .note("Files such as .exe, .js or .sh, which run when opened.");
        vec![
            Group::default().child(self.agents_now(cx)),
            self.agents_accounts(cx),
            self.allowlist(cx),
            self.activity(cx),
            Group::default().child(attach),
        ]
    }

    /// The card that says what agents can do, with the switch that lets them in.
    fn agents_now(&self, cx: &Context<Self>) -> Div {
        const SWITCH: &str = "agents-enabled";
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let mail = self.mail.read(cx);
        let agents = &mail.settings().agents;
        let accounts: Vec<_> = mail.accounts().iter().map(|state| state.account.id).collect();
        let now = agents::what_agents_can_do(agents, &accounts);
        let strong = now
            .strong
            .into_iter()
            .map(|part| (part, FontWeight::SEMIBOLD.into()));
        let switch = self
            .toggle(
                SWITCH,
                agents.enabled,
                true,
                |settings, on| settings.agents.enabled = on,
                cx,
            )
            .accessibility_label("Let agents in");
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
                    .children(self.failed(SWITCH, cx)),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(TextRole::Lead.line_height())
                    .child(switch),
            )
    }

    /// Where what they read goes, and a row for each account with how far agents may go.
    fn agents_accounts(&self, cx: &Context<Self>) -> Group {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let goes = div()
            .id("agents-where-mail-goes")
            .aria_label(WHERE_MAIL_GOES)
            .max_w(theme::accounts::settings_note_width())
            .text_role(TextRole::Chrome)
            .child(WHERE_MAIL_GOES)
            .test_support();
        let accounts = self.mail.read(cx).accounts();
        let group = Group::default().child(goes);
        if accounts.is_empty() {
            return group.child(muted_line("No accounts yet.", cx));
        }
        let head = |(at, (key, name)): (usize, (&str, &'static str))| {
            TableHead::new(SharedString::from(format!("agents-column-{key}")), at + 1)
                .aria_label(name)
                .child(muted_line(name, cx))
        };
        let columns = h_flex().children(
            COLUMNS
                .into_iter()
                .enumerate()
                .zip(theme::agents_columns())
                .map(|((at, column), width)| head((at + 1, column)).w(width).flex().justify_center()),
        );
        let heads = TableRow::new("agents-columns", 1)
            .flex()
            .w_full()
            .gap(space.lg)
            .pb(space.sm)
            .border_b_1()
            .border_color(theme.border)
            .child(head((0, ("account", "Accounts"))).flex_1())
            .child(columns)
            // Over the rows' chevrons.
            .child(div().w(TextRole::List.size()));
        let listed = accounts.iter().map(|state| self.agents_account(state, cx));
        group.child(
            Table::new("agents-accounts")
                .accessibility_label("What agents may do with each account")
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
            .filter(|folder| shows(agents, id, folder))
            .map(folder_label)
            .collect();
        let allowed = [
            agents.allows(id, AgentAccess::Read),
            agents.allows(id, AgentAccess::Draft),
            agents.allows(id, AgentAccess::Send),
            AgentTool::ALL.iter().any(|&tool| agents.allows_tool(id, tool)),
        ];
        let cells = COLUMNS
            .into_iter()
            .zip(theme::agents_columns())
            .zip(allowed)
            .enumerate()
            .map(|(at, (((key, name), width), allowed))| {
                let (icon, colour, said) = match allowed {
                    true => (IconName::Check, theme.primary, "allowed"),
                    false => (IconName::Minus, theme.muted_foreground, "not allowed"),
                };
                TableCell::new(SharedString::from(format!("agents-{key}-{}", id.0)), at + 2)
                    .aria_label(format!("{name}: {said}"))
                    .w(width)
                    .flex()
                    .justify_center()
                    .child(Icon::new(icon).size_4().text_color(colour))
            });
        let words = SharedString::from(agents::account_words(agents, id, &shown));
        let (this, opening) = (cx.weak_entity(), row.clone());
        Row::new(state.label())
            .avatar(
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
            .focus(self.menus.get(&id))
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
        if let Some(row) = self.menus.get(&account) {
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
        let (view, in_view) = (self.scroll.clone(), widening.in_view.clone());
        let reveal = canvas(
            move |strip, window, _| {
                let below = strip.bottom() + space.lg - view.bounds().bottom();
                if !in_view.replace(true) && below > px(0.) {
                    view.set_offset(view.offset() - point(px(0.), below));
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, (), _, _| {},
        );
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
            .child(reveal.absolute().inset_0())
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
                            .label("Allow")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.allow_widening(&label, window, cx);
                            })),
                    )
                    .child(
                        Button::new("agents-cancel")
                            .ghost()
                            .label("Cancel")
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
            .label("Folders, encrypted mail and changes")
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
            let shown = shows(agents, id, folder);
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
                muted_line(HOSTILE, cx)
                    // Under the label, past the box.
                    .pl(space.xl)
                    .id(SharedString::from(format!(
                        "agents-hostile-{}-{}",
                        id.0, folder.name
                    )))
                    .aria_label(HOSTILE)
                    .test_support()
            });
            v_flex()
                .gap(space.xs)
                .child(checkbox)
                .children(warning)
                .into_any_element()
        });
        let folder_boxes = checkboxes(
            "Folders",
            "Junk and Trash are hidden unless you show them.",
            folder_boxes,
            cx,
        )
        .children(self.failed(&control, cx));
        let decrypt = self
            .switch_row(
                format!("agents-decrypt-{}", id.0),
                "Open encrypted mail",
                agents.decrypt_accounts.contains(&id),
                true,
                move |settings, on| settings.agents.allow_decryption(id, on),
                cx,
            )
            .note(
                div()
                    .id(("agents-decrypt-note", id.0))
                    .aria_label(DECRYPTED)
                    .child(DECRYPTED)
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
            .aria_label(AGENT_CHANGES)
            .child(AGENT_CHANGES)
            .test_support();
        let changes = checkboxes("Changes", explained, tool_boxes, cx).children(self.failed(&control, cx));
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
        let title = SharedString::from(format!("Let agents see \u{201c}{label}\u{201d}?"));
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
                .ok_text("Let agents see it")
                .cancel_text("Cancel")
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
        let folders = match hidden.is_empty() {
            false => format!("in every folder except {}", in_a_row(&hidden)),
            // Before the first sync there are no folders to name, only the ones hidden by default.
            true if mailboxes.is_empty() => "in every folder except Junk and Trash".to_owned(),
            true => "in every folder".to_owned(),
        };
        let encrypted = match agreed.decrypts(account) {
            true => "Encrypted mail reaches them decrypted.",
            false => "Encrypted mail stays encrypted to them.",
        };
        format!("Agents will be able to search and read its mail {folders}. {encrypted} {WHERE_MAIL_GOES}")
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
                    .label("Add")
                    .on_click(cx.listener(|this, _, window, cx| this.allow_recipient(window, cx))),
            );
        let list = match recipients.is_empty() {
            true => muted_line("Agents can't write to anyone.", cx),
            false => h_flex()
                .w_full()
                .flex_wrap()
                .gap(space.sm)
                .children(recipients.iter().map(|email| self.recipient_chip(email, cx))),
        };
        Group::new("People agents may write to")
            .note("Drafts and sends to anyone else are refused. Only you can add people.")
            .child(list)
            .child(labelled("Address", add, cx).children(self.failed(RECIPIENTS, cx)))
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
                    .tooltip("Remove")
                    .accessibility_label(format!("Remove {email}"))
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

    fn activity(&self, cx: &Context<Self>) -> Group {
        let theme = cx.theme();
        let (space, muted) = (theme.spacing_tokens(), theme.muted_foreground);
        let lines = agents::activity(self.mail.read(cx).store());
        let (now, zone) = (std::time::SystemTime::now(), jiff::tz::TimeZone::system());
        let rows = lines.iter().enumerate().map(|(index, line)| {
            v_flex()
                .id(("agent-call", index))
                .gap(space.xs)
                .child(div().text_role(TextRole::Chrome).text_color(muted).child(format!(
                    "{} \u{b7} {} \u{b7} {}",
                    crate::dates::short(line.at, now, &zone),
                    line.client,
                    line.tool
                )))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_role(TextRole::Chrome)
                        .child(line.summary.clone()),
                )
                .children(
                    line.linked
                        .clone()
                        .map(|linked| div().text_role(TextRole::Chrome).child(linked)),
                )
        });
        Group::new("Activity")
            .note("Agents connect with merle-mcp. Every call they made, newest first, with the draft or send each one wrote. Agents can't read or change this log.")
            .child(
                v_flex()
                    .id("agent-activity")
                    .w_full()
                    .gap(space.md)
                    .when(lines.is_empty(), |list| {
                        list.child(
                            div()
                                .text_role(TextRole::Chrome)
                                .text_color(muted)
                                .child("No agent has made a call yet."),
                        )
                    })
                    .children(rows),
            )
    }
}

/// `boxes` in three columns under their name and a `note` on them.
fn checkboxes(
    name: &'static str,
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

/// Whether agents see `folder` while they are on.
fn shows(agents: &Agents, account: AccountId, folder: &Mailbox) -> bool {
    let kept = agents
        .mailboxes
        .iter()
        .find(|kept| kept.account == account && kept.mailbox == folder.name);
    kept.map_or(!agents::hidden_at_first(folder), |kept| kept.visible)
}

/// The control that sets how far agents may go with `account`.
fn level_control(account: AccountId) -> String {
    format!("agents-access-{}", account.0)
}

fn tool_label(tool: AgentTool) -> &'static str {
    match tool {
        AgentTool::MarkRead => "Mark as read",
        AgentTool::MarkUnread => "Mark as unread",
        AgentTool::Flag => "Flag",
        AgentTool::Unflag => "Remove flags",
        AgentTool::Move => "Move and archive",
        AgentTool::AddKeyword => "Add keywords",
        AgentTool::RemoveKeyword => "Remove keywords",
        AgentTool::Trash => "Move to Trash",
    }
}
