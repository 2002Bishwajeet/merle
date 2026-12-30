//! How far the sender of a message is who it says (ADR-0008, "Tier semantics"): which signatures count, what
//! a server the user trusts says of them, whom the user knows, and the tier that makes. Headers the sender
//! wrote can only lower a tier.

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD as STANDARD;

use crate::category::{domain_of, is_under};
use crate::{Address, is_automated, is_valid_email};

/// The most DKIM signatures of a message that are looked at: more would let a stranger choose how much
/// work, and how many lookups, their mail is.
pub const MAX_SIGNATURES: usize = 3;

/// Who a message is from, as far as this client could check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tier {
    /// Signed with the OpenPGP key the user verified for the sender.
    VerifiedKey,
    /// A known sender, signed by the domain their mail always came from.
    KnownAuthenticated,
    /// A known sender's address on mail that isn't signed as theirs is.
    KnownMismatch,
    /// Someone new, whose own domain signed it.
    NewAuthenticated,
    /// Nothing vouches for the sender, or it was sent through a platform that passes on what others wrote.
    #[default]
    NewUnauthenticated,
}

impl Tier {
    const ALL: [Self; 5] = [
        Self::VerifiedKey,
        Self::KnownAuthenticated,
        Self::KnownMismatch,
        Self::NewAuthenticated,
        Self::NewUnauthenticated,
    ];

    /// What the store calls it.
    pub fn key(self) -> &'static str {
        match self {
            Self::VerifiedKey => "verified-key",
            Self::KnownAuthenticated => "known",
            Self::KnownMismatch => "mismatch",
            Self::NewAuthenticated => "new",
            Self::NewUnauthenticated => "unauthenticated",
        }
    }

    /// The tier of a [`key`](Self::key); one from a later version is the lowest.
    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|tier| tier.key() == key)
            .unwrap_or_default()
    }
}

/// What came of checking a message's DKIM signatures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AuthStatus {
    /// Nobody the user trusts checked it, and no key to check it with is at hand.
    #[default]
    Unchecked,
    /// Checked, and no signature of the sender's domain counts.
    Unverified,
    /// The sender's domain asks for such mail to be rejected.
    Forged,
    /// Signed by the sender's domain, over all that matters.
    Pass,
}

impl AuthStatus {
    const ALL: [Self; 4] = [Self::Unchecked, Self::Unverified, Self::Forged, Self::Pass];

    /// What the store calls it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Unchecked => "unchecked",
            Self::Unverified => "unverified",
            Self::Forged => "forged",
            Self::Pass => "pass",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|status| status.key() == key)
            .unwrap_or_default()
    }
}

/// [`AuthStatus`], and the signature it comes from: the one that passed, or with `Unverified` a good one
/// of the sender's domain that doesn't cover all it must.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Authentication {
    pub status: AuthStatus,
    pub domain: Option<String>,
    pub selector: Option<String>,
    pub algorithm: Option<String>,
}

impl Authentication {
    pub fn of(status: AuthStatus) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }
}

/// What is known of a sender from before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub known: bool,
    /// The domains that signed their mail.
    pub domains: Vec<String>,
    /// The fingerprint of the OpenPGP key the user verified for them.
    pub key: Option<String>,
}

/// How a sender became known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownBy {
    /// The user wrote to them from here.
    Sent,
    /// The user wrote to them before, and they answered with authenticated mail.
    Replied,
    /// The user added them by hand.
    Added,
}

impl KnownBy {
    const ALL: [Self; 3] = [Self::Sent, Self::Replied, Self::Added];

    /// What the store calls it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Replied => "replied",
            Self::Added => "added",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|by| by.key() == key)
    }
}

/// What an account trusts and may do to check who mail is from. Nothing until the user says so.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountTrust {
    /// The names the account's own mail servers sign their Authentication-Results with, in lower case.
    pub authserv_ids: Vec<String>,
    /// Look up the keys of domains in the DNS, which shows the network whom the user gets mail from.
    pub lookups: bool,
}

