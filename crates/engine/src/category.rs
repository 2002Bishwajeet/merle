//! The category each message in an Inbox is filed under (#175): the user's rule for its sender,
//! else the first tab whose rules take it (#692), else a model that learns from the user's moves.
//!
//! A category is a view and nothing more. What the sender wrote can steer which one mail lands
//! in, so nothing may trust mail for its category (ADR-0008, "Signal").

use std::borrow::Cow;

use crate::junk::{JUDGE_UP_TO, junk_tokens};
use crate::{
    AccountId, Address, Envelope, Error, HeaderMarks, ImapSession, LocalStore, Mailbox, MessageId,
    MessageSummary, Result, Uid, fetch_body_up_to, is_automated,
};

/// A tab over the Inbox. The user's order and names are in [`Categories`](crate::Categories).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Category {
    #[default]
    Primary,
    Updates,
    Promotions,
    Social,
    Forums,
    /// One the user made, by a number no other tab gets, even once it is deleted.
    Own(u32),
}

impl Category {
    pub const BUILT_IN: [Category; 5] = [
        Self::Primary,
        Self::Updates,
        Self::Promotions,
        Self::Social,
        Self::Forums,
    ];

    /// The name the store keeps it under.
    pub fn key(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::Primary => "primary",
            Self::Updates => "updates",
            Self::Promotions => "promotions",
            Self::Social => "social",
            Self::Forums => "forums",
            Self::Own(id) => return Cow::Owned(format!("own-{id}")),
        })
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let own = || key.strip_prefix("own-")?.parse().ok().map(Self::Own);
        let mut known = Self::BUILT_IN.into_iter().chain(own());
        known.find(|category| category.key() == key)
    }

    /// The name it comes with; one of the user's own always has the name they gave it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Primary => "Primary",
            Self::Updates => "Updates",
            Self::Promotions => "Promotions",
            Self::Social => "Social",
            Self::Forums => "Forums",
            Self::Own(_) => "Tab",
        }
    }

    /// The keyword its mail carries on the server once the user opts in; none in Primary or in a
    /// tab of the user's own.
    pub fn keyword(self) -> Option<String> {
        match self {
            Self::Primary | Self::Own(_) => None,
            built_in => Some(format!("$RM-{}", built_in.label())),
        }
    }
}

/// The most rules all tabs have together: each message is held against every one.
pub const MAX_TAB_RULES: usize = 200;

/// The longest List-Id kept, in bytes (RFC 2919 §3).
const MAX_LIST_ID: usize = 255;

/// What sends a message to a tab of the user's own. Any rule of the tab is enough.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabRule {
    /// Its sender's address, or the domain of it or one above that.
    From(String),
    /// These words in a row in its subject, whole and without regard to case.
    Subject(String),
    /// The mailing list it was posted to, by List-Id or address.
    List(String),
}

impl TabRule {
    /// The rule without what surrounds an address, a domain or a list where people copy it from.
    pub fn tidied(self) -> std::result::Result<Self, TabRefused> {
        let refused = |value: &str| Err(TabRefused::BadRule(value.to_owned()));
        match self {
            Self::From(value) => {
                let from = bare(&value);
                let from = from.strip_prefix('@').unwrap_or(&from).trim_matches('.');
                let whole = !from.is_empty() && !from.contains(char::is_whitespace);
                if whole && !from.starts_with('@') && !from.ends_with('@') {
                    Ok(Self::From(from.to_owned()))
                } else {
                    refused(&value)
                }
            }
            Self::Subject(value) if words(&value).trim().is_empty() => refused(&value),
            Self::Subject(value) => Ok(Self::Subject(value.trim().to_owned())),
            Self::List(value) => match bare(&value) {
                list if list.is_empty() || list.contains(char::is_whitespace) => refused(&value),
                list => Ok(Self::List(list)),
            },
        }
    }

