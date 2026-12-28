//! Message rules (#163): what the user has done to new mail that meets their conditions, as
//! Thunderbird's filters do, and to a folder's mail when they ask.

use std::collections::BTreeSet;

use mail_parser::HeaderForm;

use crate::actions::select;
use crate::bodies::Isolating;
use crate::{
    AccountId, Action, Address, BodyPart, Envelope, Flags, ImapSession, LocalStore, Mailbox, MailboxId,
    MailboxRole, Messages, Result, Section, StoreMode, Uid, UidRange, UidValidity, Undo, header_fields,
};

/// How many messages a run goes through between its writes to the store.
const RULED_PER_BATCH: usize = 100;

/// Local identifier of a rule, never given to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuleId(pub u64);

/// What happens to the mail of an account that meets some conditions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub account: AccountId,
    pub name: String,
    pub enabled: bool,
    pub matches: Matches,
    pub conditions: Vec<Condition>,
    pub actions: Vec<RuleAction>,
}

/// How many of its conditions a rule asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Matches {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Condition {
    /// Compared without regard to case.
    Text {
        field: TextField,
        operator: Operator,
        value: String,
    },
    /// Its size on the server is over this many bytes.
    LargerThan(u64),
    SmallerThan(u64),
    /// Whether it has an attachment.
    Attachment(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextField {
    From,
    /// To and Cc.
    Recipients,
    Subject,
    /// The header fields of this name.
    Header(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operator {
    Contains,
    ContainsNot,
    Is,
    BeginsWith,
    EndsWith,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleAction {
    /// To the folder of this name.
    Move(String),
    Copy(String),
    MarkRead,
    Flag,
    /// Adds this keyword, where the server keeps keywords.
    Tag(String),
    /// Moves it to Trash.
    Delete,
    /// Leaves the message to no further rule.
    Stop,
}

/// Why a rule isn't kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleRefused {
    #[error("A rule needs a name.")]
    NoName,
    #[error("Add a condition: a rule without one would take all mail.")]
    NoConditions,
    #[error("Say what each condition looks for.")]
    EmptyCondition,
    #[error("{0:?} isn't the name of a header.")]
    BadHeader(String),
    #[error("Add something to do with the mail.")]
    NoActions,
    #[error("Choose a folder.")]
    NoFolder,
    #[error("{0:?} can't be a tag: use one word of letters, digits, - and _.")]
    BadTag(String),
    #[error("A message can only go to one place: keep one move or delete.")]
    TwoPlaces,
    #[error("That rule was deleted.")]
    Deleted,
}

impl Rule {
    /// The rule without the space around what was typed and without an action given twice.
    pub fn tidied(self) -> std::result::Result<Self, RuleRefused> {
        let name = self.name.trim().to_owned();
        if name.is_empty() {
            return Err(RuleRefused::NoName);
        }
        if self.conditions.is_empty() {
            return Err(RuleRefused::NoConditions);
        }
        let conditions = self.conditions.into_iter().map(Condition::tidied);
        let conditions = conditions.collect::<std::result::Result<_, _>>()?;
        let mut actions = Vec::with_capacity(self.actions.len());
        for action in self.actions {
            let action = action.tidied()?;
            if !actions.contains(&action) {
                actions.push(action);
            }
        }
        if actions.is_empty() {
            return Err(RuleRefused::NoActions);
        }
        if actions.iter().filter(|action| action.takes_away()).count() > 1 {
            return Err(RuleRefused::TwoPlaces);
        }
        Ok(Self {
            name,
            conditions,
            actions,
            ..self
        })
    }

    pub fn takes(&self, mail: &RuleMail) -> bool {
        let mut met = self.conditions.iter().map(|condition| condition.is_met(mail));
        match self.matches {
            _ if self.conditions.is_empty() => false,
            Matches::All => met.all(|met| met),
            Matches::Any => met.any(|met| met),
        }
    }

    /// The folders the rule puts mail in.
    pub fn folders(&self) -> impl Iterator<Item = &str> {
        self.actions.iter().filter_map(|action| match action {
            RuleAction::Move(folder) | RuleAction::Copy(folder) => Some(folder.as_str()),
            _ => None,
        })
    }
}

impl Condition {
    fn tidied(self) -> std::result::Result<Self, RuleRefused> {
        let Self::Text {
            field,
            operator,
            value,
        } = self
        else {
            return Ok(self);
        };
        let value = value.trim().to_owned();
        if value.is_empty() {
            return Err(RuleRefused::EmptyCondition);
        }
        let field = match field {
            TextField::Header(name) => {
                let name = name.trim().trim_end_matches(':').to_owned();
                if name.is_empty() || !name.chars().all(|c| c.is_ascii_graphic() && c != ':') {
                    return Err(RuleRefused::BadHeader(name));
                }
                TextField::Header(name)
            }
            field => field,
        };
        Ok(Self::Text {
            field,
            operator,
            value,
        })
    }

    /// A condition on something that couldn't be had of the message isn't met.
    fn is_met(&self, mail: &RuleMail) -> bool {
        match self {
            Self::Text {
                field,
                operator,
                value,
            } => mail
                .texts(field)
                .is_some_and(|texts| operator.holds(&texts, value)),
            Self::LargerThan(bytes) => mail.size.is_some_and(|size| size > *bytes),
            Self::SmallerThan(bytes) => mail.size.is_some_and(|size| size < *bytes),
            Self::Attachment(wanted) => mail.attachment == Some(*wanted),
        }
    }
}

impl Operator {
    fn holds(self, texts: &[String], value: &str) -> bool {
        let value = value.to_lowercase();
        let any = |test: fn(&str, &str) -> bool| texts.iter().any(|text| test(&text.to_lowercase(), &value));
        match self {
            Self::Contains => any(|text, value| text.contains(value)),
            Self::ContainsNot => !any(|text, value| text.contains(value)),
            Self::Is => any(|text, value| text.trim() == value),
            Self::BeginsWith => any(|text, value| text.starts_with(value)),
            Self::EndsWith => any(|text, value| text.ends_with(value)),
        }
    }
}

impl RuleAction {
    fn tidied(self) -> std::result::Result<Self, RuleRefused> {
        match self {
            Self::Move(folder) | Self::Copy(folder) if folder.is_empty() => Err(RuleRefused::NoFolder),
            Self::Tag(tag) => {
                let tag = tag.trim().to_owned();
                let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '$' | '.');
                match !tag.is_empty() && tag.chars().all(allowed) {
                    true => Ok(Self::Tag(tag)),
                    false => Err(RuleRefused::BadTag(tag)),
                }
            }
            action => Ok(action),
        }
    }

    /// Whether the message leaves its folder.
    fn takes_away(&self) -> bool {
        matches!(self, Self::Move(_) | Self::Delete)
    }

    /// The flags it adds to a message.
    fn flags(&self) -> Option<Flags> {
        let mut flags = Flags::default();
        match self {
            Self::MarkRead => flags.seen = true,
            Self::Flag => flags.flagged = true,
            Self::Tag(tag) => flags.keywords.push(tag.clone()),
            Self::Move(_) | Self::Copy(_) | Self::Delete | Self::Stop => return None,
        }
        Some(flags)
    }
}

/// A message with what rules go by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleMail {
    pub envelope: Envelope,
    pub flags: Flags,
    /// The names of the folders that hold it.
    pub folders: Vec<String>,
    /// Its header fields as written; like the size and the attachment, `None` while they aren't stored.
    pub header: Option<Vec<(String, String)>>,
    pub size: Option<u64>,
    pub attachment: Option<bool>,
}

impl RuleMail {
    /// What a condition on `field` compares: one text for each address or header field.
    fn texts(&self, field: &TextField) -> Option<Vec<String>> {
        let envelope = &self.envelope;
        Some(match field {
            TextField::From => envelope.from.iter().flat_map(address_texts).collect(),
            TextField::Recipients => {
                let recipients = envelope.to.iter().chain(&envelope.cc);
                recipients.flat_map(address_texts).collect()
            }
            TextField::Subject => vec![envelope.subject.clone().unwrap_or_default()],
            TextField::Header(wanted) => {
                let fields = self.header.as_ref()?.iter();
                fields
                    .filter(|(name, _)| name.eq_ignore_ascii_case(wanted))
                    .map(|(_, value)| decoded(value))
                    .collect()
            }
        })
    }
}

/// A header value with its encoded words (RFC 2047) decoded, as the envelope has them.
fn decoded(value: &str) -> String {
    let parsed = HeaderForm::Text.parse(value.as_bytes());
    parsed.value().as_text().unwrap_or_default().to_owned()
}

/// An address as it may be looked for: alone, by its name, and as a header has it.
fn address_texts(address: &Address) -> Vec<String> {
    let email = address.email.clone();
    match &address.name {
        Some(name) => vec![format!("{name} <{email}>"), name.clone(), email],
        None => vec![email],
    }
}

/// What the conditions of some rules go by besides the envelope.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuleNeeds {
    pub header: bool,
    /// The size, or whether there is an attachment.
    pub structure: bool,
}