/// The tier of a message `authentication` came of, from a sender with `profile`. `signed_by`: the
/// fingerprint of the key of a good OpenPGP signature. `listed`: it has a List-Id. `relayed`: it is
/// automatic, or from a platform that passes on what others wrote.
pub fn tier(
    authentication: &Authentication,
    signed_by: Option<&str>,
    profile: &Profile,
    listed: bool,
    relayed: bool,
) -> Tier {
    let passes = authentication.status == AuthStatus::Pass;
    let signer_known = authentication
        .domain
        .as_ref()
        .is_some_and(|domain| profile.domains.contains(domain));
    let wrong_domain = match authentication.status {
        AuthStatus::Unchecked => false,
        AuthStatus::Forged => true,
        AuthStatus::Unverified | AuthStatus::Pass => !profile.domains.is_empty() && !signer_known,
    };
    let right_key = signed_by.is_some() && signed_by == profile.key.as_deref();
    let wrong_key = signed_by.is_some() && profile.key.is_some() && !right_key;
    if profile.known && (wrong_domain || wrong_key) {
        return Tier::KnownMismatch;
    }
    if relayed {
        return Tier::NewUnauthenticated;
    }
    match (right_key, passes) {
        (true, _) if !listed => Tier::VerifiedKey,
        (_, true) if profile.known && !listed => Tier::KnownAuthenticated,
        (true, _) | (_, true) => Tier::NewAuthenticated,
        (false, false) => Tier::NewUnauthenticated,
    }
}

/// Platforms whose mail carries what someone else wrote, by the domain or the address it is from. DKIM
/// says only that the platform sent it.
const RELAYS: [&str; 45] = [
    "airtable.com",
    "asana.com",
    "atlassian.com",
    "atlassian.net",
    "basecamp.com",
    "bitbucket.org",
    "calendar-notification@google.com",
    "calendly.com",
    "canva.com",
    "discord.com",
    "docs.google.com",
    "docusign.com",
    "docusign.net",
    "drive-shares-noreply@google.com",
    "drive-shares-dm-noreply@google.com",
    "dropbox.com",
    "dropboxmail.com",
    "evite.com",
    "eventbrite.com",
    "facebookmail.com",
    "figma.com",
    "freshdesk.com",
    "github.com",
    "gitlab.com",
    "groups.google.com",
    "helpscout.net",
    "intercom-mail.com",
    "intercom.io",
    "linear.app",
    "linkedin.com",
    "meetup.com",
    "monday.com",
    "notion.so",
    "paypal.com",
    "sharepointonline.com",
    "slack.com",
    "surveymonkey.com",
    "trello.com",
    "typeform.com",
    "wetransfer.com",
    "youtube.com",
    "zendesk.com",
    "zoho.com",
    "zoom.us",
    "zohodesk.com",
];

/// Whether `email` is of a platform that passes on what others wrote.
pub fn is_relay(email: &str) -> bool {
    let email = email.trim().to_lowercase();
    RELAYS.iter().any(|relay| match relay.contains('@') {
        true => email == *relay,
        false => is_under(domain_of(&email), relay),
    })
}

/// The local parts of desks many people answer at, and of what takes someone off a list.
const DESKS: [&str; 20] = [
    "abuse",
    "billing",
    "care",
    "contact",
    "customercare",
    "customerservice",
    "feedback",
    "help",
    "helpdesk",
    "hello",
    "info",
    "leave",
    "office",
    "optout",
    "remove",
    "sales",
    "service",
    "support",
    "unsub",
    "unsubscribe",
];
/// How the local part of a mailing list's own addresses ends.
const LIST_ADDRESSES: [&str; 8] = [
    "-bounces",
    "-help",
    "-join",
    "-leave",
    "-owner",
    "-request",
    "-subscribe",
    "-unsubscribe",
];
/// Where domains keep only mailing lists.
const LIST_DOMAINS: [&str; 3] = ["googlegroups.com", "groups.io", "freelists.org"];

/// Whether writing to `email` or hearing from it may make it known: it is one person's, as far as an address
/// says.
pub fn may_be_known(email: &str) -> bool {
    let local = email.trim().split(['@', '+']).next().unwrap_or_default();
    let letters: String = local.chars().filter(char::is_ascii_alphanumeric).collect();
    let letters = letters.to_lowercase();
    let desk = DESKS.contains(&letters.as_str()) || letters.starts_with("unsubscribe");
    !desk && can_be_known(email)
}

/// Whether the user may add `email` to those they know: a machine, a mailing list or a relay says nothing of
/// who wrote its mail.
pub fn can_be_known(email: &str) -> bool {
    let email = email.trim().to_lowercase();
    let Some((local, domain)) = email.rsplit_once('@') else {
        return false;
    };
    let plain = local.split('+').next().unwrap_or_default();
    let list = LIST_ADDRESSES.iter().any(|end| plain.ends_with(end))
        || LIST_DOMAINS.iter().any(|list| is_under(domain, list))
        || domain.starts_with("lists.");
    let machine = is_automated(&Address {
        name: None,
        email: email.clone(),
    });
    is_valid_email(&email) && !list && !machine && !is_relay(&email)
}

