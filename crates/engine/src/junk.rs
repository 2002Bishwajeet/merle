//! Junk mail (#164): the filter that learns what the user calls junk, and the server's verdict.
//!
//! The filter weighs each word by how often it came in junk and in good mail (Robinson's
//! smoothing) and combines the strongest words with Fisher's method, as Robinson describes in
//! "A Statistical Approach to the Spam Problem" (Linux Journal 107, 2003).

use std::collections::HashSet;

use crate::actions::select;
use crate::{
    AccountId, Envelope, Error, ImapSession, LocalStore, MailKey, MailboxRole, MessageId, Messages, Result,
    fetch_body_up_to,
};

/// The keywords a message carries on the server once the user, or the filter, called it junk or
/// not junk (registered for IMAP by RFC 5788).
pub const JUNK: &str = "$Junk";
pub const NOT_JUNK: &str = "$NotJunk";

/// Mail scored above this is junk.
pub const JUNK_ABOVE: f64 = 0.9;
/// The filter judges nothing until it has learned from this many junk and this many good
/// messages: fewer say more about the few than about the mail.
pub const LEARN_FROM: u32 = 10;

/// Robinson's `s` and `x`: how much, and what, is assumed of a word before it is seen.
const ASSUMED_WEIGHT: f64 = 0.45;
const ASSUMED: f64 = 0.5;
/// Words closer to undecided than this say nothing.
const LEAST_DEVIATION: f64 = 0.1;
const STRONGEST: usize = 150;
const MAX_TOKENS: usize = 1000;
const TOKEN_CHARS: std::ops::RangeInclusive<usize> = 3..=20;
/// A message that must be fetched whole to be read, and is over this, isn't judged.
pub(crate) const JUDGE_UP_TO: u64 = 2 * 1024 * 1024;

/// How often something was learned from junk and from good mail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Learned {
    pub junk: u32,
    pub good: u32,
}

impl Learned {
    /// Whether the filter has seen enough mail of both kinds to judge by.
    pub fn is_enough(self) -> bool {
        self.junk >= LEARN_FROM && self.good >= LEARN_FROM
    }
}

/// The words the filter learns and judges a message by, each once: its sender and their domain,
/// its subject's words, then those of `text`, its body.
pub fn junk_tokens(envelope: &Envelope, text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let sender = envelope.from.first().map(|from| from.email.to_lowercase());
    let sender = sender.iter().flat_map(|email| {
        let domain = email.rsplit_once('@').map(|(_, domain)| format!("from:{domain}"));
        [Some(format!("from:{email}")), domain].into_iter().flatten()
    });
    sender
        .chain(words(envelope.subject.as_deref().unwrap_or_default()).map(|word| format!("subject:{word}")))
        .chain(words(text))
        .filter(|token| seen.insert(token.clone()))
        .take(MAX_TOKENS)
        .collect()
}

fn words(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| !c.is_alphanumeric() && !matches!(c, '$' | '\'' | '-' | '.'))
        .map(|word| word.trim_matches(['\'', '-', '.']))
        .filter(|word| TOKEN_CHARS.contains(&word.chars().count()))
        .map(str::to_lowercase)
}

/// How likely a message is junk, from 0 to 1, when `tokens` is what was learned of each of its
/// words and `messages` counts the messages learned from. 0.5 when nothing is known of it.
pub fn junk_score(messages: Learned, tokens: &[Learned]) -> f64 {
    let mut strengths: Vec<f64> = tokens
        .iter()
        .map(|&token| junk_probability(messages, token))
        .filter(|p| (p - ASSUMED).abs() >= LEAST_DEVIATION)
        .collect();
    strengths.sort_by(|a, b| (b - ASSUMED).abs().total_cmp(&(a - ASSUMED).abs()));
    strengths.truncate(STRONGEST);
    if strengths.is_empty() {
        return ASSUMED;
    }
    let junk = 1.0
        - chi_square_tail(
            -strengths.iter().map(|p| (1.0 - p).ln()).sum::<f64>(),
            strengths.len(),
        );
    let good = 1.0 - chi_square_tail(-strengths.iter().map(|p| p.ln()).sum::<f64>(), strengths.len());
    f64::midpoint(1.0, junk - good)
}

