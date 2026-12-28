//! Settings › Rules (#163): what each account does with new Inbox mail by itself, in order, and the
//! form of one rule (docs/DESIGN.md, "Settings").

use std::cell::Cell;
use std::rc::Rc;

use engine::{
    AccountId, Condition, Mailbox, MailboxId, MailboxRole, Matches, Operator, Rule, RuleAction, RuleId,
    TextField,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, SharedString, StatefulInteractiveElement as _, Styled, Subscription,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};

use super::SettingsScreen;
use super::accounts::item;
use super::controls::{
    Choose, Group, Row, Standing, choice_menu, form_buttons, labelled, menu_button, on_screen, reveal, rows,
};
use crate::agents::folder_label;
use crate::components::{Hint, Hinted as _, error_line, small_button};
use crate::mail::AccountState;
use crate::theme;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

const FIELDS: [(Field, &str); 6] = [
    (Field::From, "From"),
    (Field::Recipients, "To or Cc"),
    (Field::Subject, "Subject"),
    (Field::Header, "Header"),
    (Field::Size, "Size"),
    (Field::Attachment, "Attachment"),
];
const OPERATORS: [(Operator, &str); 5] = [
    (Operator::Contains, "contains"),
    (Operator::ContainsNot, "does not contain"),
    (Operator::Is, "is"),
    (Operator::BeginsWith, "begins with"),
    (Operator::EndsWith, "ends with"),
];
const MATCHES: [(Matches, &str); 2] = [
    (Matches::All, "All conditions are met"),
    (Matches::Any, "Any condition is met"),
];
const SIZES: [(bool, &str); 2] = [(true, "over"), (false, "under")];
const ATTACHED: [(bool, &str); 2] = [(true, "is there"), (false, "is not there")];
const DEEDS: [(Deed, &str); 7] = [
    (Deed::Move, "Move to"),
    (Deed::Copy, "Copy to"),
    (Deed::MarkRead, "Mark as read"),
    (Deed::Flag, "Flag"),
    (Deed::Tag, "Add the tag"),
    (Deed::Delete, "Delete"),
    (Deed::Stop, "Run no further rules"),
];

/// What a condition is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    From,
    Recipients,
    Subject,
    Header,
    Size,
    Attachment,
}

/// A kind of [`RuleAction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deed {
    Move,
    Copy,
    MarkRead,
    Flag,
    Tag,
    Delete,
    Stop,
}

/// A text field of the form, where Return saves.
struct Typed {
    input: Entity<InputState>,
    _enter: Subscription,
}

struct ConditionRow {
    field: Field,
    operator: Operator,
    /// Whether a size is to be over or under what is typed.
    over: bool,
    attached: bool,
    header: Typed,
    value: Typed,
}

struct ActionRow {
    deed: Deed,
    folder: Option<String>,
    tag: Typed,
}

/// A rule being added or edited in the place of its row.
pub(super) struct RuleForm {
    account: AccountId,
    /// The rule as it was, unless it is being added.
    editing: Option<(RuleId, Rule)>,
    matches: Matches,
    name: Typed,
    conditions: Vec<ConditionRow>,
    actions: Vec<ActionRow>,
    error: Option<SharedString>,
    /// Whether the open form has been scrolled into view.
    in_view: Rc<Cell<bool>>,
}

impl RuleForm {
    /// The account whose list the form stands in.
    fn stands_in(&self) -> AccountId {
        self.editing
            .as_ref()
            .map_or(self.account, |(_, rule)| rule.account)
    }