/// Whether mail from `from` may be signed for by `signer`: the same domain, or one under the other. Without a
/// list of public suffixes, two domains under a third don't align, as they would in DMARC.
pub fn is_aligned(from: &str, signer: &str) -> bool {
    let holds = |domain: &str, above: &str| above.contains('.') && is_under(domain, above);
    holds(from, signer) || holds(signer, from)
}

/// A DKIM-Signature field, as far as it says what the signature covers (RFC 6376 §3.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub domain: String,
    pub selector: String,
    pub algorithm: String,
    /// The fields it signs, in lower case.
    headers: Vec<String>,
    /// How many bytes of the body it covers, when it says so.
    length: Option<usize>,
    /// Whether spaces in the body count as one.
    relaxed: bool,
    /// The signature itself, in base64, which tells it from another that claims the same key.
    value: String,
}

impl Signature {
    fn parse(value: &str) -> Option<Self> {
        let written = |wanted: &str| {
            tag_value(value, wanted)
                .map(|value| value.chars().filter(|c| !c.is_whitespace()).collect::<String>())
        };
        let tag = |wanted: &str| written(wanted).map(|value| value.to_lowercase());
        Some(Self {
            domain: tag("d")?.trim_end_matches('.').to_owned(),
            selector: tag("s")?,
            algorithm: tag("a")?,
            headers: tag("h")?.split(':').map(str::to_owned).collect(),
            length: match tag("l") {
                Some(length) => Some(length.parse().ok()?),
                None => None,
            },
            relaxed: tag("c").is_some_and(|c| c.ends_with("/relaxed")),
            value: written("b")?,
        })
    }

    /// Whether this is the signature with the `bytes` that verified.
    pub fn is(&self, bytes: &[u8]) -> bool {
        STANDARD.decode(&self.value).is_ok_and(|value| value == bytes)
    }

    /// Whether nothing can have been added under `body`, `None` for one that isn't all here.
    fn covers_body(&self, body: Option<&[u8]>) -> bool {
        self.length
            .is_none_or(|length| body.is_some_and(|body| length == canonical_length(body, self.relaxed)))
    }

    /// Whether it signs all that a reader goes by, with one more From than there is, so that none can be
    /// added, and `fields` has nothing it could mean something else by.
    fn covers(&self, fields: &[(String, String)]) -> bool {
        let signed = |name: &str| self.headers.iter().filter(|header| *header == name).count();
        let there = |name: &str| count(fields, name);
        // SHA-1 no longer proves anything (RFC 8301).
        self.algorithm != "rsa-sha1"
            && there("from") == 1
            && there("sender") <= 1
            && there("reply-to") <= 1
            && signed("from") > 1
            && signed("reply-to") >= there("reply-to")
            && ["subject", "to", "date", "content-type"]
                .iter()
                .all(|name| signed(name) >= there(name).max(1))
    }
}

/// The value of the tag `wanted` in a `name=value; …` list, as DKIM and DMARC records are written.
pub fn tag_value<'a>(list: &'a str, wanted: &str) -> Option<&'a str> {
    list.split(';').find_map(|tag| {
        let (name, value) = tag.split_once('=')?;
        (name.trim() == wanted).then_some(value)
    })
}

/// How long `body` is once a signature evens it out (RFC 6376 §3.4).
fn canonical_length(body: &[u8], relaxed: bool) -> usize {
    let mut length = 0;
    let mut with_text = 0;
    let body = body.strip_suffix(b"\r\n").unwrap_or(body);
    for line in body.split(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let line = if relaxed { line.trim_ascii_end() } else { line };
        let doubled = line
            .windows(2)
            .filter(|pair| pair.iter().all(|byte| b" \t".contains(byte)));
        length += line.len() - if relaxed { doubled.count() } else { 0 } + 2;
        if !line.is_empty() {
            with_text = length;
        }
    }
    if with_text == 0 && !relaxed { 2 } else { with_text }
}

fn count(fields: &[(String, String)], name: &str) -> usize {
    fields
        .iter()
        .filter(|(field, _)| field.eq_ignore_ascii_case(name))
        .count()
}

/// The first `at_most` DKIM signatures in the header `fields`; one that can't be read counts too.
fn signatures(fields: &[(String, String)], at_most: usize) -> Vec<Signature> {
    fields
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("DKIM-Signature"))
        .take(at_most)
        .filter_map(|(_, value)| Signature::parse(value))
        .collect()
}

/// The signatures that could vouch for mail from `sender`: those of its own domain among the first
/// [`MAX_SIGNATURES`].
pub fn aligned_signatures(fields: &[(String, String)], sender: &str) -> Vec<Signature> {
    let sender = sender.trim().to_lowercase();
    let from = domain_of(&sender);
    let mut aligned = signatures(fields, MAX_SIGNATURES);
    aligned.retain(|signature| is_aligned(from, &signature.domain));
    aligned.sort_by_key(|signature| signature.domain != from);
    aligned
}