/// Robinson's f(w): the share of junk among the mail with a word, as if both kinds were equally
/// common, pulled towards undecided while the word is rare.
fn junk_probability(messages: Learned, token: Learned) -> f64 {
    let share = |of: u32, all: u32| f64::from(of) / f64::from(all.max(1));
    let (junk, good) = (share(token.junk, messages.junk), share(token.good, messages.good));
    let seen = f64::from(token.junk) + f64::from(token.good);
    if junk + good == 0.0 {
        return ASSUMED;
    }
    (ASSUMED_WEIGHT * ASSUMED + seen * junk / (junk + good)) / (ASSUMED_WEIGHT + seen)
}

/// The chance that a chi-square value with `2 * pairs` degrees of freedom is at least
/// `2 * half`.
fn chi_square_tail(half: f64, pairs: usize) -> f64 {
    let mut term = (-half).exp();
    let mut sum = term;
    let mut i = 1.0;
    for _ in 1..pairs {
        term *= half / i;
        sum += term;
        i += 1.0;
    }
    sum.min(1.0)
}

/// Whether the server's own filter called the message junk: the topmost `X-Spam-Flag` or
/// `X-Spam-Status` among its header `fields`, as a server adds its fields above those the
/// message came with. `None` when it says neither yes nor no.
pub fn server_verdict(fields: &[(String, String)]) -> Option<bool> {
    let (_, value) = fields.iter().find(|(name, _)| {
        name.eq_ignore_ascii_case("X-Spam-Flag") || name.eq_ignore_ascii_case("X-Spam-Status")
    })?;
    let word = value.split(|c: char| !c.is_ascii_alphabetic()).next()?;
    match word.to_ascii_lowercase().as_str() {
        "yes" | "true" => Some(true),
        "no" | "false" => Some(false),
        _ => None,
    }
}

/// Whether a mailbox is where junk goes: it has the `\Junk` role, or no role and the name Merle
/// gives a Junk mailbox it creates.
pub fn holds_junk(name: &str, role: Option<MailboxRole>) -> bool {
    match role {
        Some(role) => role == MailboxRole::Junk,
        None => name.eq_ignore_ascii_case("Junk"),
    }
}

/// What the junk filter needs of the store, which keeps what it learned.
pub trait JunkStore: LocalStore {
    /// The new mail in the Inbox of `account` still to judge, oldest first. None while the
    /// account neither filters, with enough learned, nor trusts its server's verdict; the mail
    /// that came in meanwhile is not judged later.
    fn junk_wanted(&mut self, account: AccountId) -> Result<Vec<MessageId>>;

    /// The copy of `message` in Junk, when it was junk before and has now arrived again.
    fn junk_copy(&self, message: MessageId) -> Result<Option<Messages>>;

    /// Judges `message`, once, and queues the move of its new Inbox copies to Junk when it is junk:
    /// by its stored body, without which it never is, or because Junk has it already. Mail the user
    /// read or called not junk, or from someone they wrote to, never is. Where the copies were when
    /// they are moved.
    fn judge_junk(&mut self, message: MessageId) -> Result<Vec<MailKey>>;

    /// Leaves `message` in the Inbox without judging it.
    fn keep_in_inbox(&mut self, message: MessageId) -> Result<()>;
}

/// Judges the new Inbox mail of `account`, fetching the bodies it needs, and moves what is junk
/// to Junk: a replay makes the moves on the server. Adds where the messages moved were to
/// `moved`, which holds them even when the filter stops early.
///
/// A message whose body can't be had stays in the Inbox, and so does one that was in Junk and no
/// longer is on the server: another mail client brought it back. Only a lost connection, a refused
/// login, a busy server or a store error stops it, leaving the rest to judge next time.
pub async fn filter_junk(
    imap: &mut impl ImapSession,
    store: &mut impl JunkStore,
    account: AccountId,
    moved: &mut Vec<MailKey>,
) -> Result<()> {
    for message in store.junk_wanted(account)? {
        if let Some(copy) = store.junk_copy(message)?
            && !still_there(imap, &copy).await?
        {
            store.keep_in_inbox(message)?;
            continue;
        }
        match fetch_body_up_to(imap, store, message, JUDGE_UP_TO).await {
            Err(error) if error.ends_session() || matches!(error, Error::Store(_)) => return Err(error),
            Ok(_) | Err(_) => moved.extend(store.judge_junk(message)?),
        }
    }
    Ok(())
}

/// [`filter_junk`] for a POP3 account, whose mail is stored whole and whose Junk is local: there
/// is no server to ask.
pub fn filter_stored_junk(
    store: &mut impl JunkStore,
    account: AccountId,
    moved: &mut Vec<MailKey>,
) -> Result<()> {
    for message in store.junk_wanted(account)? {
        moved.extend(store.judge_junk(message)?);
    }
    Ok(())
}

