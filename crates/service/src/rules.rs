//! What a rule says of itself in one line, in English.

use engine::{Condition, Mailbox, MailboxId, MailboxRole, Matches, Operator, Rule, RuleAction, TextField};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

/// What `rule` looks for, then what it does. `folders` are those of its account.
pub fn words(rule: &Rule, folders: &[(MailboxId, Mailbox)]) -> String {
    let conditions: Vec<_> = rule.conditions.iter().map(condition).collect();
    let conditions = conditions.join(match rule.matches {
        Matches::All => " and ",
        Matches::Any => " or ",
    });
    let actions: Vec<_> = rule.actions.iter().map(|done| action(done, folders)).collect();
    format!("{conditions} · {}", actions.join(", "))
}

fn condition(condition: &Condition) -> String {
    match condition {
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
            let compares = match operator {
                Operator::Contains => "contains",
                Operator::ContainsNot => "does not contain",
                Operator::Is => "is",
                Operator::BeginsWith => "begins with",
                Operator::EndsWith => "ends with",
            };
            format!("{field} {compares} “{value}”")
        }
        Condition::LargerThan(bytes) => format!("Over {}", size(*bytes)),
        Condition::SmallerThan(bytes) => format!("Under {}", size(*bytes)),
        Condition::Attachment(true) => "Has an attachment".to_owned(),
        Condition::Attachment(false) => "Has no attachment".to_owned(),
    }
}

fn action(action: &RuleAction, folders: &[(MailboxId, Mailbox)]) -> String {
    let place = |name: &str| {
        let role = folders.iter().find(|(_, folder)| folder.name == name);
        let role = role.and_then(|(_, folder)| folder.role).map(|role| match role {
            MailboxRole::Inbox => "Inbox",
            MailboxRole::Drafts => "Drafts",
            MailboxRole::Sent => "Sent",
            MailboxRole::Archive => "Archive",
            MailboxRole::Junk => "Junk",
            MailboxRole::Trash => "Trash",
        });
        role.unwrap_or(name).to_owned()
    };
    match action {
        RuleAction::Move(folder) => format!("move to {}", place(folder)),
        RuleAction::Copy(folder) => format!("copy to {}", place(folder)),
        RuleAction::MarkRead => "mark as read".to_owned(),
        RuleAction::Flag => "flag".to_owned(),
        RuleAction::Tag(tag) => format!("tag {tag}"),
        RuleAction::Delete => "delete".to_owned(),
        RuleAction::Stop => "stop".to_owned(),
    }
}

/// `bytes` in the unit they were typed in.
fn size(bytes: u64) -> String {
    match bytes {
        1 => "1 byte".to_owned(),
        bytes if bytes > 0 && bytes % MIB == 0 => format!("{} MB", number(bytes / MIB)),
        bytes if bytes > 0 && bytes % KIB == 0 => format!("{} KB", number(bytes / KIB)),
        bytes => format!("{} bytes", number(bytes)),
    }
}

/// `count` with its thousands apart, as in "5,040".
fn number(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}