    /// The rule as the form says it, or what is wrong with a size in it. A folder not among `folders`,
    /// those of its account, isn't chosen.
    fn rule(&self, folders: &[(MailboxId, Mailbox)], cx: &App) -> Result<Rule, String> {
        let typed = |typed: &Typed| typed.input.read(cx).value().to_string();
        let mut conditions = Vec::with_capacity(self.conditions.len());
        for row in &self.conditions {
            let value = typed(&row.value);
            let field = match row.field {
                Field::From => TextField::From,
                Field::Recipients => TextField::Recipients,
                Field::Subject => TextField::Subject,
                Field::Header => TextField::Header(typed(&row.header)),
                Field::Size => {
                    let bytes = size_of(&value).ok_or("Write a size as 500 KB or 5 MB.")?;
                    conditions.push(match row.over {
                        true => Condition::LargerThan(bytes),
                        false => Condition::SmallerThan(bytes),
                    });
                    continue;
                }
                Field::Attachment => {
                    conditions.push(Condition::Attachment(row.attached));
                    continue;
                }
            };
            conditions.push(Condition::Text {
                field,
                operator: row.operator,
                value,
            });
        }
        let actions = self.actions.iter().map(|row| {
            let chosen = row.folder.clone();
            let folder = chosen.filter(|name| folders.iter().any(|(_, folder)| folder.name == *name));
            match row.deed {
                Deed::Move => RuleAction::Move(folder.unwrap_or_default()),
                Deed::Copy => RuleAction::Copy(folder.unwrap_or_default()),
                Deed::MarkRead => RuleAction::MarkRead,
                Deed::Flag => RuleAction::Flag,
                Deed::Tag => RuleAction::Tag(typed(&row.tag)),
                Deed::Delete => RuleAction::Delete,
                Deed::Stop => RuleAction::Stop,
            }
        });
        Ok(Rule {
            account: self.account,
            name: typed(&self.name),
            enabled: self.editing.as_ref().is_none_or(|(_, rule)| rule.enabled),
            matches: self.matches,
            conditions,
            actions: actions.collect(),
        })
    }
}

impl SettingsScreen {
    pub(super) fn rules(&self, cx: &Context<Self>) -> Vec<Group> {
        let accounts = self.mail.read(cx).accounts();
        let several = accounts.len() > 1;
        let intro = Group::default()
            .note("New Inbox mail goes through these from the top down, while Merle is running.");
        let lists = accounts.iter().map(|state| {
            let group = match several {
                true => Group::new(state.label()),
                false => Group::default(),
            };
            group.child(self.account_rules(state, cx))
        });
        std::iter::once(intro).chain(lists).collect()
    }

    fn account_rules(&self, state: &AccountState, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let account = state.account.id;
        let store = self.mail.read(cx).store();
        let folders = store.mailboxes(account).unwrap_or_default();
        let rules = match store.rules(account) {
            Ok(rules) => rules,
            Err(error) => return error_line(error.to_string(), cx),
        };
        let form = self.rule.as_ref().filter(|form| form.stands_in() == account);
        let last = rules.len().saturating_sub(1);
        let some_on = rules.iter().any(|(_, rule)| rule.enabled);
        let listed: Vec<AnyElement> = rules
            .into_iter()
            .enumerate()
            .map(|(place, (id, rule))| {
                let edited =
                    |form: &&RuleForm| form.editing.as_ref().is_some_and(|(edited, _)| *edited == id);
                match form.filter(edited) {
                    Some(form) => self.rule_form(form, cx).py(space.lg).into_any_element(),
                    None => self
                        .rule_row((id, rule), (place, last), &folders, cx)
                        .into_any_element(),
                }
            })
            .collect();
        let end = match form {
            Some(form) if form.editing.is_none() => self.rule_form(form, cx),
            _ => h_flex()
                .gap(space.sm)
                .child(
                    small_button(format!("add-rule-{}", account.0), "Add rule", cx).on_click(
                        cx.listener(move |this, _, window, cx| this.edit_rule(account, None, window, cx)),
                    ),
                )
                .when(some_on, |line| line.child(self.run_now(account, &folders, cx))),
        };
        v_flex()
            .w_full()
            .gap(space.lg)
            .when(!listed.is_empty(), |list| list.child(rows(listed, cx)))
            .child(end)
    }