impl RuleNeeds {
    fn of(rules: &[Rule]) -> Self {
        let mut needs = Self::default();
        for condition in rules.iter().flat_map(|rule| &rule.conditions) {
            match condition {
                Condition::Text { field, .. } => needs.header |= matches!(field, TextField::Header(_)),
                Condition::LargerThan(_) | Condition::SmallerThan(_) | Condition::Attachment(_) => {
                    needs.structure = true;
                }
            }
        }
        needs
    }
}

/// Which mail to run rules on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleScope {
    /// What arrived in the Inbox since rules last ran there.
    NewMail,
    /// The mail in this mailbox, but for what is still to be run on as new mail.
    Mailbox(MailboxId),
}

/// A message that rules are still to go through, as the ones before left it.
struct Left<'a> {
    uid: Uid,
    mail: &'a RuleMail,
    flags: Flags,
    folders: BTreeSet<&'a str>,
}

impl<'a> Left<'a> {
    fn of((uid, mail): &'a (Uid, RuleMail)) -> Self {
        Self {
            uid: *uid,
            mail,
            flags: mail.flags.clone(),
            folders: mail.folders.iter().map(String::as_str).collect(),
        }
    }
}

/// Some mail of one mailbox to run rules on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleBatch {
    pub id: MailboxId,
    pub mailbox: Mailbox,
    pub uid_validity: UidValidity,
    /// Whether tags stay on mail in the mailbox.
    pub keeps_keywords: bool,
    /// The UIDs that are gone through once the batch is applied, with those of mail left out of it.
    pub span: UidRange,
    /// By UID, ascending.
    pub mail: Vec<(Uid, RuleMail)>,
}

