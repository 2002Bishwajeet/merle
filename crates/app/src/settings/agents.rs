//! Settings › Agents: what agents connected through MCP may see and do, whom they may write to,
//! and every call they made (ADR-0008).

use std::rc::Rc;

use engine::{AccountId, AgentAccess, AgentTool, MailboxRole, is_valid_email};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use super::controls::{Group, Row, choice_menu, labelled, menu_button, rows};
use crate::agents;
use crate::components::muted_line;
use crate::mail::AccountState;
use crate::theme::{self, StyledText as _, TextRole};

const AGENT_CHANGES: &str = "What agents may change in this account's mail; they never delete mail. Changes are logged, and an agent can undo most of them, but not every move.";

/// The control that keeps the addresses agents may write to.
const RECIPIENTS: &str = "agents-recipients";

/// Said before any account is shared, and again in the question (#744).
const WHERE_MAIL_GOES: &str = "What an agent reads goes to the company that runs it, under that company's terms. An agent that runs on your own computer keeps it there.";

const DECRYPTED: &str = "Agents see it decrypted, and that text goes to the same company. Off, they see only that it is encrypted.";

const LEVEL: &str = "What agents may do";

impl SettingsScreen {
    pub(super) fn agents(&self, cx: &Context<Self>) -> Vec<Group> {
        let mail = self.mail.read(cx);
        let agents = &mail.settings().agents;
        let enabled = self
            .switch_row(
                "agents-enabled",
                "Let agents use Merle",
                agents.enabled,
                true,
                |settings, on| settings.agents.enabled = on,
                cx,
            )
            .note("They connect with merle-mcp and see only what you allow here. Every call is logged.");
        let attach = self
            .switch_row(
                "agents-executables",
                "Agents may attach programs and scripts",
                agents.executable_attachments,
                agents.enabled,
                |settings, on| settings.agents.executable_attachments = on,
                cx,
            )
            .note("Files such as .exe, .js or .sh, which run when opened. Off, agents can't attach them.");
        let goes = div()
            .id("agents-where-mail-goes")
            .aria_label(WHERE_MAIL_GOES)
            .max_w(theme::accounts::settings_note_width())
            .text_role(TextRole::Chrome)
            .child(WHERE_MAIL_GOES)
            .test_support();
        let mut groups = vec![
            Group::default().child(goes).child(rows([enabled, attach], cx)),
            self.allowlist(cx),
        ];
        groups.extend(mail.accounts().iter().map(|state| self.agents_account(state, cx)));
        groups.push(self.activity(cx));
        groups
    }