    fn rule_row(
        &self,
        (id, rule): (RuleId, Rule),
        (place, last): (usize, usize),
        folders: &[(MailboxId, Mailbox)],
        cx: &Context<Self>,
    ) -> Row {
        let gone = !rule
            .folders()
            .all(|name| folders.iter().any(|(_, folder)| folder.name == name));
        let control = SharedString::from(format!("rule-{}", id.0));
        let switch = Switch::new(SharedString::from(format!("rule-on-{}", id.0)))
            .small()
            .checked(rule.enabled)
            .accessibility_label(rule.name.clone())
            .on_click(cx.listener({
                let control = control.clone();
                move |this, on: &bool, _, cx| {
                    let on = *on;
                    let kept = this.mail.update(cx, |mail, cx| {
                        mail.change_rules(|store| store.enable_rule(id, on), cx)
                    });
                    this.report(control.clone(), kept, cx);
                }
            }));
        let row = Row::new(rule.name.clone())
            .note(
                div()
                    .id(control.clone())
                    .test_support()
                    .truncate()
                    .aria_label(summary(&rule, folders))
                    .child(summary(&rule, folders)),
            )
            .failed(self.failed(&control, cx))
            .control(
                h_flex()
                    .gap(cx.theme().spacing_tokens().md)
                    .child(switch)
                    .child(rule_menu((id, rule), (place, last), cx)),
            );
        match gone {
            true => row.state(Standing {
                icon: Some(IconName::CircleAlert),
                words: "Its folder is gone".into(),
                needs: true,
            }),
            false => row,
        }
    }

    /// The button that runs the rules of `account` on the folder picked from its menu.
    fn run_now(
        &self,
        account: AccountId,
        folders: &[(MailboxId, Mailbox)],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let running = self.mail.read(cx).running_rules();
        let id = format!("run-rules-{}", account.0);
        let folders: Vec<&(MailboxId, Mailbox)> = folders
            .iter()
            .filter(|(_, folder)| folder.purpose() != Some(MailboxRole::Drafts))
            .collect();
        let choices = folders.iter().map(|(folder, mailbox)| {
            let id = SharedString::from(format!("{id}-{}", folder.0));
            (id, folder_label(mailbox).into())
        });
        let choices = choices.collect();
        let ids: Vec<MailboxId> = folders.iter().map(|(folder, _)| *folder).collect();
        let this = cx.weak_entity();
        let run: Choose = Rc::new(move |at, _, cx| {
            let Some(&folder) = ids.get(at) else { return };
            this.update(cx, |this, cx| {
                this.mail
                    .update(cx, |mail, cx| mail.run_rules(account, folder, cx));
                cx.notify();
            })
            .ok();
        });
        let button = small_button(id, if running { "Running\u{2026}" } else { "Run now on" }, cx)
            .dropdown_caret(true)
            .disabled(running);
        choice_menu(button, choices, None, run)
    }