    /// Whether the rule, [`tidied`](Self::tidied), takes a message.
    pub fn takes(&self, envelope: &Envelope) -> bool {
        match self {
            Self::From(from) => envelope.from.iter().any(|sender| {
                let email = sender.email.trim().to_lowercase();
                if from.contains('@') {
                    email == *from
                } else {
                    is_under(domain_of(&email), from)
                }
            }),
            Self::Subject(wanted) => {
                let subject = envelope.subject.as_deref().unwrap_or_default();
                words(subject).contains(&words(wanted))
            }
            Self::List(list) => {
                let id = envelope.list_id.as_deref();
                id.is_some_and(|id| id.replace('@', ".") == list.replace('@', "."))
            }
        }
    }
}

/// `value` in lower case, or what it has in angle brackets.
fn bare(value: &str) -> String {
    let inner = value.rsplit_once('<').and_then(|(_, rest)| rest.split_once('>'));
    inner.map_or(value, |(inner, _)| inner).trim().to_lowercase()
}

/// The words of `text` in lower case, each between two spaces.
fn words(text: &str) -> String {
    let words = text.split(|c: char| !c.is_alphanumeric());
    let mut spaced = " ".to_owned();
    for word in words.filter(|word| !word.is_empty()) {
        spaced.push_str(&word.to_lowercase());
        spaced.push(' ');
    }
    spaced
}

/// The List-Id among the header `fields` (RFC 2919), in lower case and without what describes it.
pub fn list_id(fields: &[(String, String)]) -> Option<String> {
    let (_, value) = fields
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("List-Id"))?;
    Some(bare(value)).filter(|id| !id.is_empty() && id.len() <= MAX_LIST_ID)
}

/// Why a change to the tabs isn't made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TabRefused {
    #[error("A tab needs a name.")]
    NoName,
    #[error("There is a tab called {0} already.")]
    NameUsed(String),
    #[error("All tabs together can have {} rules.", MAX_TAB_RULES)]
    TooManyRules,
    #[error("No message can be found by {0:?}.")]
    BadRule(String),
    #[error("Primary is always the first tab.")]
    PrimaryIsFirst,
    #[error("Only a tab of your own can have rules or be deleted.")]
    BuiltIn,
    #[error("That tab was deleted.")]
    Deleted,
}

/// The domains social networks send their notifications from, and any domain under them.
const SOCIAL_DOMAINS: [&str; 16] = [
    "facebookmail.com",
    "facebook.com",
    "instagram.com",
    "threads.net",
    "linkedin.com",
    "twitter.com",
    "x.com",
    "bsky.app",
    "pinterest.com",
    "reddit.com",
    "redditmail.com",
    "tiktok.com",
    "snapchat.com",
    "tumblr.com",
    "nextdoor.com",
    "xing.com",
];

/// What the subject of a message about something the user did says, in lower case.
const TRANSACTION_WORDS: [&str; 22] = [
    "invoice",
    "receipt",
    "order confirm",
    "order has",
    "has shipped",
    "out for delivery",
    "been delivered",
    "tracking number",
    "booking confirm",
    "reservation confirm",
    "boarding pass",
    "itinerary",
    "payment received",
    "payment confirm",
    "verification code",
    "security code",
    "sign-in code",
    "one-time code",
    "password reset",
    "reset your password",
    "security alert",
    "statement is ready",
];

/// The schema.org types of a transaction; any kind of reservation is one too.
const TRANSACTION_TYPES: [&str; 3] = ["Order", "ParcelDelivery", "Invoice"];