impl RuleBatch {
    /// `None` for no `uids`.
    fn messages(&self, uids: impl Iterator<Item = Uid>) -> Option<Messages> {
        let uids: Vec<Uid> = uids.collect();
        (!uids.is_empty()).then(|| Messages {
            mailbox: self.mailbox.name.clone(),
            uid_validity: self.uid_validity,
            uids,
        })
    }

    /// What `rules`, in this order, do to the mail. Of what one rule does, flags come first, so that a
    /// copy has them, and the move or delete last: it leaves the message to no further rule. What a
    /// message is or has already isn't done again.
    fn actions<'a>(&'a self, rules: &'a [Rule]) -> Vec<Action> {
        let mut left: Vec<Left> = self.mail.iter().map(Left::of).collect();
        let mut actions = Vec::new();
        for rule in rules {
            let (mut taken, rest): (Vec<_>, Vec<_>) =
                left.into_iter().partition(|message| rule.takes(message.mail));
            left = rest;
            if taken.is_empty() {
                continue;
            }
            let flags = rule.actions.iter().filter_map(RuleAction::flags);
            for flags in flags.filter(|flags| self.keeps_keywords || flags.keywords.is_empty()) {
                let lacking = taken
                    .iter_mut()
                    .filter_map(|message| message.flags.apply(StoreMode::Add, &flags).then_some(message.uid));
                if let Some(messages) = self.messages(lacking) {
                    actions.push(Action::Flag {
                        messages,
                        mode: StoreMode::Add,
                        flags,
                    });
                }
            }
            for action in &rule.actions {
                let RuleAction::Copy(to) = action else {
                    continue;
                };
                let lacking = taken
                    .iter_mut()
                    .filter_map(|message| message.folders.insert(to).then_some(message.uid));
                if let Some(messages) = self.messages(lacking) {
                    let to = to.clone();
                    actions.push(Action::Copy { messages, to });
                }
            }
            let all = || self.messages(taken.iter().map(|message| message.uid));
            let away = rule.actions.iter().find_map(|action| match action {
                RuleAction::Move(to) if *to != self.mailbox.name => all().map(|messages| Action::Move {
                    messages,
                    to: to.clone(),
                }),
                RuleAction::Delete if self.mailbox.role != Some(MailboxRole::Trash) => {
                    all().map(|messages| Action::Trash { messages })
                }
                _ => None,
            });
            if away.is_none() && !rule.actions.contains(&RuleAction::Stop) {
                left.append(&mut taken);
                left.sort_by_key(|message| message.uid);
            }
            actions.extend(away);
        }
        actions
    }

    /// Fetches the parts of `needs` that aren't stored. One the server can't give stays unknown. An
    /// error that may pass, such as a lost connection or a FETCH turned away for now, is returned, as
    /// is a mailbox that can't be opened any more.
    async fn fetch(&mut self, imap: &mut impl ImapSession, needs: RuleNeeds) -> Result<()> {
        let Some(messages) = self.messages(self.mail.iter().map(|(uid, _)| *uid)) else {
            return Ok(());
        };
        select(imap, &messages).await?;
        let lacking = |mail: &[(Uid, RuleMail)], lacks: fn(&RuleMail) -> bool| -> Vec<Uid> {
            let lacking = mail.iter().filter(|(_, mail)| lacks(mail));
            lacking.map(|(uid, _)| *uid).collect()
        };
        if needs.header {
            let uids = lacking(&self.mail, |mail| mail.header.is_none());
            let mut isolating = Isolating::new(&uids);
            while let Some(part) = isolating.next_batch() {
                let fetched = imap.fetch_sections(part, &[Section::Header]).await;
                for (uid, sections) in given(isolating.found(part, fetched))? {
                    if let Some(mail) = self.at(uid) {
                        mail.header = sections.first().map(|raw| header_fields(raw));
                    }
                }
            }
        }
        if needs.structure {
            let uids = lacking(&self.mail, |mail| mail.size.is_none());
            let mut isolating = Isolating::new(&uids);
            while let Some(part) = isolating.next_batch() {
                let fetched = imap.fetch_structures(part).await;
                for structure in given(isolating.found(part, fetched))? {
                    if let Some(mail) = self.at(structure.uid) {
                        mail.size = Some(structure.size);
                        mail.attachment = Some(has_attachment(&structure.body));
                    }
                }
            }
        }
        Ok(())
    }

    fn lacks(&self, needs: RuleNeeds) -> bool {
        self.mail
            .iter()
            .any(|(_, mail)| needs.header && mail.header.is_none() || needs.structure && mail.size.is_none())
    }

    fn at(&mut self, uid: Uid) -> Option<&mut RuleMail> {
        let at = self.mail.binary_search_by_key(&uid, |(uid, _)| *uid).ok()?;
        Some(&mut self.mail[at].1)
    }
}