    fn typed(
        &self,
        placeholder: &'static str,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Typed {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value)
        });
        let enter = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.save_rule(window, cx);
            }
        });
        Typed { input, _enter: enter }
    }

    fn condition_row(
        &self,
        condition: Option<&Condition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ConditionRow {
        let (mut field, mut operator, mut over, mut attached) = (Field::From, Operator::Contains, true, true);
        let (mut header, mut value) = (String::new(), String::new());
        match condition {
            None => {}
            Some(Condition::Text {
                field: on,
                operator: how,
                value: text,
            }) => {
                field = match on {
                    TextField::From => Field::From,
                    TextField::Recipients => Field::Recipients,
                    TextField::Subject => Field::Subject,
                    TextField::Header(name) => {
                        header.clone_from(name);
                        Field::Header
                    }
                };
                operator = *how;
                value.clone_from(text);
            }
            Some(Condition::LargerThan(bytes)) => (field, value) = (Field::Size, shown_size(*bytes)),
            Some(Condition::SmallerThan(bytes)) => {
                (field, value, over) = (Field::Size, shown_size(*bytes), false);
            }
            Some(Condition::Attachment(wanted)) => (field, attached) = (Field::Attachment, *wanted),
        }
        ConditionRow {
            field,
            operator,
            over,
            attached,
            header: self.typed("List-Id", header, window, cx),
            value: self.typed("", value, window, cx),
        }
    }

    fn action_row(
        &self,
        action: Option<&RuleAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ActionRow {
        let (deed, folder, tag) = match action {
            None => (Deed::Move, None, ""),
            Some(RuleAction::Move(folder)) => (Deed::Move, Some(folder.clone()), ""),
            Some(RuleAction::Copy(folder)) => (Deed::Copy, Some(folder.clone()), ""),
            Some(RuleAction::MarkRead) => (Deed::MarkRead, None, ""),
            Some(RuleAction::Flag) => (Deed::Flag, None, ""),
            Some(RuleAction::Tag(tag)) => (Deed::Tag, None, tag.as_str()),
            Some(RuleAction::Delete) => (Deed::Delete, None, ""),
            Some(RuleAction::Stop) => (Deed::Stop, None, ""),
        };
        ActionRow {
            deed,
            folder,
            tag: self.typed("work", tag.to_owned(), window, cx),
        }
    }

    /// Opens the form on `editing`, or on a new rule of `account`.
    fn edit_rule(
        &mut self,
        account: AccountId,
        editing: Option<(RuleId, Rule)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rule = editing.as_ref().map(|(_, rule)| rule);
        let name = rule.map_or_default(|rule| rule.name.clone());
        let name = self.typed("Invoices", name, window, cx);
        let (conditions, actions) = match rule {
            Some(rule) => (
                rule.conditions
                    .iter()
                    .map(|condition| self.condition_row(Some(condition), window, cx))
                    .collect(),
                rule.actions
                    .iter()
                    .map(|action| self.action_row(Some(action), window, cx))
                    .collect(),
            ),
            None => (
                vec![self.condition_row(None, window, cx)],
                vec![self.action_row(None, window, cx)],
            ),
        };
        name.input.update(cx, |name, cx| name.focus(window, cx));
        self.rule = Some(RuleForm {
            account,
            matches: rule.map_or(Matches::All, |rule| rule.matches),
            editing,
            name,
            conditions,
            actions,
            error: None,
            in_view: Rc::default(),
        });
        cx.notify();
    }

    fn close_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rule = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn save_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.rule else { return };
        let folders = self.mail.read(cx).store().mailboxes(form.account);
        let id = form.editing.as_ref().map(|(id, _)| *id);
        let saved = form.rule(&folders.unwrap_or_default(), cx).and_then(|rule| {
            self.mail.update(cx, |mail, cx| {
                mail.change_rules(|store| store.save_rule(id, rule).map(drop), cx)
            })
        });
        match saved {
            Ok(()) => {
                self.close_rule(window, cx);
                self.stamp(cx);
            }
            Err(problem) => {
                if let Some(form) = &mut self.rule {
                    form.error = Some(problem.into());
                }
                cx.notify();
            }
        }
    }

    fn move_rule(&mut self, id: RuleId, place: usize, cx: &mut Context<Self>) {
        let moved = self.mail.update(cx, |mail, cx| {
            mail.change_rules(|store| store.move_rule(id, place), cx)
        });
        self.report(format!("rule-{}", id.0), moved, cx);
    }

    fn confirm_delete_rule(&mut self, id: RuleId, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(format!("Delete \u{201c}{name}\u{201d}?"))
                .description("Mail it already moved or changed stays as it is.")
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Cancel")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        let deleted = this.mail.update(cx, |mail, cx| {
                            mail.change_rules(|store| store.delete_rule(id), cx)
                        });
                        this.report(format!("rule-{}", id.0), deleted, cx);
                    })
                    .ok();
                    true
                })
        });
    }

    fn rule_form(&self, form: &RuleForm, cx: &Context<Self>) -> Div {
        let space = cx.theme().spacing_tokens();
        let accounts = self.mail.read(cx).accounts();
        let folders = self.mail.read(cx).store().mailboxes(form.account);
        let folders: Rc<[(SharedString, String)]> = folders
            .unwrap_or_default()
            .into_iter()
            .map(|(_, folder)| (folder_label(&folder).into(), folder.name))
            .collect();
        let conditions = form.conditions.iter().enumerate();
        let actions = form.actions.iter().enumerate();
        v_flex()
            .relative()
            .w_full()
            .gap(space.lg)
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_rule(window, cx)))
            .child(labelled(
                "Name",
                text_field("rule-name".into(), "Name", &form.name),
                cx,
            ))
            .when(accounts.len() > 1, |fields| {
                fields.child(labelled(
                    "Account",
                    h_flex().child(rule_account(form, accounts, cx)),
                    cx,
                ))
            })
            .child(
                labelled(
                    "When",
                    h_flex().child(pick(
                        ("rule-matches".into(), "When"),
                        &MATCHES,
                        form.matches,
                        |form, matches| form.matches = matches,
                        cx,
                    )),
                    cx,
                )
                .children(
                    conditions.map(|(at, row)| condition_fields(at, row, form.conditions.len() > 1, cx)),
                )
                .child(
                    h_flex().child(more("add-condition", "Add condition").on_click(cx.listener(
                        |this, _, window, cx| {
                            let row = this.condition_row(None, window, cx);
                            this.change_form(|form| form.conditions.push(row), cx);
                        },
                    ))),
                ),
            )
            .child(
                labelled("Do this", div(), cx)
                    .children(
                        actions.map(|(at, row)| action_fields(at, row, &folders, form.actions.len() > 1, cx)),
                    )
                    .child(
                        h_flex().child(more("add-action", "Add action").on_click(cx.listener(
                            |this, _, window, cx| {
                                let row = this.action_row(None, window, cx);
                                this.change_form(|form| form.actions.push(row), cx);
                            },
                        ))),
                    ),
            )
            .children(form.error.clone().map(|error| {
                error_line(error.clone(), cx)
                    .id("rule-error")
                    .test_support()
                    .aria_label(error)
            }))
            .child(form_buttons(
                ("rule", "Save"),
                None,
                SettingsScreen::close_rule,
                SettingsScreen::save_rule,
                cx,
            ))
            .child(reveal(&self.scroll, &form.in_view, Rems::default(), cx))
    }

    fn change_form(&mut self, change: impl FnOnce(&mut RuleForm), cx: &mut Context<Self>) {
        if let Some(form) = &mut self.rule {
            form.error = None;
            change(form);
            cx.notify();
        }
    }
}

