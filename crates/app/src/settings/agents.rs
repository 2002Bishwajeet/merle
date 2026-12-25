//! Settings › Agents: what agents connected through MCP may see and do, whom they may write to,
//! and every call they made (ADR-0008).

use engine::{AgentTool, is_valid_email};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use super::controls::{Field, Section, labelled};
use crate::agents;
use crate::theme::{self, StyledText as _, TextRole};

const AGENT_CHANGES: &str = "What agents may change in this account's mail; they never delete mail. Changes are logged, and an agent can undo most of them, but not every move.";

impl SettingsScreen {
    pub(super) fn agents(&self, cx: &Context<Self>) -> Vec<Section> {
        let mail = self.mail.read(cx);
        let agents = &mail.settings().agents;
        let access = Section::new("Access")
            .description("What agents connected through MCP may do.")
            .child(
                Field::new("Let agents use Merle")
                    .description(
                        "Agents connect with merle-mcp and see only what you allow here. Every call is logged.",
                    )
                    .control(self.toggle("agents-enabled", agents.enabled, true, |settings, on| {
                        settings.agents.enabled = on;
                    }, cx)),
            )
            .child(
                Field::new("Agents may ask to send mail")
                    .description("You approve each message in Merle before it goes.")
                    .control(self.toggle(
                        "agents-send",
                        agents.send_with_approval,
                        agents.enabled,
                        |settings, on| settings.agents.send_with_approval = on,
                        cx,
                    )),
            )
            .child(
                Field::new("Agents may attach programs and scripts")
                    .description(
                        "Files such as .exe, .js or .sh, which run when opened. Off, agents can't attach them.",
                    )
                    .control(self.toggle(
                        "agents-executables",
                        agents.executable_attachments,
                        agents.enabled,
                        |settings, on| settings.agents.executable_attachments = on,
                        cx,
                    )),
            );
        let accounts = mail.accounts().iter().map(|state| {
            let id = state.account.id;
            let folders: Vec<AnyElement> = mail
                .store()
                .mailboxes(id)
                .unwrap_or_default()
                .into_iter()
                .map(|(_, mailbox)| {
                    let (role, purpose) = (mailbox.role, mailbox.purpose());
                    let name = mailbox.name;
                    Checkbox::new(SharedString::from(format!("agents-folder-{}-{name}", id.0)))
                        .label(role.map_or_else(|| name.clone(), |role| crate::inbox::role_name(role).to_owned()))
                        .checked(agents.sees_mailbox(id, &name, purpose))
                        .disabled(!agents.sees_account(id))
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.save(|settings| settings.agents.show_mailbox(id, &name, on), cx);
                        }))
                        .into_any_element()
                })
                .collect();
            let tools: Vec<AnyElement> = AgentTool::ALL
                .iter()
                .map(|&tool| {
                    Checkbox::new(SharedString::from(format!("agents-tool-{}-{}", id.0, tool.key())))
                        .label(tool_label(tool))
                        .checked(agents.allows_tool(id, tool))
                        .disabled(!agents.sees_account(id))
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.save(|settings| settings.agents.allow_tool(id, tool, on), cx);
                        }))
                        .into_any_element()
                })
                .collect();
            Section::new(state.label())
                .description("What agents see of this account.")
                .child(
                    Field::new("Visible to agents").control(self.toggle(
                        SharedString::from(format!("agents-account-{}", id.0)),
                        agents.sees_account(id),
                        agents.enabled,
                        move |settings, on| settings.agents.show_account(id, on),
                        cx,
                    )),
                )
                .child(
                    Field::new("Read encrypted mail")
                        .description("Agents see this account's encrypted mail decrypted. Off, they see that it is encrypted.")
                        .control(self.toggle(
                            SharedString::from(format!("agents-decrypt-{}", id.0)),
                            agents.decrypts(id),
                            agents.sees_account(id),
                            move |settings, on| settings.agents.allow_decryption(id, on),
                            cx,
                        )),
                )
                .child(
                    Field::new("Folders")
                        .description("Junk and Trash are hidden unless you show them.")
                        .control(v_flex().items_start().gap(cx.theme().spacing_tokens().xs).children(folders)),
                )
                .child(
                    Field::new("Changes")
                        .description(
                            div()
                                .id(("agents-changes", id.0))
                                .aria_label(AGENT_CHANGES)
                                .child(AGENT_CHANGES)
                                .test_support(),
                        )
                        .control(v_flex().items_start().gap(cx.theme().spacing_tokens().xs).children(tools)),
                )
        });
        let mut sections = vec![access, self.allowlist(cx)];
        sections.extend(accounts);
        sections.push(self.activity(cx));
        sections
    }

    /// The addresses agents may draft or send to (ADR-0008), which only the user adds or removes.
    fn allowlist(&self, cx: &Context<Self>) -> Section {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let recipients = self.mail.read(cx).settings().agents.recipients.clone();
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
        let list = v_flex()
            .id("agents-recipients")
            .w_full()
            .gap(space.xs)
            .when(recipients.is_empty(), |list| {
                list.child(
                    div()
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child("No addresses yet: agents can't write to anyone."),
                )
            })
            .children(recipients.into_iter().map(|email| {
                let id = SharedString::from(format!("agents-recipient-{email}"));
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(div().min_w_0().truncate().child(email.clone()))
                    .child(
                        Button::new(id)
                            .ghost()
                            .small()
                            .label("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.save(|settings| settings.agents.allow_recipient(&email, false), cx);
                            })),
                    )
            }));
        Section::new("Recipient allowlist")
            .description(
                "Agents may draft or send only to these addresses. Contacts and known senders are never added for you.",
            )
            .child(labelled("Address", add, cx))
            .child(list)
    }

    /// Adds the address typed in to the agents' recipient allowlist.
    fn allow_recipient(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.allow.read(cx).value().trim().to_owned();
        if !is_valid_email(&email) {
            return;
        }
        self.save(|settings| settings.agents.allow_recipient(&email, true), cx);
        self.allow.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn activity(&self, cx: &Context<Self>) -> Section {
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
        Section::new("Activity")
            .description("Every call agents made, newest first, with the draft or send each one wrote. Agents can't read or change this log.")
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
