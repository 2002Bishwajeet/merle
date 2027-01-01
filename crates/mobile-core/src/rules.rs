//! An account's rules: what it does by itself with new Inbox mail, from the top down, and with a folder's mail when
//! asked. After a run the app wakes the sync, which does the same on the server.

use engine::{
    AccountId, Condition, Mailbox, MailboxId, Matches, Operator, Rule, RuleAction, RuleId, TextField,
};
use mail_service::{rules, run_rules_now, runtime};

use crate::sync::{Busy, not_fetched};
use crate::{MailError, MailStore, count};

#[uniffi::remote(Enum)]
pub enum Matches {
    All,
    Any,
}

/// How a condition compares what it looks at with what was typed, without regard to case.
#[uniffi::remote(Enum)]
pub enum Operator {
    Contains,
    ContainsNot,
    Is,
    BeginsWith,
    EndsWith,
}

/// What of an email a condition looks at.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RulePart {
    From,
    /// To and Cc.
    Recipients,
    Subject,
    Header {
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RuleCondition {
    Text {
        part: RulePart,
        operator: Operator,
        value: String,
    },
    LargerThan {
        bytes: u64,
    },
    SmallerThan {
        bytes: u64,
    },
    Attachment {
        there: bool,
    },
}

/// What a rule does with an email. A folder is given by its name.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RuleDeed {
    Move {
        folder: String,
    },
    Copy {
        folder: String,
    },
    MarkRead,
    Star,
    Tag {
        tag: String,
    },
    /// Moves it to Trash.
    Delete,
    /// No further rule gets it.
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct InboxRule {
    /// None for one that isn't kept yet.
    pub id: Option<u64>,
    pub account: u64,
    pub name: String,
    pub on: bool,
    pub matches: Matches,
    pub conditions: Vec<RuleCondition>,
    pub deeds: Vec<RuleDeed>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ListedRule {
    pub rule: InboxRule,
    /// What it looks for and does, in one line.
    pub words: String,
    /// It is passed over: a folder it puts mail in isn't there anymore.
    pub folder_gone: bool,
}

/// What a run of the rules on a folder did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RulesRun {
    /// How many messages it changed.
    pub changed: u64,
    /// None when it stopped before it changed anything.
    pub words: Option<String>,
    /// Why it didn't get to all of the mail.
    pub stopped: Option<String>,
}

#[uniffi::export]
impl MailStore {
    /// The rules of `account` in the order they run.
    pub fn rules(&self, account: u64) -> Result<Vec<ListedRule>, MailError> {
        let store = self.lock();
        let account = AccountId(account);
        let folders = store.mailboxes(account)?;
        let rules = store.rules(account)?.into_iter();
        Ok(rules.map(|(id, rule)| listed(id, rule, &folders)).collect())
    }

    /// Keeps `rule` in place of the one with its id, or as a new one after the others, and gives its id.
    pub fn save_rule(&self, rule: InboxRule) -> Result<u64, MailError> {
        let id = rule.id.map(RuleId);
        Ok(self.lock().save_rule(id, rule.into())?.0)
    }

    pub fn turn_rule_on(&self, rule: u64, on: bool) -> Result<(), MailError> {
        Ok(self.lock().enable_rule(RuleId(rule), on)?)
    }

    /// Has the rule run as number `place`, from 0, of its account's rules.
    pub fn move_rule(&self, rule: u64, place: u32) -> Result<(), MailError> {
        let place = usize::try_from(place).unwrap_or(usize::MAX);
        Ok(self.lock().move_rule(RuleId(rule), place)?)
    }

    pub fn delete_rule(&self, rule: u64) -> Result<(), MailError> {
        Ok(self.lock().delete_rule(RuleId(rule))?)
    }

    /// Runs the rules of its account that are on over all mail in `folder`. Without the account's `password`, a
    /// condition on what of an email isn't on this phone isn't met.
    pub fn run_rules(&self, folder: u64, password: Option<String>) -> Result<RulesRun, MailError> {
        let folder = MailboxId(folder);
        let (id, _) = crate::place_of(&self.lock(), folder)?.ok_or(MailError::Gone)?;
        let _busy = Busy::with(&self.shared.syncing, id);
        let account = self.account(id)?;
        let login = password
            .map(|password| self.login(id, Some(password)))
            .transpose()?;
        let login = login.map(|(_, login)| login);
        let running = run_rules_now(login, (&self.place.0, &self.place.1), id, folder);
        let (run, ended) = runtime().block_on(running);
        let words = match (run.changed, &ended) {
            (0, Ok(())) => Some("The rules had nothing to change".to_owned()),
            (0, Err(_)) => None,
            (1, _) => Some("Rules changed 1 message".to_owned()),
            (changed, _) => Some(format!("Rules changed {changed} messages")),
        };
        let stopped = ended.err().map(|error| {
            let why = not_fetched(&error, &account);
            format!("The rules didn't get to all of the mail. {why}")
        });
        Ok(RulesRun {
            changed: count(run.changed),
            words,
            stopped,
        })
    }
}

fn listed(id: RuleId, rule: Rule, folders: &[(MailboxId, Mailbox)]) -> ListedRule {
    let is_there = |name: &str| folders.iter().any(|(_, folder)| folder.name == name);
    let folder_gone = !rule.folders().all(is_there);
    ListedRule {
        words: rules::words(&rule, folders),
        folder_gone,
        rule: InboxRule {
            id: Some(id.0),
            account: rule.account.0,
            name: rule.name,
            on: rule.enabled,
            matches: rule.matches,
            conditions: rule.conditions.into_iter().map(RuleCondition::from).collect(),
            deeds: rule.actions.into_iter().map(RuleDeed::from).collect(),
        },
    }
}

impl From<InboxRule> for Rule {
    fn from(rule: InboxRule) -> Self {
        Self {
            account: AccountId(rule.account),
            name: rule.name,
            enabled: rule.on,
            matches: rule.matches,
            conditions: rule.conditions.into_iter().map(Condition::from).collect(),
            actions: rule.deeds.into_iter().map(RuleAction::from).collect(),
        }
    }
}

impl From<Condition> for RuleCondition {
    fn from(condition: Condition) -> Self {
        match condition {
            Condition::Text {
                field,
                operator,
                value,
            } => Self::Text {
                part: match field {
                    TextField::From => RulePart::From,
                    TextField::Recipients => RulePart::Recipients,
                    TextField::Subject => RulePart::Subject,
                    TextField::Header(name) => RulePart::Header { name },
                },
                operator,
                value,
            },
            Condition::LargerThan(bytes) => Self::LargerThan { bytes },
            Condition::SmallerThan(bytes) => Self::SmallerThan { bytes },
            Condition::Attachment(there) => Self::Attachment { there },
        }
    }
}

impl From<RuleCondition> for Condition {
    fn from(condition: RuleCondition) -> Self {
        match condition {
            RuleCondition::Text {
                part,
                operator,
                value,
            } => Self::Text {
                field: match part {
                    RulePart::From => TextField::From,
                    RulePart::Recipients => TextField::Recipients,
                    RulePart::Subject => TextField::Subject,
                    RulePart::Header { name } => TextField::Header(name),
                },
                operator,
                value,
            },
            RuleCondition::LargerThan { bytes } => Self::LargerThan(bytes),
            RuleCondition::SmallerThan { bytes } => Self::SmallerThan(bytes),
            RuleCondition::Attachment { there } => Self::Attachment(there),
        }
    }
}

impl From<RuleAction> for RuleDeed {
    fn from(action: RuleAction) -> Self {
        match action {
            RuleAction::Move(folder) => Self::Move { folder },
            RuleAction::Copy(folder) => Self::Copy { folder },
            RuleAction::MarkRead => Self::MarkRead,
            RuleAction::Flag => Self::Star,
            RuleAction::Tag(tag) => Self::Tag { tag },
            RuleAction::Delete => Self::Delete,
            RuleAction::Stop => Self::Stop,
        }
    }
}

impl From<RuleDeed> for RuleAction {
    fn from(deed: RuleDeed) -> Self {
        match deed {
            RuleDeed::Move { folder } => Self::Move(folder),
            RuleDeed::Copy { folder } => Self::Copy(folder),
            RuleDeed::MarkRead => Self::MarkRead,
            RuleDeed::Star => Self::Flag,
            RuleDeed::Tag { tag } => Self::Tag(tag),
            RuleDeed::Delete => Self::Delete,
            RuleDeed::Stop => Self::Stop,
        }
    }
}