    /// How far agents may go with one account, what they see of it, and what they may change in it.
    fn agents_account(&self, state: &AccountState, cx: &Context<Self>) -> Group {
        let mail = self.mail.read(cx);
        let agents = &mail.settings().agents;
        let id = state.account.id;
        let access = self.level_row(state, cx);
        let decrypt = self
            .switch_row(
                format!("agents-decrypt-{}", id.0),
                "Read encrypted mail",
                agents.decrypts(id),
                agents.sees_account(id),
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
        let folders = SharedString::from(format!("agents-folders-{}", id.0));
        let folder_boxes = mail
            .store()
            .mailboxes(id)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, mailbox)| {
                let (role, purpose) = (mailbox.role, mailbox.purpose());
                let (name, control) = (mailbox.name, folders.clone());
                Checkbox::new(SharedString::from(format!("agents-folder-{}-{name}", id.0)))
                    .label(folder_label(role, &name))
                    .checked(agents.sees_mailbox(id, &name, purpose))
                    .disabled(!agents.sees_account(id))
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.save(
                            control.clone(),
                            |settings| settings.agents.show_mailbox(id, &name, on),
                            cx,
                        );
                    }))
            })
            .collect();
        let changes = SharedString::from(format!("agents-tools-{}", id.0));
        let tool_boxes = AgentTool::ALL
            .iter()
            .map(|&tool| {
                let control = changes.clone();
                Checkbox::new(SharedString::from(format!("agents-tool-{}-{}", id.0, tool.key())))
                    .label(tool_label(tool))
                    .checked(agents.allows_tool(id, tool))
                    .disabled(!agents.sees_account(id))
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.save(
                            control.clone(),
                            |settings| settings.agents.allow_tool(id, tool, on),
                            cx,
                        );
                    }))
            })
            .collect();
        let explained = div()
            .id(("agents-changes", id.0))
            .aria_label(AGENT_CHANGES)
            .child(AGENT_CHANGES)
            .test_support();
        Group::new(state.label())
            .child(rows([access, decrypt], cx))
            .child(
                checkboxes(
                    "Folders",
                    "Junk and Trash are hidden unless you show them.",
                    folder_boxes,
                    cx,
                )
                .children(self.failed(&folders, cx)),
            )
            .child(checkboxes("Changes", explained, tool_boxes, cx).children(self.failed(&changes, cx)))
    }

    /// The menu of how far agents may go with one account. The first level above Nothing is asked
    /// about before it saves.
    fn level_row(&self, state: &AccountState, cx: &Context<Self>) -> Row {
        let agents = &self.mail.read(cx).settings().agents;
        let id = state.account.id;
        let control = SharedString::from(format!("agents-access-{}", id.0));
        let level = agents.access(id);
        let asks = level == AgentAccess::Nothing && !agents.agreed_accounts.contains(&id);
        let (level_name, allowed) = access_words(level);
        let choices = AgentAccess::ALL
            .iter()
            .map(|level| {
                let key = format!("{control}-{}", level.key());
                (key.into(), access_words(*level).0.into())
            })
            .collect();
        let chosen = AgentAccess::ALL.iter().position(|&other| other == level);
        let (this, label, menu) = (cx.weak_entity(), state.label(), control.clone());
        let choose = Rc::new(move |at, window: &mut Window, cx: &mut App| {
            let Some(&level) = AgentAccess::ALL.get(at) else {
                return;
            };
            if asks && level > AgentAccess::Nothing {
                let (this, label) = (this.clone(), label.clone());
                // After the menu has closed, which would otherwise take the focus back.
                window.defer(cx, move |window, cx| {
                    this.update(cx, |this, cx| this.ask_to_show(id, level, &label, window, cx))
                        .ok();
                });
            } else {
                this.update(cx, |this, cx| {
                    this.save(menu.clone(), |settings| settings.agents.set_access(id, level), cx);
                })
                .ok();
            }
        });
        Row::new(LEVEL)
            .failed(self.failed(&control, cx))
            .control(choice_menu(
                menu_button(control, LEVEL, level_name, cx),
                choices,
                chosen,
                choose,
            ))
            .note(allowed)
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
                        this.save(
                            format!("agents-access-{}", account.0),
                            |settings| settings.agents.set_access(account, level),
                            cx,
                        );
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
            .map(|(_, mailbox)| folder_label(mailbox.role, &mailbox.name))
            .collect();
        let folders = match hidden.split_last() {
            // Before the first sync there are no folders to name, only the ones hidden by default.
            None if mailboxes.is_empty() => "in every folder except Junk and Trash".to_owned(),
            None => "in every folder".to_owned(),
            Some((last, [])) => format!("in every folder except {last}"),
            Some((last, rest)) => format!("in every folder except {} and {last}", rest.join(", ")),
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
        let listed = recipients.iter().map(|email| {
            let email = email.clone();
            Row::new(email.clone()).control(
                Button::new(SharedString::from(format!("agents-recipient-{email}")))
                    .ghost()
                    .small()
                    .label("Remove")
                    .accessibility_label(format!("Remove {email}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.save(
                            RECIPIENTS,
                            |settings| settings.agents.allow_recipient(&email, false),
                            cx,
                        );
                    })),
            )
        });
        let list = match recipients.is_empty() {
            true => muted_line("No addresses yet: agents can't write to anyone.", cx),
            false => rows(listed, cx),
        };
        Group::new("Recipient allowlist")
            .note(
                "Agents may draft or send only to these addresses. Contacts and known senders are never added for you.",
            )
            .child(labelled("Address", add, cx).children(self.failed(RECIPIENTS, cx)))
            .child(list)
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
            .note("Every call agents made, newest first, with the draft or send each one wrote. Agents can't read or change this log.")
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
fn checkboxes(name: &'static str, note: impl IntoElement, boxes: Vec<Checkbox>, cx: &App) -> Div {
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
            h_flex().w_full().flex_wrap().gap_y(space.sm).children(
                boxes
                    .into_iter()
                    .map(|checkbox| div().w_1_3().pr(space.sm).child(checkbox)),
            ),
        )
}

/// A level's name, and what agents may do at it.
fn access_words(access: AgentAccess) -> (&'static str, &'static str) {
    match access {
        AgentAccess::Nothing => ("Nothing", "Agents don't know this account is here."),
        AgentAccess::Read => ("Read only", "Search and read, without Junk and Trash."),
        AgentAccess::Draft => (
            "Read and draft",
            "Also write drafts, only to the addresses on the allowlist.",
        ),
        AgentAccess::Send => (
            "Ask before sending",
            "Also ask to send. You read and approve each message first.",
        ),
    }
}

fn folder_label(role: Option<MailboxRole>, name: &str) -> String {
    role.map_or(name, |role| crate::inbox::role_name(role)).to_owned()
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