/// The category the rules give a message, from its header and the markup of its `html` body once
/// that is at hand; `None` leaves it to the model. `known_sender`: the user wrote to the sender.
///
/// Only a campaign's category depends on `html`, so any other a call without it gives stands.
pub fn category_by_rules(envelope: &Envelope, known_sender: bool, html: Option<&str>) -> Option<Category> {
    let marks = envelope.marks;
    let automated = envelope.from.iter().any(is_automated);
    let transaction =
        marks.automatic || is_transaction(envelope.subject.as_deref()) || html.is_some_and(marks_transaction);
    if known_sender && !automated && !marks.sent_in_bulk() {
        Some(Category::Primary)
    } else if marks.discussion {
        Some(Category::Forums)
    } else if envelope.from.iter().any(is_social) {
        Some(Category::Social)
    } else if transaction {
        Some(Category::Updates)
    } else if marks.unsubscribe && (marks.bulk || marks.campaign) {
        Some(Category::Promotions)
    } else if automated {
        Some(Category::Updates)
    } else {
        None
    }
}

fn is_social(sender: &Address) -> bool {
    let email = sender.email.to_lowercase();
    let domain = domain_of(&email);
    SOCIAL_DOMAINS.iter().any(|social| is_under(domain, social))
}

/// What follows the last `@` of an address, all of it without one.
pub fn domain_of(email: &str) -> &str {
    email.rsplit('@').next().unwrap_or_default()
}

/// Whether `domain` is `above` or a domain under it.
pub(crate) fn is_under(domain: &str, above: &str) -> bool {
    domain
        .strip_suffix(above)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

fn is_transaction(subject: Option<&str>) -> bool {
    let subject = subject.unwrap_or_default().to_lowercase();
    TRANSACTION_WORDS.iter().any(|words| subject.contains(words))
}

/// Whether `html` carries schema.org JSON-LD of a transaction, as shops and airlines add.
fn marks_transaction(html: &str) -> bool {
    html.split("application/ld+json")
        .skip(1)
        .filter_map(|script| script.split("</script").next())
        .flat_map(|json| json.split("\"@type\"").skip(1))
        .filter_map(|value| value.split('"').nth(1))
        .filter_map(|kind| kind.rsplit('/').next())
        .any(|kind| TRANSACTION_TYPES.contains(&kind) || kind.ends_with("Reservation"))
}

/// The model says nothing of a category before this many messages were moved to it.
const LEARN_CATEGORY_FROM: u32 = 5;
/// How sure the model must be.
const CERTAIN: f64 = 0.9;
/// What a word counts as seen in each category before it was.
const UNSEEN: f64 = 0.5;

/// What the model learns and judges a message by: the junk filter's words and what the header
/// says of how it was sent. The names of the categories are left out, so that a message can't
/// name the one it wants.
pub fn category_tokens(envelope: &Envelope, text: &str) -> Vec<String> {
    let marks = envelope.marks;
    let marks = [
        (marks.unsubscribe, "header:unsubscribe"),
        (marks.bulk, "header:bulk"),
        (marks.campaign, "header:campaign"),
    ];
    marks
        .into_iter()
        .filter(|&(marked, _)| marked)
        .map(|(_, token)| token.to_owned())
        .chain(junk_tokens(envelope, text).into_iter().filter(|token| {
            let word = token.rsplit(':').next().unwrap_or_default();
            Category::from_key(word).is_none()
        }))
        .collect()
}

/// Whether the model learned enough to tell some categories apart: enough of two. `messages`
/// counts those it learned from, by category.
pub fn category_model_is_ready(messages: &[(Category, u32)]) -> bool {
    let learned = messages.iter().filter(|&&(_, of)| of >= LEARN_CATEGORY_FROM);
    learned.count() >= 2
}

/// The category the model is sure of, by naive Bayes with every category as likely beforehand.
/// `messages` counts the messages it learned from by category, and each of `tokens` those with one
/// of the message's words, by category in the same order.
pub fn category_by_model(messages: &[(Category, u32)], tokens: &[Vec<u32>]) -> Option<Category> {
    if !category_model_is_ready(messages) {
        return None;
    }
    let learned: Vec<usize> = (0..messages.len())
        .filter(|&at| messages[at].1 >= LEARN_CATEGORY_FROM)
        .collect();
    let known: Vec<&Vec<u32>> = tokens
        .iter()
        .filter(|seen| learned.iter().any(|&at| seen[at] > 0))
        .collect();
    let scores: Vec<f64> = learned
        .iter()
        .map(|&at| {
            let of = f64::from(messages[at].1) + 2.0 * UNSEEN;
            known
                .iter()
                .map(|seen| ((f64::from(seen[at]) + UNSEEN) / of).ln())
                .sum()
        })
        .collect();
    let best = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let all: f64 = scores.iter().map(|score| (score - best).exp()).sum();
    let at = scores.iter().position(|&score| score == best)?;
    (1.0 / all >= CERTAIN).then(|| messages[learned[at]].0)
}

/// Where mail goes that neither the rules nor the model can tell: Updates when a machine sent it.
pub fn fallback_category(marks: HeaderMarks) -> Category {
    match marks.sent_in_bulk() {
        true => Category::Updates,
        false => Category::Primary,
    }
}

/// What [`CategoryStore::file_due`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filed {
    /// How many messages were filed.
    pub filed: usize,
    /// The messages still due, with what [`file_lacking`] fetches to file them.
    pub lacking: Vec<Lacking>,
}

