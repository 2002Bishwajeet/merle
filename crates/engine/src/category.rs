//! The category each message in an Inbox is filed under (#175): the user's rule for its sender,
//! else rules over its header, else a model that learns from the user's moves.
//!
//! A category is a view and nothing more. What the sender wrote can steer which one mail lands
//! in, so nothing may trust mail for its category (ADR-0008, "Signal").

use crate::junk::{JUDGE_UP_TO, junk_tokens};
use crate::{
    AccountId, Address, Envelope, Error, HeaderMarks, ImapSession, LocalStore, Mailbox, MessageId, Result,
    Uid, fetch_body_up_to, is_automated,
};

/// The categories, in the order they are shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Category {
    #[default]
    Primary,
    Updates,
    Promotions,
    Social,
    Forums,
}

impl Category {
    /// Its name, unless the user gave it another.
    pub fn label(self) -> &'static str {
        match self {
            Self::Primary => "Primary",
            Self::Updates => "Updates",
            Self::Promotions => "Promotions",
            Self::Social => "Social",
            Self::Forums => "Forums",
        }
    }

    /// The keyword its mail carries on the server once the user opts in; none in Primary.
    pub fn keyword(self) -> Option<String> {
        (self != Self::Primary).then(|| format!("$RM-{}", self.label()))
    }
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
    let domain = email.rsplit('@').next().unwrap_or_default();
    SOCIAL_DOMAINS.iter().any(|social| {
        domain
            .strip_suffix(social)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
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

/// Whether the model learned enough to tell some categories apart: enough of two.
pub fn category_model_is_ready(messages: [u32; 5]) -> bool {
    messages.iter().filter(|&&of| of >= LEARN_CATEGORY_FROM).count() >= 2
}

/// The category the model is sure of, by naive Bayes with every category as likely beforehand.
/// `messages` counts the messages it learned from and each of `tokens` those with one of the
/// message's words, by category in the order of [`Category::ALL`].
pub fn category_by_model(messages: [u32; 5], tokens: &[[u32; 5]]) -> Option<Category> {
    if !category_model_is_ready(messages) {
        return None;
    }
    let learned: Vec<usize> = (0..messages.len())
        .filter(|&at| messages[at] >= LEARN_CATEGORY_FROM)
        .collect();
    let known: Vec<&[u32; 5]> = tokens
        .iter()
        .filter(|seen| learned.iter().any(|&at| seen[at] > 0))
        .collect();
    let scores: Vec<f64> = learned
        .iter()
        .map(|&at| {
            known
                .iter()
                .map(|seen| ((f64::from(seen[at]) + UNSEEN) / (f64::from(messages[at]) + 2.0 * UNSEEN)).ln())
                .sum()
        })
        .collect();
    let best = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let all: f64 = scores.iter().map(|score| (score - best).exp()).sum();
    let at = scores.iter().position(|&score| score == best)?;
    (1.0 / all >= CERTAIN).then(|| Category::ALL[learned[at]])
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
    /// Stored before the store kept what a header says of how a message was sent.
    Header(MessageId),
    /// New mail that only its body can tell the category of.
    Body(MessageId),
}

/// What filing mail under categories needs of the store. Setting a category is all it can do.
pub trait CategoryStore: LocalStore {
    /// Files up to `limit` of the messages in the Inbox of `account` that have yet to be, the
    /// newest first, by what is stored of them.
    fn file_due(&mut self, account: AccountId, limit: usize) -> Result<Filed>;

    /// Files `message` by what is stored of it and `marks`, its header's if they were fetched,
    /// unless it was filed meanwhile.
    fn file(&mut self, message: MessageId, marks: Option<HeaderMarks>) -> Result<()>;
}

/// Messages by their UID in one mailbox.
type Copies = Vec<(Uid, MessageId)>;

/// Fetches what each of `lacking` lacks and files it. One the server doesn't give it for is filed
/// by what is stored. All are messages of the account `imap` is logged in to. Only a lost
/// connection, a refused login, a busy server or a store error stops it, leaving the rest due.
pub async fn file_lacking(
    imap: &mut impl ImapSession,
    store: &mut impl CategoryStore,
    lacking: Vec<Lacking>,
) -> Result<()> {
    let mut by_mailbox: Vec<(Mailbox, Copies)> = Vec::new();
    for lacking in lacking {
        match lacking {
            Lacking::Body(message) => match fetch_body_up_to(imap, store, message, JUDGE_UP_TO).await {
                Err(error) if error.ends_session() || matches!(error, Error::Store(_)) => {
                    return Err(error);
                }
                Ok(_) | Err(_) => store.file(message, None)?,
            },
            Lacking::Header(message) => match store.copy_of(message)? {
                Some((_, mailbox, uid)) => {
                    match by_mailbox.iter_mut().find(|(of, _)| of.name == mailbox.name) {
                        Some((_, copies)) => copies.push((uid, message)),
                        None => by_mailbox.push((mailbox, vec![(uid, message)])),
                    }
                }
                None => store.file(message, None)?,
            },
        }
    }
    for (mailbox, copies) in by_mailbox {
        let fetched = fetch_marks(imap, &mailbox, &copies).await;
        let marks = match fetched {
            Err(error) if error.ends_session() => return Err(error),
            fetched => fetched.unwrap_or_default(),
        };
        for (uid, message) in copies {
            let found = marks.iter().find(|(of, _)| *of == uid);
            store.file(message, found.map(|&(_, marks)| marks))?;
        }
    }
    Ok(())
}

async fn fetch_marks(
    imap: &mut impl ImapSession,
    mailbox: &Mailbox,
    copies: &[(Uid, MessageId)],
) -> Result<Vec<(Uid, HeaderMarks)>> {
    let selected = imap.select(&mailbox.name).await?.uid_validity;
    if mailbox.sync.is_none_or(|sync| sync.uid_validity != selected) {
        return Ok(Vec::new());
    }
    let uids: Vec<Uid> = copies.iter().map(|&(uid, _)| uid).collect();
    let summaries = imap.fetch_summaries_of(&uids).await?;
    Ok(summaries
        .into_iter()
        .map(|summary| (summary.uid, summary.envelope.marks))
        .collect())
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
    fn only_mail_outside_primary_has_a_keyword() {
        assert_eq!(
            [Category::Primary.keyword(), Category::Promotions.keyword()],
            [None, Some("$RM-Promotions".to_owned())]
        );
    }

    #[test]
    fn the_model_says_nothing_until_it_learned_two_categories() {
        let token = [0, 9, 0, 0, 0];
        assert_eq!(
            [
                category_by_model([0, 9, 0, 0, 0], &[token; 5]),
                category_by_model([LEARN_CATEGORY_FROM - 1, 9, 0, 0, 0], &[token; 5]),
                category_by_model([LEARN_CATEGORY_FROM, 9, 0, 0, 0], &[token; 5]),
            ],
            [None, None, Some(Category::Updates)]
        );
    }

    #[test]
    fn the_model_leaves_mail_with_unknown_words_open() {
        assert_eq!(category_by_model([10; 5], &[[0; 5]; 20]), None);
    }
}