/// What a message with the header `fields` comes to, from the only address in its From, when `good` says which
/// of its aligned signatures verify. `None` for `sender` when From has more than one address or none, and for
/// `body` when it isn't all here.
pub fn judge(
    fields: &[(String, String)],
    sender: Option<&str>,
    body: Option<&[u8]>,
    good: impl Fn(&Signature) -> bool,
) -> Authentication {
    let signed = sender.map_or_default(|sender| aligned_signatures(fields, sender));
    let good: Vec<&Signature> = signed.iter().filter(|signature| good(signature)).collect();
    let counts = good
        .iter()
        .find(|signature| signature.covers(fields) && signature.covers_body(body));
    let (status, signature) = match counts {
        Some(signature) => (AuthStatus::Pass, Some(signature)),
        None => (AuthStatus::Unverified, good.first()),
    };
    Authentication {
        status,
        domain: signature.map(|signature| signature.domain.clone()),
        selector: signature.map(|signature| signature.selector.clone()),
        algorithm: signature.map(|signature| signature.algorithm.clone()),
    }
}

/// What a server the user trusts found, from its Authentication-Results.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerResults {
    /// The signatures that verified.
    good: Vec<Signature>,
    /// The sender's domain asks for this mail to be rejected.
    pub rejected: bool,
}

impl ServerResults {
    pub fn verified(&self, signature: &Signature) -> bool {
        self.good.contains(signature)
    }
}

/// What the servers in `trusted` found, from the topmost Authentication-Results of theirs down to the next
/// Received, below which the sender wrote. `None` when they say nothing of DKIM.
pub fn server_results(fields: &[(String, String)], trusted: &[String]) -> Option<ServerResults> {
    let results = fields
        .iter()
        .skip_while(|(name, value)| !trusted_results(name, value, trusted))
        .take_while(|(name, _)| !name.eq_ignore_ascii_case("Received"))
        .filter(|(name, value)| trusted_results(name, value, trusted))
        .filter_map(|(_, value)| parse_results(value))
        .map(|(_, methods)| methods);
    let mut dkim = None;
    let mut rejected = None;
    // A server adds a field for each check it makes, so the first that names a check is its own.
    for methods in results {
        let dmarc = methods.iter().find(|method| method.name == "dmarc");
        rejected = rejected.or(dmarc.map(MethodResult::is_rejection));
        if dkim.is_none() {
            let found = methods.into_iter().filter(|method| method.name == "dkim");
            dkim = Some(found.collect::<Vec<_>>()).filter(|found| !found.is_empty());
        }
    }
    let rejected = rejected.unwrap_or_default();
    let dkim = dkim.unwrap_or_default();
    let answered = dkim.iter().any(|method| method.result != "temperror");
    let good = dkim.iter().filter(|method| method.result == "pass");
    let signed = signatures(fields, usize::MAX);
    (answered || rejected).then(|| ServerResults {
        good: good
            .filter_map(|method| method.signature(&signed))
            .cloned()
            .collect(),
        rejected,
    })
}

fn trusted_results(name: &str, value: &str, trusted: &[String]) -> bool {
    name.eq_ignore_ascii_case("Authentication-Results")
        && parse_results(value).is_some_and(|(id, _)| trusted.contains(&id))
}

/// What one check of a server found, in lower case.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MethodResult {
    name: String,
    result: String,
    /// The remarks in brackets, where servers say the policy of a domain.
    remarks: String,
    properties: Vec<(String, String)>,
}

impl MethodResult {
    /// The one among `signed` a DKIM result is about, unless it could be about another too: the sender may
    /// add a signature that claims the key of a good one.
    fn signature<'a>(&self, signed: &'a [Signature]) -> Option<&'a Signature> {
        let property = |wanted: &str| {
            let found = self.properties.iter().find(|(name, _)| name == wanted);
            found.map(|(_, value)| value.trim_end_matches(['.', '=', '_']))
        };
        let domain = property("header.d").or_else(|| property("header.i").map(domain_of))?;
        let mut meant = signed.iter().filter(|signature| {
            signature.domain == domain
                && property("header.s").is_none_or(|selector| signature.selector == selector)
                && property("header.b").is_none_or(|value| signature.value.to_lowercase().starts_with(value))
        });
        meant.next().filter(|_| meant.next().is_none())
    }

    fn is_rejection(&self) -> bool {
        let said = self.remarks.split([' ', ';', ',']).any(|word| word == "p=reject");
        let policy = |(name, value): &(String, String)| name.starts_with("policy.") && value == "reject";
        self.result == "fail" && (said || self.properties.iter().any(policy))
    }
}