/// A message to fetch more of before it is filed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacking {
    /// Stored before the store kept what its header says, of how it was sent or of its list.
    Header(MessageId),
    /// New mail that only its body can tell the category of.
    Body(MessageId),
}

/// What filing mail under categories needs of the store. Setting a category is all it can do.
pub trait CategoryStore: LocalStore {
    /// Files up to `limit` of the messages in the Inbox of `account` that have yet to be, the
    /// newest first, by what is stored of them. After those, it goes through the rest of the Inbox
    /// again if the tabs changed, but for what the user moved.
    fn file_due(&mut self, account: AccountId, limit: usize) -> Result<Filed>;

    /// Files `message` by what is stored of it and `header`, if that was fetched, unless it was
    /// filed meanwhile.
    fn file(&mut self, message: MessageId, header: Option<Envelope>) -> Result<()>;
}

/// Messages by their UID in one mailbox.
type Copies = Vec<(Uid, MessageId)>;

/// Fetches what each of `lacking` lacks and files it. One the server doesn't give it for is filed
/// by what is stored. All are messages of the account `imap` is logged in to. Only a lost
/// connection, a refused login, a busy server or a store error stops it, leaving the rest due.
/// Adds each message filed to `filed`, which counts them even when it stops early.
pub async fn file_lacking(
    imap: &mut impl ImapSession,
    store: &mut impl CategoryStore,
    lacking: Vec<Lacking>,
    filed: &mut usize,
) -> Result<()> {
    let mut file = |store: &mut _, message, header| -> Result<()> {
        CategoryStore::file(store, message, header)?;
        *filed += 1;
        Ok(())
    };
    let mut by_mailbox: Vec<(Mailbox, Copies)> = Vec::new();
    for lacking in lacking {
        match lacking {
            Lacking::Body(message) => match fetch_body_up_to(imap, store, message, JUDGE_UP_TO).await {
                Err(error) if error.ends_session() || matches!(error, Error::Store(_)) => {
                    return Err(error);
                }
                Ok(_) | Err(_) => file(store, message, None)?,
            },
            Lacking::Header(message) => match store.copy_of(message)? {
                Some((_, mailbox, uid)) => {
                    match by_mailbox.iter_mut().find(|(of, _)| of.name == mailbox.name) {
                        Some((_, copies)) => copies.push((uid, message)),
                        None => by_mailbox.push((mailbox, vec![(uid, message)])),
                    }
                }
                None => file(store, message, None)?,
            },
        }
    }
    for (mailbox, copies) in by_mailbox {
        let fetched = fetch_headers(imap, &mailbox, &copies).await;
        let mut headers = match fetched {
            Err(error) if error.ends_session() => return Err(error),
            fetched => fetched.unwrap_or_default(),
        };
        for (uid, message) in copies {
            let found = headers.iter().position(|header| header.uid == uid);
            file(store, message, found.map(|at| headers.swap_remove(at).envelope))?;
        }
    }
    Ok(())
}