fn rule_menu(
    (id, rule): (RuleId, Rule),
    (place, last): (usize, usize),
    cx: &Context<SettingsScreen>,
) -> impl IntoElement {
    let this = cx.weak_entity();
    Button::new(SharedString::from(format!("rule-menu-{}", id.0)))
        .ghost()
        .size(theme::control_height())
        .rounded(theme::accounts::small_radius())
        .icon(Icon::new(IconName::Ellipsis))
        .accessibility_label(format!("{} actions", rule.name))
        .hint(Hint::new("Rule actions"), cx)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let item = |action: &str, icon, label, destroys| {
                item(format!("{action}-rule-{}", id.0), icon, label, destroys)
            };
            let (edited, name) = (rule.clone(), rule.name.clone());
            menu.item(item("edit", IconName::Pencil, "Edit", false).on_click(on_screen(
                &this,
                move |this, window, cx| {
                    this.edit_rule(edited.account, Some((id, edited.clone())), window, cx);
                },
            )))
            .item(
                item("raise", IconName::ArrowUp, "Move up", false)
                    .disabled(place == 0)
                    .on_click(on_screen(&this, move |this, _, cx| {
                        this.move_rule(id, place.saturating_sub(1), cx);
                    })),
            )
            .item(
                item("lower", IconName::ArrowDown, "Move down", false)
                    .disabled(place == last)
                    .on_click(on_screen(&this, move |this, _, cx| {
                        this.move_rule(id, place + 1, cx);
                    })),
            )
            .separator()
            .item(
                item("delete", IconName::Trash, "Delete\u{2026}", true).on_click(on_screen(
                    &this,
                    move |this, window, cx| {
                        this.confirm_delete_rule(id, name.clone(), window, cx);
                    },
                )),
            )
        })
}