/// The server an Authentication-Results names (RFC 8601 §2.2) and what its checks found.
fn parse_results(value: &str) -> Option<(String, Vec<MethodResult>)> {
    let mut parts = split_remarks(value).into_iter();
    let (id, _) = parts.next()?;
    let id = id.split_whitespace().next()?.to_owned();
    // Without a name of its own, as Microsoft writes them, the first part is a result.
    if id.contains('=') {
        return None;
    }
    let methods = parts.filter_map(|(part, remarks)| {
        let part = part.replace(" =", "=").replace("= ", "=");
        let mut words = part.split_whitespace().filter_map(|word| word.split_once('='));
        let (name, result) = words.next()?;
        Some(MethodResult {
            name: name.split('/').next()?.to_owned(),
            result: result.to_owned(),
            remarks,
            properties: words
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
        })
    });
    Some((id, methods.collect()))
}

/// `value` in lower case, split at the semicolons outside quotes and remarks, each part apart from its remarks
/// in brackets.
fn split_remarks(value: &str) -> Vec<(String, String)> {
    let mut parts = vec![(String::new(), String::new())];
    let (mut depth, mut quoted, mut escaped) = (0_usize, false, false);
    for c in value.chars().flat_map(char::to_lowercase) {
        let Some((text, remarks)) = parts.last_mut() else {
            break;
        };
        let into = if depth > 0 { &mut *remarks } else { &mut *text };
        match c {
            _ if escaped => {
                escaped = false;
                into.push(c);
            }
            '\\' => escaped = true,
            '"' if depth == 0 => quoted = !quoted,
            _ if quoted => into.push(if c.is_whitespace() || c == '=' { '_' } else { c }),
            '(' => {
                depth += 1;
                into.push(' ');
            }
            ')' if depth > 0 => {
                depth -= 1;
                into.push(' ');
            }
            ';' if depth == 0 => parts.push((String::new(), String::new())),
            _ => into.push(c),
        }
    }
    parts
}