async fn fetch_headers(
    imap: &mut impl ImapSession,
    mailbox: &Mailbox,
    copies: &[(Uid, MessageId)],
) -> Result<Vec<MessageSummary>> {
    let selected = imap.select(&mailbox.name).await?.uid_validity;
    if mailbox.sync.is_none_or(|sync| sync.uid_validity != selected) {
        return Ok(Vec::new());
    }
    let uids: Vec<Uid> = copies.iter().map(|&(uid, _)| uid).collect();
    imap.fetch_summaries_of(&uids).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::header_fields;

    /// A message from `from` with the header `fields`, one a line.
    fn envelope(from: &str, subject: &str, fields: &str) -> Envelope {
        Envelope {
            from: vec![Address {
                name: None,
                email: from.into(),
            }],
            subject: Some(subject.into()),
            marks: HeaderMarks::of(&header_fields(fields.as_bytes())),
            ..Envelope::default()
        }
    }

    fn ruled(from: &str, subject: &str, fields: &str) -> Option<Category> {
        category_by_rules(&envelope(from, subject, fields), false, None)
    }

    const ESP: &str = "List-Unsubscribe: <https://shop.example/u/1>\nFeedback-ID: 1:2:3:shop";

    #[test]
    fn rule_mail_to_a_list_is_forums() {
        for field in [
            "List-Id: Rust users <users.lists.example>",
            "List-Post: <mailto:users@lists.example>",
            "X-Discourse-Topic-Id: 42",
            "X-Google-Group-Id: 1234",
            "X-GitHub-Reason: mention",
        ] {
            assert_eq!(
                ruled("ann@lists.example", "Async traits", field),
                Some(Category::Forums),
                "{field}"
            );
        }
    }

    #[test]
    fn rule_a_list_post_field_that_refuses_posts_is_not_forums() {
        assert_eq!(ruled("news@shop.example", "Hello", "List-Post: NO"), None);
    }

    #[test]
    fn rule_a_campaign_with_a_list_id_is_promotions_as_mailchimp_sends_it() {
        let fields =
            "List-Id: Shop <1.shop.example>\nX-MC-User: 9\nList-Unsubscribe: <mailto:u@shop.example>";
        assert_eq!(
            ruled("hello@shop.example", "Winter sale", fields),
            Some(Category::Promotions)
        );
    }

    #[test]
    fn rule_a_social_network_is_social_and_a_lookalike_is_not() {
        let from = [
            "security@facebookmail.com",
            "messages-noreply@linkedin.com",
            "a@mail.instagram.com",
        ];
        for from in from {
            assert_eq!(
                ruled(from, "Someone replied", ESP),
                Some(Category::Social),
                "{from}"
            );
        }
        assert_eq!(ruled("ann@notfacebook.com", "Hi", ""), None);
    }

    #[test]
    fn rule_auto_generated_mail_is_updates() {
        assert_eq!(
            ruled(
                "ci@forge.example",
                "Build passed",
                "Auto-Submitted: auto-generated"
            ),
            Some(Category::Updates)
        );
    }

    #[test]
    fn rule_a_no_reply_sender_is_updates() {
        assert_eq!(
            ruled("no-reply@bank.example", "Hello", ""),
            Some(Category::Updates)
        );
    }

    #[test]
    fn rule_transactional_words_are_updates_even_from_a_campaign_service() {
        for subject in [
            "Your order 7 has shipped",
            "Invoice 2026-12",
            "Your verification code",
        ] {
            assert_eq!(
                ruled("hello@shop.example", subject, ESP),
                Some(Category::Updates),
                "{subject}"
            );
        }
    }

    #[test]
    fn rule_json_ld_of_a_transaction_is_updates() {
        let mail = envelope("hello@shop.example", "Thank you, Ada", ESP);
        for json in [
            r#"{"@context":"http://schema.org","@type":"Order"}"#,
            r#"{"@type" : "http://schema.org/ParcelDelivery"}"#,
            r#"[{"@type":["FlightReservation"]}]"#,
            r#"{"@type":"Invoice"}"#,
        ] {
            let html = format!("<p>Hi</p><script type=\"application/ld+json\">{json}</script>");
            assert_eq!(
                category_by_rules(&mail, false, Some(&html)),
                Some(Category::Updates),
                "{json}"
            );
        }
        let elsewhere = [
            r#"<script type="application/ld+json">{"@type":"Offer"}</script> "@type":"Order""#,
            r#"<p>{"@type":"Order"}</p>"#,
        ];
        for html in elsewhere {
            assert_eq!(
                category_by_rules(&mail, false, Some(html)),
                Some(Category::Promotions),
                "{html}"
            );
        }
    }

    #[test]
    fn rule_a_campaign_or_bulk_mail_to_unsubscribe_from_is_promotions() {
        let unsubscribe = "List-Unsubscribe: <https://shop.example/u/1>";
        for sent in [
            "Precedence: bulk",
            "Feedback-ID: 1:2:3:shop",
            "X-MC-User: 9",
            "X-SG-EID: abc",
            "X-MSFBL: abc",
        ] {
            assert_eq!(
                ruled(
                    "news@shop.example",
                    "Winter sale",
                    &format!("{unsubscribe}\n{sent}")
                ),
                Some(Category::Promotions),
                "{sent}"
            );
        }
        assert_eq!(ruled("news@shop.example", "Winter sale", unsubscribe), None);
    }

    #[test]
    fn rule_a_known_sender_writing_personally_is_primary_and_their_bulk_mail_is_not() {
        let known = |from: &str, fields: &str| {
            category_by_rules(&envelope(from, "Invoice for March", fields), true, None)
        };
        assert_eq!(
            [
                known("bob@example.com", ""),
                known("bob@example.com", "Feedback-ID: 1:2:3:AmazonSES"),
                known("bob@example.com", "List-Id: <users.lists.example>"),
                known("bob@example.com", "Auto-Submitted: auto-replied"),
                known("no-reply@example.com", ""),
            ],
            [
                Some(Category::Primary),
                Some(Category::Primary),
                Some(Category::Forums),
                Some(Category::Updates),
                Some(Category::Updates),
            ]
        );
    }

    #[test]
    fn rule_mail_nothing_is_known_of_is_left_open() {
        assert_eq!(ruled("zoe@elsewhere.example", "A question", ""), None);
    }

    #[test]
    fn mail_no_one_can_tell_goes_to_updates_when_a_machine_sent_it() {
        let marks = HeaderMarks {
            unsubscribe: true,
            ..HeaderMarks::default()
        };
        assert_eq!(
            [
                fallback_category(marks),
                fallback_category(HeaderMarks::default())
            ],
            [Category::Updates, Category::Primary]
        );
    }

    #[test]
    fn only_mail_in_a_built_in_tab_outside_primary_has_a_keyword() {
        assert_eq!(
            [Category::Primary, Category::Promotions, Category::Own(1)].map(Category::keyword),
            [None, Some("$RM-Promotions".to_owned()), None]
        );
    }

    #[test]
    fn every_tab_is_found_by_its_key_and_by_no_other_spelling_of_it() {
        for category in Category::BUILT_IN.into_iter().chain([Category::Own(12)]) {
            assert_eq!(Category::from_key(&category.key()), Some(category));
        }
        for key in [
            "own-",
            "own-012",
            "own-+12",
            "own--1",
            "own-4294967296",
            "Primary",
        ] {
            assert_eq!(Category::from_key(key), None, "{key}");
        }
    }

    /// What the model says of a message whose five words it saw in nine moves to Updates.
    fn modelled(primary: u32) -> Option<Category> {
        let messages = [(Category::Primary, primary), (Category::Updates, 9)];
        category_by_model(&messages, &vec![vec![0, 9]; 5])
    }

    #[test]
    fn the_model_says_nothing_until_it_learned_two_categories() {
        assert_eq!(
            [0, LEARN_CATEGORY_FROM - 1, LEARN_CATEGORY_FROM].map(modelled),
            [None, None, Some(Category::Updates)]
        );
    }

    #[test]
    fn the_model_leaves_mail_with_unknown_words_open() {
        let messages = Category::BUILT_IN.map(|category| (category, 10));
        assert_eq!(category_by_model(&messages, &vec![vec![0; 5]; 20]), None);
    }

    fn tidy(rule: TabRule) -> TabRule {
        rule.tidied().unwrap()
    }

    #[test]
    fn a_domain_rule_takes_the_domain_and_what_is_under_it_and_no_lookalike() {
        let takes =
            |rule: &str, from: &str| tidy(TabRule::From(rule.into())).takes(&envelope(from, "Hi", ""));
        for rule in ["example.org", "@example.org", " Example.ORG. "] {
            assert_eq!(
                [
                    "ann@example.org",
                    "Ann@Lists.Example.org",
                    "ann@badexample.org",
                    "ann@example.org.evil.example",
                    "example.org@evil.example",
                ]
                .map(|from| takes(rule, from)),
                [true, true, false, false, false],
                "{rule}"
            );
        }
    }

    #[test]
    fn an_address_rule_takes_that_address_only() {
        let rule = tidy(TabRule::From("Théo <Theo@Example.org>".into()));
        assert_eq!(
            [
                "theo@example.org",
                "THEO@EXAMPLE.ORG",
                "cleo.theo@example.org",
                "theo@lists.example.org"
            ]
            .map(|from| rule.takes(&envelope(from, "Hi", ""))),
            [true, true, false, false]
        );
    }

    #[test]
    fn a_subject_rule_takes_whole_words_in_a_row_without_regard_to_case() {
        let takes = |rule: &str, subject: &str| {
            tidy(TabRule::Subject(rule.into())).takes(&envelope("a@example.org", subject, ""))
        };
        assert_eq!(
            [
                takes("rehearsal", "Re: REHEARSAL, Tuesday"),
                takes("rehearsal", "Rehearsals"),
                takes("choir practice", "Choir - practice at 8"),
                takes("choir practice", "Practice with the choir"),
                takes("été", "ÉTÉ 2027"),
                takes("rehearsal", ""),
            ],
            [true, false, true, false, true, false]
        );
    }

    #[test]
    fn a_list_rule_takes_its_list_by_its_id_or_its_address() {
        let posted = |id: &str| Envelope {
            list_id: list_id(&header_fields(format!("List-Id: {id}").as_bytes())),
            ..Envelope::default()
        };
        let users = posted("Rust users <Users.lists.example>");
        for rule in [
            "users.lists.example",
            "users@lists.example",
            "Rust users <users.lists.example>",
        ] {
            let rule = tidy(TabRule::List(rule.into()));
            assert!(rule.takes(&users), "{rule:?}");
            assert!(!rule.takes(&posted("<other.users.lists.example>")), "{rule:?}");
            assert!(!rule.takes(&Envelope::default()), "{rule:?}");
        }
    }

    #[test]
    fn a_list_id_longer_than_the_rfc_allows_is_left_out() {
        let of = |id: String| list_id(&[("List-ID".into(), id)]);
        assert_eq!((of("a".repeat(256)), of(" <> ".into())), (None, None));
    }

    #[test]
    fn a_rule_that_could_take_no_message_or_every_one_is_refused() {
        for rule in [
            TabRule::From(" ".into()),
            TabRule::From("@".into()),
            TabRule::From(".".into()),
            TabRule::From("ann@".into()),
            TabRule::From("Ann Lee".into()),
            TabRule::Subject(" - ".into()),
            TabRule::List("<>".into()),
        ] {
            let refused = rule.clone().tidied();
            assert!(matches!(refused, Err(TabRefused::BadRule(_))), "{rule:?}");
        }
    }
}