/// A button that shows which of `options` is `chosen`, with a menu to pick another.
fn pick<T: Copy + PartialEq + 'static, F: Fn(&mut RuleForm, T) + 'static>(
    (id, name): (SharedString, &'static str),
    options: &'static [(T, &'static str)],
    chosen: T,
    set: F,
    cx: &Context<SettingsScreen>,
) -> impl IntoElement + use<T, F> {
    let at = options.iter().position(|(option, _)| *option == chosen);
    let shown = at.map_or("", |at| options[at].1);
    let choices = options.iter().enumerate().map(|(at, (_, label))| {
        let id = SharedString::from(format!("{id}-{at}"));
        (id, SharedString::from(*label))
    });
    let this = cx.weak_entity();
    let choose: Choose = Rc::new(move |at, _, cx| {
        let Some((option, _)) = options.get(at) else {
            return;
        };
        this.update(cx, |this, cx| this.change_form(|form| set(form, *option), cx))
            .ok();
    });
    let choices = choices.collect();
    choice_menu(menu_button(id, name, shown, cx), choices, at, choose)
}

fn rule_account(
    form: &RuleForm,
    accounts: &[AccountState],
    cx: &Context<SettingsScreen>,
) -> impl IntoElement + use<> {
    let ids: Vec<AccountId> = accounts.iter().map(|state| state.account.id).collect();
    let labels: Vec<SharedString> = accounts.iter().map(|state| state.label().into()).collect();
    let at = ids.iter().position(|id| *id == form.account);
    let shown = at.map_or_default(|at| labels[at].clone());
    let choices = ids
        .iter()
        .zip(labels)
        .map(|(id, label)| (format!("rule-account-{}", id.0).into(), label));
    let choices = choices.collect();
    let this = cx.weak_entity();
    let choose: Choose = Rc::new(move |at, _, cx| {
        let Some(&account) = ids.get(at) else { return };
        this.update(cx, |this, cx| this.change_form(|form| form.account = account, cx))
            .ok();
    });
    choice_menu(
        menu_button("rule-account", "Account", shown, cx),
        choices,
        at,
        choose,
    )
}