/// `fetched`, or nothing for an error that a later attempt meets too.
fn given<T: Default>(fetched: Result<T>) -> Result<T> {
    match fetched {
        Err(error) if error.is_retried() => Err(error),
        fetched => Ok(fetched.unwrap_or_default()),
    }
}

fn has_attachment(part: &BodyPart) -> bool {
    part.attachment || part.parts.iter().any(has_attachment)
}

/// What running rules needs of the store, which keeps them.
pub trait RuleStore: LocalStore {
    /// The rules of `account` that are on, in order, but for those whose folder is gone.
    fn rules_to_run(&self, account: AccountId) -> Result<Vec<Rule>>;

    /// The next up to `limit` messages of `scope` past the UID `after`, with what of `needs` is
    /// stored. `None` when there are none left.
    fn mail_to_rule(
        &self,
        account: AccountId,
        scope: RuleScope,
        after: Option<Uid>,
        needs: RuleNeeds,
        limit: usize,
    ) -> Result<Option<RuleBatch>>;

    /// Queues `actions`, what the rules do to `batch`, and notes in the same transaction that rules ran
    /// on it, so it never is new mail to them again. How to take each action back, or `None` when
    /// another run got to this new mail first, and nothing is done.
    fn apply_rules(
        &mut self,
        account: AccountId,
        scope: RuleScope,
        batch: &RuleBatch,
        actions: &[Action],
    ) -> Result<Option<Vec<Undo>>>;
}