/// Whether the server has `messages` where they are stored; `false` too when it won't say.
async fn still_there(imap: &mut impl ImapSession, messages: &Messages) -> Result<bool> {
    let found = async {
        select(imap, messages).await?;
        imap.fetch_summaries_of(&messages.uids).await
    }
    .await;
    match found {
        Err(error) if error.ends_session() => Err(error),
        found => Ok(found.is_ok_and(|found| !found.is_empty())),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::{Address, header_fields};

    const JUNK_CORPUS: [(&str, &str, &str); 10] = [
        (
            "win@lottery.example",
            "You won the lottery",
            "Claim your prize money now, winner",
        ),
        (
            "deals@pills.example",
            "Cheap pills online",
            "Buy cheap pills now, no prescription",
        ),
        (
            "rich@crypto.example",
            "Double your bitcoin",
            "Guaranteed profit, invest now and claim money",
        ),
        (
            "prince@bank.example",
            "Urgent money transfer",
            "Urgent transfer of money, claim your share",
        ),
        (
            "offer@pills.example",
            "Limited offer",
            "Buy cheap watches and pills, limited offer",
        ),
        (
            "win@casino.example",
            "Free casino bonus",
            "Claim your free bonus and win money",
        ),
        (
            "loan@bank.example",
            "Loan approved",
            "Your loan is approved, claim the money now",
        ),
        (
            "seo@rank.example",
            "Rank first on search",
            "Guaranteed traffic, buy cheap links now",
        ),
        (
            "win@lottery.example",
            "Final notice winner",
            "Final notice, claim your lottery prize",
        ),
        (
            "hot@dates.example",
            "Singles near you",
            "Free singles waiting, click now, limited offer",
        ),
    ];
    const GOOD_CORPUS: [(&str, &str, &str); 10] = [
        (
            "bob@example.com",
            "Lunch on Friday",
            "Shall we have lunch on Friday near the office?",
        ),
        (
            "carol@example.com",
            "Meeting notes",
            "The notes from the meeting are attached, thanks",
        ),
        (
            "bob@example.com",
            "Re: release plan",
            "The release branch builds, tests pass, review please",
        ),
        (
            "dave@example.com",
            "Weekend hike",
            "The weather looks good for the hike on Saturday",
        ),
        (
            "carol@example.com",
            "Invoice for March",
            "Attached is the invoice for March, thanks",
        ),
        (
            "team@example.com",
            "Sprint review",
            "The sprint review meeting moves to Thursday",
        ),
        (
            "bob@example.com",
            "Re: patch",
            "The patch fixes the parser, one test is missing",
        ),
        (
            "mum@example.com",
            "Sunday dinner",
            "Dinner on Sunday, bring the kids, love",
        ),
        (
            "dave@example.com",
            "Photos",
            "The photos from the hike are attached",
        ),
        (
            "carol@example.com",
            "Draft report",
            "Please review the draft of the report by Thursday",
        ),
    ];

    fn envelope(from: &str, subject: &str) -> Envelope {
        Envelope {
            from: vec![Address {
                name: None,
                email: from.into(),
            }],
            subject: Some(subject.into()),
            ..Envelope::default()
        }
    }

    fn learned(junk: u32, good: u32) -> Learned {
        Learned { junk, good }
    }

    #[derive(Default)]
    struct Memory {
        messages: Learned,
        tokens: HashMap<String, Learned>,
    }

    impl Memory {
        fn of_the_corpus() -> Self {
            let mut memory = Self::default();
            for (from, subject, text) in JUNK_CORPUS {
                memory.messages.junk += 1;
                for token in junk_tokens(&envelope(from, subject), text) {
                    memory.tokens.entry(token).or_default().junk += 1;
                }
            }
            for (from, subject, text) in GOOD_CORPUS {
                memory.messages.good += 1;
                for token in junk_tokens(&envelope(from, subject), text) {
                    memory.tokens.entry(token).or_default().good += 1;
                }
            }
            memory
        }

        fn score(&self, from: &str, subject: &str, text: &str) -> f64 {
            let tokens: Vec<Learned> = junk_tokens(&envelope(from, subject), text)
                .iter()
                .map(|token| self.tokens.get(token).copied().unwrap_or_default())
                .collect();
            junk_score(self.messages, &tokens)
        }
    }

    #[test]
    fn classifier_tells_new_junk_from_new_good_mail_after_a_small_corpus() {
        let memory = Memory::of_the_corpus();
        let junk = [
            memory.score(
                "win@prizes.example",
                "Claim your prize",
                "You are a winner, claim your money now",
            ),
            memory.score(
                "shop@pills.example",
                "Cheap offer",
                "Buy cheap pills now, limited offer",
            ),
        ];
        let good = [
            memory.score(
                "bob@example.com",
                "Lunch on Thursday",
                "Lunch on Thursday near the office, thanks",
            ),
            memory.score(
                "erin@example.com",
                "Meeting",
                "The notes and the report are attached, review please",
            ),
        ];
        assert!(
            junk.iter().all(|&score| score > JUNK_ABOVE) && good.iter().all(|&score| score < 0.1),
            "junk {junk:?}, good {good:?}"
        );
    }

    #[test]
    fn classifier_leaves_mail_with_unknown_words_undecided_after_the_corpus() {
        let score =
            Memory::of_the_corpus().score("zoe@elsewhere.example", "Quarterly zebra", "Giraffes wander");
        assert!((score - 0.5).abs() < f64::EPSILON, "{score}");
    }

    #[test]
    fn classifier_does_not_call_mail_junk_for_one_word_seen_once() {
        let score = junk_score(learned(10, 10), &[learned(1, 0)]);
        assert!(score < JUNK_ABOVE, "{score}");
    }

    #[test]
    fn classifier_weighs_a_word_by_its_share_of_each_kind_not_its_count() {
        let score = junk_score(learned(10, 100), &[learned(10, 100); 5]);
        assert!((score - 0.5).abs() < f64::EPSILON, "{score}");
    }

    #[test]
    fn classifier_scores_stay_within_0_and_1_for_long_mail() {
        let messages = learned(10_000, 10_000);
        let scores = [
            junk_score(messages, &[learned(10_000, 0); 1000]),
            junk_score(messages, &[learned(0, 10_000); 1000]),
        ];
        assert!(scores[0] > 0.999 && scores[0] <= 1.0, "{scores:?}");
        assert!(scores[1] < 0.001 && scores[1] >= 0.0, "{scores:?}");
    }

    #[test]
    fn classifier_tokens_name_the_sender_the_subject_and_each_body_word_once() {
        let tokens = junk_tokens(
            &envelope("Win@Lottery.example", "You WON"),
            "Win $1000, win. It's -- a-one-word-of-over-twenty-letters",
        );
        assert_eq!(
            tokens,
            [
                "from:win@lottery.example",
                "from:lottery.example",
                "subject:you",
                "subject:won",
                "win",
                "$1000",
                "it's"
            ]
        );
    }

    #[test]
    fn classifier_tokens_are_bounded_for_a_long_message() {
        let text: String = (0..5000).map(|n| format!("word{n} ")).collect();
        assert_eq!(junk_tokens(&Envelope::default(), &text).len(), MAX_TOKENS);
    }

    #[test]
    fn classifier_needs_ten_of_each_kind() {
        assert_eq!(
            [learned(10, 9), learned(9, 10), learned(10, 10)].map(Learned::is_enough),
            [false, false, true]
        );
    }

    fn verdict(header: &str) -> Option<bool> {
        server_verdict(&header_fields(header.as_bytes()))
    }

    #[test]
    fn server_verdict_reads_the_spam_flag_and_the_spam_status() {
        assert_eq!(
            [
                "X-Spam-Flag: YES\r\n",
                "X-Spam-Status: Yes, score=9.1 required=5.0\r\n tests=BAYES_99\r\n",
                "x-spam-status: No, score=-1.9 required=5.0\r\n",
                "X-Spam-Flag: NO\r\n",
                "X-Spam-Score: 9.1\r\n",
                "X-Spam-Status: unknown\r\n",
            ]
            .map(verdict),
            [Some(true), Some(true), Some(false), Some(false), None, None]
        );
    }

    #[test]
    fn server_verdict_is_the_topmost_field() {
        assert_eq!(
            verdict("X-Spam-Flag: YES\r\nReceived: by mx\r\nX-Spam-Flag: NO\r\n"),
            Some(true)
        );
    }

    #[test]
    fn a_mailbox_named_junk_holds_junk_unless_it_has_another_role() {
        assert_eq!(
            [
                holds_junk("Spam", Some(MailboxRole::Junk)),
                holds_junk("junk", None),
                holds_junk("Junk", Some(MailboxRole::Archive)),
                holds_junk("INBOX", Some(MailboxRole::Inbox)),
            ],
            [true, true, false, false]
        );
    }
}