fn condition_fields(
    at: usize,
    row: &ConditionRow,
    removable: bool,
    cx: &Context<SettingsScreen>,
) -> impl IntoElement + use<> {
    let id = |part: &str| SharedString::from(format!("rule-condition-{at}-{part}"));
    let set = move |form: &mut RuleForm, change: &dyn Fn(&mut ConditionRow)| {
        if let Some(row) = form.conditions.get_mut(at) {
            change(row);
        }
    };
    let text = !matches!(row.field, Field::Size | Field::Attachment);
    line(cx)
        .child(pick(
            (id("field"), "Condition on"),
            &FIELDS,
            row.field,
            move |form, field| set(form, &|row| row.field = field),
            cx,
        ))
        .when(row.field == Field::Header, |line| {
            line.child(
                text_field(id("header"), "Name of the header", &row.header)
                    .flex_1()
                    .min_w(theme::rule_value_width()),
            )
        })
        .when(text, |line| {
            line.child(pick(
                (id("operator"), "How it compares"),
                &OPERATORS,
                row.operator,
                move |form, operator| set(form, &|row| row.operator = operator),
                cx,
            ))
        })
        .when(row.field == Field::Size, |line| {
            line.child(pick(
                (id("over"), "How it compares"),
                &SIZES,
                row.over,
                move |form, over| set(form, &|row| row.over = over),
                cx,
            ))
        })
        .when(row.field == Field::Attachment, |line| {
            line.child(pick(
                (id("attached"), "Attachment"),
                &ATTACHED,
                row.attached,
                move |form, attached| set(form, &|row| row.attached = attached),
                cx,
            ))
        })
        .map(|line| match row.field {
            Field::Attachment => line.child(div().flex_1()),
            _ => {
                let name = match row.field {
                    Field::Size => "Size, such as 5 MB",
                    _ => "What to look for",
                };
                line.child(
                    text_field(id("value"), name, &row.value)
                        .flex_1()
                        .min_w(theme::rule_value_width()),
                )
            }
        })
        .child(
            less(id("remove"), "Remove condition", removable, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.change_form(
                        |form| {
                            if at < form.conditions.len() {
                                form.conditions.remove(at);
                            }
                        },
                        cx,
                    );
                },
            )),
        )
}

fn action_fields(
    at: usize,
    row: &ActionRow,
    folders: &Rc<[(SharedString, String)]>,
    removable: bool,
    cx: &Context<SettingsScreen>,
) -> impl IntoElement + use<> {
    let id = |part: &str| SharedString::from(format!("rule-action-{at}-{part}"));
    let to_folder = matches!(row.deed, Deed::Move | Deed::Copy);
    line(cx)
        .child(pick(
            (id("deed"), "Action"),
            &DEEDS,
            row.deed,
            move |form, deed| {
                if let Some(row) = form.actions.get_mut(at) {
                    row.deed = deed;
                }
            },
            cx,
        ))
        .when(to_folder, |line| {
            let chosen = folders
                .iter()
                .position(|(_, name)| row.folder.as_ref() == Some(name));
            let shown = chosen.map_or("Choose a folder".into(), |at| folders[at].0.clone());
            let choices = folders.iter().map(|(label, name)| {
                (
                    SharedString::from(format!("{}-{name}", id("folder"))),
                    label.clone(),
                )
            });
            let choices = choices.collect();
            let (this, folders) = (cx.weak_entity(), folders.clone());
            let choose: Choose = Rc::new(move |place, _, cx| {
                let Some((_, name)) = folders.get(place) else {
                    return;
                };
                this.update(cx, |this, cx| {
                    this.change_form(
                        |form| {
                            if let Some(row) = form.actions.get_mut(at) {
                                row.folder = Some(name.clone());
                            }
                        },
                        cx,
                    );
                })
                .ok();
            });
            let button = menu_button(id("folder"), "Folder", shown, cx);
            line.child(choice_menu(button, choices, chosen, choose))
        })
        .map(|line| match row.deed {
            Deed::Tag => line.child(
                text_field(id("tag"), "Tag", &row.tag)
                    .flex_1()
                    .min_w(theme::rule_value_width()),
            ),
            _ => line.child(div().flex_1()),
        })
        .child(
            less(id("remove"), "Remove action", removable, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.change_form(
                        |form| {
                            if at < form.actions.len() {
                                form.actions.remove(at);
                            }
                        },
                        cx,
                    );
                },
            )),
        )
}

/// The controls of one condition or action, which wrap when they don't fit side by side.
fn line(cx: &Context<SettingsScreen>) -> Div {
    h_flex().w_full().flex_wrap().gap(cx.theme().spacing_tokens().sm)
}

fn text_field(id: SharedString, label: &'static str, typed: &Typed) -> impl IntoElement + Styled + use<> {
    div().id(id).test_support().w_full().child(
        Input::new(&typed.input)
            .min_h(theme::form_control_height())
            .aria_label(label),
    )
}