/// What a run of the rules did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleRun {
    /// How many messages it changed.
    pub changed: usize,
    /// How to take it back, in this order.
    pub undo: Vec<Undo>,
}

/// Runs the rules of `account` on the mail in `scope`, the oldest first, and queues what they do for a
/// replay to make on the server. What the conditions go by and the store lacks is fetched on a session
/// `connect` opens; without one, as for a POP3 account, whose mail is stored whole, it stays unknown.
///
/// Adds what it did to `run`, which holds it even when an error stops it. New mail it didn't get to
/// stays for the next run. Between batches it waits for `pause`, told whether the last one changed any
/// mail, so that a folder of any size leaves the thread and the store to others.
pub async fn run_rules<S: ImapSession, C: Future<Output = Result<S>>>(
    connect: Option<impl Fn() -> C>,
    store: &mut impl RuleStore,
    account: AccountId,
    scope: RuleScope,
    run: &mut RuleRun,
    pause: impl AsyncFn(bool),
) -> Result<()> {
    let rules = store.rules_to_run(account)?;
    if rules.is_empty() && scope != RuleScope::NewMail {
        return Ok(());
    }
    let needs = RuleNeeds::of(&rules);
    let (mut session, mut after) = (None, None);
    while let Some(mut batch) = store.mail_to_rule(account, scope, after, needs, RULED_PER_BATCH)? {
        if let Some(connect) = &connect
            && batch.lacks(needs)
        {
            let imap = match &mut session {
                Some(imap) => imap,
                None => session.insert(connect().await?),
            };
            batch.fetch(imap, needs).await?;
        }
        let actions = batch.actions(&rules);
        let applied = match actions.is_empty() && scope != RuleScope::NewMail {
            true => None,
            false => store.apply_rules(account, scope, &batch, &actions)?,
        };
        let wrote = applied.as_ref().is_some_and(|undo| !undo.is_empty());
        if let Some(undo) = applied {
            let changed = actions.iter().filter_map(Action::messages);
            let changed: BTreeSet<Uid> = changed.flat_map(|messages| &messages.uids).copied().collect();
            run.changed += changed.len();
            run.undo.splice(0..0, undo.into_iter().rev());
        }
        pause(wrote).await;
        after = Some(batch.span.last());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.into(),
        }
    }

    fn mail() -> RuleMail {
        RuleMail {
            envelope: Envelope {
                from: vec![address(Some("Ann Lee"), "ann@shop.example")],
                to: vec![address(None, "me@example.org")],
                cc: vec![address(Some("Team"), "team@example.org")],
                subject: Some("Your Invoice 42".into()),
                ..Envelope::default()
            },
            flags: Flags::default(),
            folders: vec!["Here".into()],
            header: Some(vec![
                ("X-Mailer".into(), "Teapot 1".into()),
                ("X-Mailer".into(), "Kettle 2".into()),
                (
                    "Reply-To".into(),
                    "=?UTF-8?Q?J=C3=BCrgen?= =?ISO-8859-1?Q?_M=FCller?= <j@x.example>".into(),
                ),
            ]),
            size: Some(5000),
            attachment: Some(true),
        }
    }

    fn text(field: TextField, operator: Operator, value: &str) -> Condition {
        Condition::Text {
            field,
            operator,
            value: value.into(),
        }
    }

    fn rule(conditions: Vec<Condition>, actions: Vec<RuleAction>) -> Rule {
        Rule {
            account: AccountId(1),
            name: "Invoices".into(),
            enabled: true,
            matches: Matches::All,
            conditions,
            actions,
        }
    }

    #[test]
    fn a_condition_matches_by_its_field_and_operator() {
        use Operator::{BeginsWith, Contains, ContainsNot, EndsWith, Is};
        use TextField::{From, Header, Recipients, Subject};
        let mailer = || Header("x-mailer".into());
        let reply_to = || Header("Reply-To".into());
        let absent = || Header("X-Priority".into());
        for (condition, met) in [
            (text(From, Contains, "SHOP"), true),
            (text(From, Contains, "Ann Lee <ann@"), true),
            (text(From, Contains, "bob"), false),
            (text(From, ContainsNot, "shop"), false),
            (text(From, ContainsNot, "bob"), true),
            (text(From, Is, "ANN@shop.example"), true),
            (text(From, Is, "ann lee"), true),
            (text(From, Is, "ann"), false),
            (text(From, BeginsWith, "ann@"), true),
            (text(From, BeginsWith, "shop"), false),
            (text(From, EndsWith, "@shop.example"), true),
            (text(From, EndsWith, "ann"), false),
            (text(Recipients, Is, "me@example.org"), true),
            (text(Recipients, Is, "team@example.org"), true),
            (text(Recipients, ContainsNot, "team"), false),
            (text(Recipients, Contains, "ann"), false),
            (text(Subject, Contains, "invoice"), true),
            (text(Subject, ContainsNot, "invoice"), false),
            (text(Subject, Is, "your invoice 42"), true),
            (text(Subject, Is, "invoice"), false),
            (text(Subject, BeginsWith, "your"), true),
            (text(Subject, EndsWith, "42"), true),
            (text(mailer(), Contains, "kettle"), true),
            (text(mailer(), Is, "teapot 1"), true),
            (text(mailer(), ContainsNot, "kettle"), false),
            (text(reply_to(), Is, "Jürgen Müller <j@x.example>"), true),
            (text(reply_to(), ContainsNot, "jürgen"), false),
            (text(absent(), Contains, "1"), false),
            (text(absent(), ContainsNot, "1"), true),
            (Condition::LargerThan(4999), true),
            (Condition::LargerThan(5000), false),
            (Condition::SmallerThan(5001), true),
            (Condition::SmallerThan(5000), false),
            (Condition::Attachment(true), true),
            (Condition::Attachment(false), false),
        ] {
            assert_eq!(condition.is_met(&mail()), met, "{condition:?}");
        }
    }

    #[test]
    fn a_condition_on_what_is_unknown_is_not_met() {
        let unknown = RuleMail {
            header: None,
            size: None,
            attachment: None,
            ..mail()
        };
        for condition in [
            text(TextField::Header("X-Mailer".into()), Operator::ContainsNot, "x"),
            Condition::SmallerThan(u64::MAX),
            Condition::Attachment(false),
        ] {
            assert!(!condition.is_met(&unknown), "{condition:?}");
        }
    }

    #[test]
    fn a_rule_matches_all_or_any_of_its_conditions() {
        let one_of_two = vec![
            text(TextField::Subject, Operator::Contains, "invoice"),
            text(TextField::From, Operator::Contains, "bob"),
        ];
        let all = rule(one_of_two, vec![RuleAction::Flag]);
        let any = Rule {
            matches: Matches::Any,
            ..all.clone()
        };
        let none = rule(Vec::new(), vec![RuleAction::Flag]);
        assert_eq!(
            [all.takes(&mail()), any.takes(&mail()), none.takes(&mail())],
            [false, true, false]
        );
    }

    #[test]
    fn a_rule_that_could_not_do_what_it_says_is_refused() {
        let subject = || text(TextField::Subject, Operator::Contains, " invoice ");
        let refused = |conditions, actions| rule(conditions, actions).tidied().unwrap_err();
        let header = |name: &str| text(TextField::Header(name.into()), Operator::Is, "1");
        assert_eq!(
            [
                refused(vec![], vec![RuleAction::Flag]),
                refused(
                    vec![text(TextField::From, Operator::Is, " ")],
                    vec![RuleAction::Flag]
                ),
                refused(vec![header("X Mailer")], vec![RuleAction::Flag]),
                refused(vec![subject()], vec![]),
                refused(vec![subject()], vec![RuleAction::Copy(String::new())]),
                refused(vec![subject()], vec![RuleAction::Tag("to do".into())]),
                refused(
                    vec![subject()],
                    vec![RuleAction::Move("Bills".into()), RuleAction::Delete]
                ),
            ],
            [
                RuleRefused::NoConditions,
                RuleRefused::EmptyCondition,
                RuleRefused::BadHeader("X Mailer".into()),
                RuleRefused::NoActions,
                RuleRefused::NoFolder,
                RuleRefused::BadTag("to do".into()),
                RuleRefused::TwoPlaces,
            ]
        );
        let unnamed = Rule {
            name: " ".into(),
            ..rule(vec![subject()], vec![RuleAction::Flag])
        };
        assert_eq!(unnamed.tidied(), Err(RuleRefused::NoName));
        assert_eq!(
            rule(
                vec![subject(), header("X-Mailer:")],
                vec![RuleAction::Flag, RuleAction::Flag]
            )
            .tidied(),
            Ok(rule(
                vec![
                    text(TextField::Subject, Operator::Contains, "invoice"),
                    header("X-Mailer")
                ],
                vec![RuleAction::Flag]
            ))
        );
    }

    fn batch(role: Option<MailboxRole>, mail: Vec<RuleMail>) -> RuleBatch {
        let uid = |n| Uid::new(n).unwrap();
        RuleBatch {
            id: MailboxId(1),
            mailbox: Mailbox {
                name: "Here".into(),
                delimiter: None,
                role,
                spare_role: None,
                sync: None,
            },
            uid_validity: UidValidity::new(1).unwrap(),
            keeps_keywords: false,
            span: UidRange::new(uid(1), uid(9)).unwrap(),
            mail: (1..).map(uid).zip(mail).collect(),
        }
    }

    #[test]
    fn mail_already_where_or_as_a_rule_wants_it_is_left_alone() {
        let any = || vec![Condition::LargerThan(0)];
        let rules = [
            rule(
                any(),
                vec![
                    RuleAction::MarkRead,
                    RuleAction::Tag("work".into()),
                    RuleAction::Move("Here".into()),
                ],
            ),
            rule(any(), vec![RuleAction::Copy("Here".into()), RuleAction::Delete]),
        ];
        let read = RuleMail {
            flags: Flags {
                seen: true,
                ..Flags::default()
            },
            ..mail()
        };
        let trash = batch(Some(MailboxRole::Trash), vec![read]);
        assert_eq!(trash.actions(&rules), []);
    }
}