/// The names of the servers whose Authentication-Results sit above the hop where the account's own mail
/// server took the message in, and so were written by it. `own`: its host, and the domain of the
/// account's address. None when that hop can't be told.
pub fn own_server_ids(fields: &[(String, String)], own: &[&str]) -> Vec<String> {
    let hop = fields.iter().position(|(name, value)| {
        name.eq_ignore_ascii_case("Received") && !word_after(value, "with").starts_with("lmtp")
    });
    let Some(hop) = hop.filter(|&hop| {
        let host = word_after(&fields[hop].1, "by");
        own.iter().any(|own| same_house(&host, &own.to_lowercase()))
    }) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = fields[..hop]
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("Authentication-Results"))
        .filter_map(|(_, value)| parse_results(value))
        .map(|(id, _)| id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The word after `clause` in a Received field, in lower case and without its remarks.
fn word_after(received: &str, clause: &str) -> String {
    let parts = split_remarks(received);
    let mut words = parts.iter().flat_map(|(text, _)| text.split_whitespace());
    words.by_ref().find(|word| *word == clause);
    words.next().unwrap_or_default().trim_end_matches('.').to_owned()
}

/// Whether two hosts are of one domain: aligned, or side by side under one that isn't a top-level domain.
fn same_house(a: &str, b: &str) -> bool {
    let above = |host: &str| host.split_once('.').map(|(_, above)| above.to_owned());
    is_aligned(a, b) || above(a).is_some_and(|above_a| above_a.contains('.') && above(b) == Some(above_a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::header_fields;

    const ADA: &str = "ada@example.org";
    const SIGNED: &str = "from:from:subject:to:date:content-type";

    fn signature(tags: &str) -> String {
        format!("DKIM-Signature: v=1; {tags}; a=rsa-sha256; c=relaxed/relaxed; s=one; b=AA==; bh=AA==\r\n")
    }

    /// A message from Ada with `extra` fields above her own.
    fn message(extra: &str) -> Vec<(String, String)> {
        let own = "From: Ada <ada@example.org>\r\nTo: bob@example.net\r\nSubject: Hi\r\n\
                   Date: Tue, 01 Dec 2026 10:00:00 +0000\r\nContent-Type: text/plain\r\n\r\n";
        header_fields(format!("{extra}{own}").as_bytes())
    }

    fn authenticated(status: AuthStatus, domain: Option<&str>) -> Authentication {
        Authentication {
            domain: domain.map(str::to_owned),
            ..Authentication::of(status)
        }
    }

    fn profile(known: bool, domain: Option<&str>, key: Option<&str>) -> Profile {
        Profile {
            known,
            domains: domain.into_iter().map(str::to_owned).collect(),
            key: key.map(str::to_owned),
        }
    }

    #[test]
    fn every_combination_has_its_tier() {
        use AuthStatus::{Forged, Pass, Unchecked, Unverified};
        use Tier::{KnownAuthenticated, KnownMismatch, NewAuthenticated, NewUnauthenticated, VerifiedKey};
        let (own, other) = (Some("example.org"), Some("mail.example.org"));
        let (pinned, wrong) = (Some("AAAA"), Some("BBBB"));
        // known, its domain, its key, what was found, the domain that signed, the key that signed: the tier.
        let table = [
            (false, None, None, Unchecked, None, None, NewUnauthenticated),
            (false, None, None, Unverified, None, None, NewUnauthenticated),
            (false, None, None, Unverified, own, None, NewUnauthenticated),
            (false, None, None, Forged, None, None, NewUnauthenticated),
            (false, None, None, Pass, own, None, NewAuthenticated),
            (false, other, None, Pass, own, None, NewAuthenticated),
            (true, None, None, Unchecked, None, None, NewUnauthenticated),
            (true, own, None, Unchecked, None, None, NewUnauthenticated),
            (true, None, None, Unverified, None, None, NewUnauthenticated),
            (true, None, None, Pass, own, None, KnownAuthenticated),
            (true, own, None, Pass, own, None, KnownAuthenticated),
            (true, own, None, Pass, other, None, KnownMismatch),
            (true, own, None, Unverified, None, None, KnownMismatch),
            (true, own, None, Unverified, own, None, NewUnauthenticated),
            (true, own, None, Forged, None, None, KnownMismatch),
            (true, None, None, Forged, None, None, KnownMismatch),
            (true, own, pinned, Pass, own, None, KnownAuthenticated),
            (true, own, pinned, Pass, own, pinned, VerifiedKey),
            (true, own, pinned, Pass, own, wrong, KnownMismatch),
            (true, own, pinned, Unchecked, None, wrong, KnownMismatch),
            (true, own, pinned, Unverified, None, pinned, KnownMismatch),
            (false, None, pinned, Unchecked, None, pinned, VerifiedKey),
            (false, None, pinned, Pass, own, wrong, NewAuthenticated),
            (true, own, None, Pass, own, wrong, KnownAuthenticated),
        ];
        for (known, domain, key, status, signer, signed_by, expected) in table {
            let profile = profile(known, domain, key);
            let found = authenticated(status, signer);
            let tier = |listed, relayed| tier(&found, signed_by, &profile, listed, relayed);
            let on_a_list = match expected {
                VerifiedKey | KnownAuthenticated => NewAuthenticated,
                other => other,
            };
            let relayed = match expected {
                KnownMismatch => KnownMismatch,
                _ => NewUnauthenticated,
            };
            assert_eq!(
                [
                    tier(false, false),
                    tier(true, false),
                    tier(false, true),
                    tier(true, true)
                ],
                [expected, on_a_list, relayed, relayed],
                "{profile:?} {found:?} signed by {signed_by:?}"
            );
        }
    }

    #[test]
    fn a_signature_counts_only_when_it_covers_what_it_must() {
        use AuthStatus::{Pass, Unverified};
        let ada = Some(ADA);
        let body = b"Hello  Bob\r\n\r\n\r\n".as_slice();
        let table = [
            ("all it must", format!("h={SIGNED}"), "", ada, Pass),
            (
                "folded and in capitals",
                format!("h={}", SIGNED.to_uppercase().replace(':', " :\r\n ")),
                "",
                ada,
                Pass,
            ),
            (
                "one From only",
                "h=from:subject:to:date:content-type".into(),
                "",
                ada,
                Unverified,
            ),
            (
                "no Subject",
                "h=from:from:to:date:content-type".into(),
                "",
                ada,
                Unverified,
            ),
            (
                "no To",
                "h=from:from:subject:date:content-type".into(),
                "",
                ada,
                Unverified,
            ),
            (
                "no Date",
                "h=from:from:subject:to:content-type".into(),
                "",
                ada,
                Unverified,
            ),
            (
                "no Content-Type",
                "h=from:from:subject:to:date".into(),
                "",
                ada,
                Unverified,
            ),
            (
                "a Reply-To left out",
                format!("h={SIGNED}"),
                "Reply-To: x@example.net\r\n",
                ada,
                Unverified,
            ),
            (
                "a Reply-To signed",
                format!("h={SIGNED}:reply-to"),
                "Reply-To: x@example.org\r\n",
                ada,
                Pass,
            ),
            (
                "a second Subject",
                format!("h={SIGNED}"),
                "Subject: Pay\r\n",
                ada,
                Unverified,
            ),
            (
                "two Reply-To",
                format!("h={SIGNED}:reply-to:reply-to"),
                "Reply-To: a@b.c\r\nReply-To: a@b.c\r\n",
                ada,
                Unverified,
            ),
            (
                "one Sender",
                format!("h={SIGNED}"),
                "Sender: a@b.c\r\n",
                ada,
                Pass,
            ),
            (
                "two Senders",
                format!("h={SIGNED}"),
                "Sender: a@b.c\r\nSender: d@e.f\r\n",
                ada,
                Unverified,
            ),
            (
                "two From fields",
                format!("h=from:{SIGNED}"),
                "From: eve@example.net\r\n",
                ada,
                Unverified,
            ),
            (
                "two addresses in From",
                format!("h={SIGNED}"),
                "",
                None,
                Unverified,
            ),
            ("the whole body", format!("l=11; h={SIGNED}"), "", ada, Pass),
            (
                "a part of the body",
                format!("l=5; h={SIGNED}"),
                "",
                ada,
                Unverified,
            ),
            (
                "none of the body",
                format!("l=0; h={SIGNED}"),
                "",
                ada,
                Unverified,
            ),
        ];
        for (what, tags, extra, sender, expected) in table {
            let fields = message(&format!(
                "{}{extra}",
                signature(&format!("d=example.org; {tags}"))
            ));
            let found = judge(&fields, sender, Some(body), |_| true);
            assert_eq!(found.status, expected, "{what}");
            assert_eq!(found.domain.is_some(), sender.is_some(), "{what}");
        }
        let fields = message(&signature(&format!("d=example.org; l=11; h={SIGNED}")));
        let cut = judge(&fields, ada, None, |_| true);
        let bad = judge(&fields, ada, Some(body), |_| false);
        assert_eq!((cut.status, bad), (Unverified, Authentication::of(Unverified)));
    }

    #[test]
    fn the_length_of_a_body_is_that_of_its_even_form() {
        let lengths = [
            b"".as_slice(),
            b"\r\n\r\n",
            b"a  b \t\r\n\r\n",
            b"a",
            b"\r\n a\r\n",
        ]
        .map(|body| (canonical_length(body, false), canonical_length(body, true)));
        assert_eq!(lengths, [(2, 0), (2, 0), (8, 5), (3, 3), (6, 6)]);
    }

    #[test]
    fn alignment_needs_the_senders_own_domain() {
        let table = [
            ("example.org", "example.org", true),
            ("mail.example.org", "example.org", true),
            ("example.org", "mail.example.org", true),
            ("a.example.org", "b.example.org", false),
            ("example.org", "example.net", false),
            ("example.org", "notexample.org", false),
            ("example.org", "org", false),
        ];
        for (from, signer, aligned) in table {
            assert_eq!(is_aligned(from, signer), aligned, "{from} signed by {signer}");
        }
        let two = message(
            &["mail.example.org", "example.org"]
                .map(|d| signature(&format!("d={d}; h=from")))
                .concat(),
        );
        let domains = aligned_signatures(&two, ADA)
            .into_iter()
            .map(|signature| signature.domain);
        assert_eq!(domains.collect::<Vec<_>>(), ["example.org", "mail.example.org"]);
    }

    #[test]
    fn no_more_than_three_signatures_are_looked_at() {
        let strangers = signature("d=example.net; h=from").repeat(3);
        let fields = message(&[strangers, signature(&format!("d=example.org; h={SIGNED}"))].concat());
        assert!(aligned_signatures(&fields, ADA).is_empty());
    }

    #[test]
    fn authentication_results_count_only_from_a_trusted_server() {
        let ours = ["mx.example.net".to_owned()];
        let pass = "dkim=pass (1024-bit key; ok) header.d=Example.org header.s=one header.b=\"AA\"";
        // What the header says: whether the signature is good and whether it is rejected.
        let table = [
            (String::new(), None),
            (format!("Authentication-Results: evil.example; {pass}\r\n"), None),
            (format!("Authentication-Results: mx.example.net.evil.example; {pass}\r\n"), None),
            (format!("Authentication-Results: spf=pass; {pass}\r\n"), None),
            (format!("Authentication-Results: MX.example.net 1; {pass}\r\n"), Some((true, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.i=@example.org\r\n".into(), Some((true, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org header.s=two\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=fail header.d=example.org\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net (dkim=pass header.d=example.org); none\r\n".into(), None),
            ("Authentication-Results: mx.example.net; dkim=temperror header.d=example.org\r\n".into(), None),
            ("Authentication-Results: mx.example.net; spf=pass smtp.mailfrom=example.org\r\n".into(), None),
            // The server's own field first, then what the sender put in the message.
            (format!("Authentication-Results: mx.example.net; dkim=none\r\nAuthentication-Results: mx.example.net; {pass}\r\n"), Some((false, false))),
            (format!("Authentication-Results: mx.example.net; spf=pass\r\nReceived: from evil by mx.example.net\r\nAuthentication-Results: mx.example.net; {pass}\r\n"), None),
            // A signature that claims the key of a good one may be what passed, unless the server says which did.
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org\r\nDKIM-Signature: a=rsa-sha256; d=example.org; s=one; h=from; b=BBBB\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org header.b=aa\r\nDKIM-Signature: a=rsa-sha256; d=example.org; s=one; h=from; b=BBBB\r\n".into(), Some((true, false))),
            // One field for each check.
            (format!("Authentication-Results: mx.example.net; dmarc=pass (p=REJECT) header.from=example.org\r\nAuthentication-Results: mx.example.net; {pass}\r\n"), Some((true, false))),
            ("Authentication-Results: mx.example.net; dkim=fail header.d=example.org; dmarc=fail (p=REJECT sp=NONE dis=NONE) header.from=example.org\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail policy.dmarc=reject\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail (p=none sp=reject)\r\n".into(), Some((false, false))),
        ];
        for (header, expected) in table {
            let fields = message(&[header.clone(), signature("d=example.org; h=from")].concat());
            let found = server_results(&fields, &ours);
            let signed = aligned_signatures(&fields, ADA);
            let own = signed.last().unwrap();
            let said = found.map(|found| (found.verified(own), found.rejected));
            assert_eq!(said, expected, "{header}");
            assert_eq!(server_results(&fields, &[]), None, "{header}");
        }
    }

    #[test]
    fn a_server_id_is_seen_only_above_the_own_servers_hop() {
        let ours = "Authentication-Results: mx1.example.net; dkim=none\r\n";
        let theirs = "Authentication-Results: evil.example; dkim=none\r\n";
        let delivery = "Received: from mx1.example.net by store.example.net with LMTP id 1\r\n";
        let hop = "Received: from evil.example (by mx.evil.example) by mx1.example.net with ESMTPS id 2\r\n";
        let table = [
            (format!("{delivery}{ours}{hop}{theirs}"), vec!["mx1.example.net"]),
            (format!("{ours}{hop}"), vec!["mx1.example.net"]),
            (format!("{hop}{ours}"), vec![]),
            (ours.to_owned(), vec![]),
            (
                format!("{ours}Received: from a by mx.evil.example with ESMTP\r\n{hop}"),
                vec![],
            ),
        ];
        for (header, expected) in table {
            let seen = own_server_ids(&message(&header), &["imap.example.net", "example.org"]);
            assert_eq!(seen, expected, "{header}");
        }
    }

    #[test]
    fn machines_desks_lists_and_relays_are_never_known() {
        for person in [
            ADA,
            "ada+work@example.org",
            "a.lovelace@mail.example.org",
            "helping.hands@example.org",
        ] {
            assert!(may_be_known(person), "{person}");
        }
        for other in [
            "",
            "ada",
            "no-reply@example.org",
            "notifications@example.org",
            "Support@example.org",
            "customer.service@example.org",
            "unsubscribe-4f2a@example.org",
            "unsub+4f2a@example.org",
            "users-request@example.org",
            "users-unsubscribe@example.org",
            "users@lists.example.org",
            "users@googlegroups.com",
            "ada@github.com",
            "ada@reply.github.com",
            "drive-shares-noreply@google.com",
        ] {
            assert!(!may_be_known(other), "{other}");
        }
        let by_hand = [
            "support@example.org",
            "no-reply@example.org",
            "users@lists.example.org",
            "ada@github.com",
        ];
        assert_eq!(by_hand.map(can_be_known), [true, false, false, false]);
        assert!(!is_relay("ada@google.com") && !is_relay("ada@notgithub.com"));
    }

    #[test]
    fn what_the_store_calls_each_leads_back_to_it() {
        assert!(
            Tier::ALL
                .into_iter()
                .all(|tier| Tier::from_key(tier.key()) == tier)
        );
        assert!(
            AuthStatus::ALL
                .into_iter()
                .all(|status| AuthStatus::from_key(status.key()) == status)
        );
        assert!(
            KnownBy::ALL
                .into_iter()
                .all(|by| KnownBy::from_key(by.key()) == Some(by))
        );
        assert_eq!(Tier::from_key("later"), Tier::NewUnauthenticated);
    }
}