fn more(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .icon(Icon::new(IconName::Plus))
        .label(label)
}

fn less(id: SharedString, label: &'static str, enabled: bool, cx: &Context<SettingsScreen>) -> Button {
    Button::new(id)
        .ghost()
        .size(theme::control_height())
        .rounded(theme::accounts::small_radius())
        .icon(Icon::new(IconName::Close))
        .accessibility_label(label)
        .disabled(!enabled)
        .hint(Hint::new(label), cx)
}

fn label_of<T: PartialEq>(options: &[(T, &'static str)], value: &T) -> &'static str {
    let option = options.iter().find(|(option, _)| option == value);
    option.map_or("", |(_, label)| label)
}

/// A rule in one line: what it looks for, then what it does.
fn summary(rule: &Rule, folders: &[(MailboxId, Mailbox)]) -> String {
    let conditions = rule.conditions.iter().map(|condition| match condition {
        Condition::Text {
            field,
            operator,
            value,
        } => {
            let field = match field {
                TextField::From => "From",
                TextField::Recipients => "To or Cc",
                TextField::Subject => "Subject",
                TextField::Header(name) => name,
            };
            format!(
                "{field} {} \u{201c}{value}\u{201d}",
                label_of(&OPERATORS, operator)
            )
        }
        Condition::LargerThan(bytes) => format!("Over {}", shown_size(*bytes)),
        Condition::SmallerThan(bytes) => format!("Under {}", shown_size(*bytes)),
        Condition::Attachment(true) => "Has an attachment".to_owned(),
        Condition::Attachment(false) => "Has no attachment".to_owned(),
    });
    let place = |name: &String| {
        let folder = folders.iter().find(|(_, folder)| folder.name == *name);
        folder.map_or(name.clone(), |(_, folder)| folder_label(folder))
    };
    let actions = rule.actions.iter().map(|action| match action {
        RuleAction::Move(folder) => format!("move to {}", place(folder)),
        RuleAction::Copy(folder) => format!("copy to {}", place(folder)),
        RuleAction::MarkRead => "mark as read".to_owned(),
        RuleAction::Flag => "flag".to_owned(),
        RuleAction::Tag(tag) => format!("tag {tag}"),
        RuleAction::Delete => "delete".to_owned(),
        RuleAction::Stop => "stop".to_owned(),
    });
    let between = match rule.matches {
        Matches::All => " and ",
        Matches::Any => " or ",
    };
    let (conditions, actions): (Vec<_>, Vec<_>) = (conditions.collect(), actions.collect());
    format!("{} \u{b7} {}", conditions.join(between), actions.join(", "))
}

/// The bytes of a size typed as `500 KB` or `5 MB`; a number alone is in megabytes.
fn size_of(typed: &str) -> Option<u64> {
    let typed = typed.trim().to_ascii_lowercase();
    let unit = typed.find(|c: char| !c.is_ascii_digit()).unwrap_or(typed.len());
    let (number, unit) = typed.split_at(unit);
    let unit = match unit.trim() {
        "" | "m" | "mb" => MIB,
        "k" | "kb" => KIB,
        "b" => 1,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(unit)
}

/// `bytes` as [`size_of`] reads it back.
fn shown_size(bytes: u64) -> String {
    match bytes {
        bytes if bytes > 0 && bytes % MIB == 0 => format!("{} MB", bytes / MIB),
        bytes if bytes > 0 && bytes % KIB == 0 => format!("{} KB", bytes / KIB),
        bytes => format!("{bytes} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_read_as_it_is_shown() {
        for bytes in [0, 1500, 500 * KIB, 5 * MIB] {
            assert_eq!(size_of(&shown_size(bytes)), Some(bytes), "{bytes}");
        }
        assert_eq!(
            ["5", " 300kb ", "5 TB", "", "big"].map(size_of),
            [Some(5 * MIB), Some(300 * KIB), None, None, None]
        );
    }
}
