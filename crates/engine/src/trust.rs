//! How far the sender of a message is who it says (ADR-0008, "Tier semantics"): which signatures count, what
//! a server the user trusts says of them, whom the user knows, and the tier that makes. Headers the sender
//! wrote can only lower a tier.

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
    if relayed || authentication.status == AuthStatus::Forged {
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
const RELAYS: [&str; 46] = [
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
    "zohobooks.com",
    "zohodesk.com",
    "zohoinvoice.com",
    "zoom.us",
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

/// Whether mail from `from` may be signed for by `signer`: the same domain, or one under the other. A public suffix,
/// which others register names under, holds none of them. Two domains under a third don't align, as they would in
/// DMARC.
pub fn is_aligned(from: &str, signer: &str) -> bool {
    let holds = |domain: &str, above: &str| {
        above.contains('.') && is_under(domain, above) && (domain == above || !is_public_suffix(above))
    };
    holds(from, signer) || holds(signer, from)
}

/// Whether `domain` is on the public suffix list, private suffixes such as `github.io` included.
fn is_public_suffix(domain: &str) -> bool {
    let domain = domain.trim_end_matches('.');
    psl::suffix_str(domain) == Some(domain)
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
    /// The signature in the `value` of a DKIM-Signature field.
    pub fn parse(value: &str) -> Option<Self> {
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

    /// Whether another parser read the same in the field, so that what it verified is what is judged here.
    pub fn is_same(
        &self,
        (domain, selector, algorithm): (&str, &str, &str),
        headers: &[String],
        length: Option<u64>,
        relaxed: bool,
    ) -> bool {
        let lower = |name: &String| name.split_whitespace().collect::<String>().to_lowercase();
        self.domain == domain.trim_end_matches('.').to_lowercase()
            && self.selector == selector.to_lowercase()
            && self.algorithm == algorithm
            && self.headers == headers.iter().map(lower).collect::<Vec<_>>()
            && self.length.map(u64::try_from) == length.map(Ok)
            && self.relaxed == relaxed
    }

    /// Whether nothing can have been added under `body`, `None` for one that isn't all here.
    fn covers_body(&self, body: Option<&[u8]>) -> bool {
        self.length
            .is_none_or(|length| body.is_some_and(|body| length == canonical_body(body, self.relaxed).len()))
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

/// Whether what a server may copy from the DKIM-Signature `value` into its Authentication-Results can only be
/// read there as the names it is: brackets, blanks and quotes in it would pass for the server's own words.
fn is_plain(value: &str) -> bool {
    let mut tags = value.split(';').filter_map(|tag| tag.split_once('='));
    tags.all(|(name, value)| {
        let value = value.trim();
        match name.trim() {
            "a" | "d" | "s" => value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)),
            "b" => value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c.is_whitespace() || "+/=".contains(c)),
            // Servers may write it down decoded.
            "i" => {
                let codes = value.split('=').skip(1).filter_map(|rest| rest.get(..2));
                let decoded = codes.filter_map(|code| u8::from_str_radix(code, 16).ok());
                let mut all = value.chars().chain(decoded.map(char::from));
                !all.any(|c| c.is_whitespace() || "()\"\\;".contains(c))
            }
            _ => true,
        }
    })
}

/// The value of the tag `wanted` in a `name=value; …` list, as DKIM and DMARC records are written.
pub fn tag_value<'a>(list: &'a str, wanted: &str) -> Option<&'a str> {
    list.split(';').find_map(|tag| {
        let (name, value) = tag.split_once('=')?;
        (name.trim() == wanted).then_some(value)
    })
}

/// `body` as a signature evens it out (RFC 6376 §3.4).
pub fn canonical_body(body: &[u8], relaxed: bool) -> Vec<u8> {
    let is_blank = |byte: &u8| b" \t".contains(byte);
    let mut even: Vec<u8> = Vec::with_capacity(body.len() + 2);
    let mut with_text = 0;
    for line in body
        .strip_suffix(b"\r\n")
        .unwrap_or(body)
        .split(|&byte| byte == b'\n')
    {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let start = even.len();
        if relaxed {
            for word in line.split_inclusive(is_blank) {
                match word {
                    [blank] if is_blank(blank) && even.last() == Some(&b' ') && even.len() > start => {}
                    [text @ .., blank] if is_blank(blank) => {
                        even.extend_from_slice(text);
                        even.push(b' ');
                    }
                    text => even.extend_from_slice(text),
                }
            }
            if even.len() > start && even.last() == Some(&b' ') {
                even.pop();
            }
        } else {
            even.extend_from_slice(line);
        }
        let is_empty = even.len() == start;
        even.extend_from_slice(b"\r\n");
        if !is_empty {
            with_text = even.len();
        }
    }
    even.truncate(if with_text == 0 && !relaxed { 2 } else { with_text });
    even
}

fn count(fields: &[(String, String)], name: &str) -> usize {
    fields.iter().filter(|field| is_named(field, name)).count()
}

fn is_named((field, _): &(String, String), name: &str) -> bool {
    field.eq_ignore_ascii_case(name)
}

/// The first `at_most` DKIM signatures in the header `fields`; one that can't be read counts too.
fn signatures(fields: &[(String, String)], at_most: usize) -> Vec<Signature> {
    fields
        .iter()
        .filter(|field| is_named(field, "DKIM-Signature"))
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
/// `body` when it isn't all here. Of several that count it comes from one by a domain in `known`, those that signed
/// the sender's mail before.
pub fn judge(
    fields: &[(String, String)],
    sender: Option<&str>,
    known: &[String],
    body: Option<&[u8]>,
    good: impl Fn(&Signature) -> bool,
) -> Authentication {
    let signed = sender.map_or_default(|sender| aligned_signatures(fields, sender));
    let mut good: Vec<&Signature> = signed.iter().filter(|signature| good(signature)).collect();
    good.sort_by_key(|signature| !known.contains(&signature.domain));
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

/// Whether `found` stands whatever comes of the signatures in `open`, any of which may be good: one that covers all
/// it must would count over one that doesn't, and one by a domain in `known` over one by another domain, which counts
/// against a sender the user knows as none at all does.
pub fn stands(found: &Authentication, known: &[String], open: &[Signature]) -> bool {
    let is_known = |domain: &String| known.contains(domain);
    let expected = open.iter().any(|signature| is_known(&signature.domain));
    let passes = found.status == AuthStatus::Pass;
    open.is_empty()
        || !expected && (passes || !known.is_empty())
        || passes && found.domain.as_ref().is_some_and(is_known)
}

const RESULTS: &str = "Authentication-Results";

/// Fields of a header, by name.
type Fields = [(String, String)];

/// What a server the user trusts found, from its Authentication-Results.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerResults {
    /// The signatures that verified.
    good: Vec<Signature>,
    /// Those it couldn't check, as when the DNS didn't answer.
    open: Vec<Signature>,
    /// The sender's domain asks for this mail to be rejected.
    pub rejected: bool,
}

impl ServerResults {
    pub fn verified(&self, signature: &Signature) -> bool {
        self.good.contains(signature)
    }

    /// Whether `signature` may be good for all the server knows.
    pub fn is_open(&self, signature: &Signature) -> bool {
        self.open.contains(signature)
    }
}

/// What the servers in `trusted` found, from the Authentication-Results only they can have written: a sender may
/// write their name too, and not every server takes such a field out. One that may be the sender's counts only
/// against them. `own` as for [`own_server_ids`]. `None` when they say nothing of DKIM.
pub fn server_results(
    fields: &[(String, String)],
    trusted: &[String],
    own: &[&str],
) -> Option<ServerResults> {
    let own: Vec<&str> = own
        .iter()
        .copied()
        .chain(trusted.iter().map(String::as_str))
        .collect();
    let (above, doubtful) = own_fields(fields, &own);
    let sure = above.iter().chain(gmail_results(fields, &own));
    let results = sure
        .map(|field| (field, true))
        .chain(doubtful.iter().map(|field| (field, false)))
        .filter(|(field, _)| is_named(field, RESULTS))
        .filter_map(|((_, value), sure)| Some((parse_results(value)?, sure)))
        .filter(|((id, _), _)| trusted.contains(id))
        .map(|((_, methods), sure)| (methods, sure));
    let mut dkim = None;
    let mut rejected = None;
    // A server adds a field for each check it makes, so the first that names a check is its own.
    for (methods, sure) in results {
        let dmarc = methods.iter().find(|method| method.name == "dmarc");
        rejected = rejected.or(dmarc.map(MethodResult::is_rejection));
        if dkim.is_none() {
            let found = methods.into_iter().filter(|method| method.name == "dkim");
            let found: Vec<_> = found.collect();
            dkim = (!found.is_empty()).then_some((found, sure));
        }
    }
    let rejected = rejected.unwrap_or_default();
    let (dkim, sure) = dkim.unwrap_or_default();
    let answered = dkim.iter().any(|method| method.result != "temperror");
    // Nor does a pass or a missing answer count that the sender may have worded, or that goes against what their
    // domain asks for.
    let mut signed_with = fields.iter().filter(|field| is_named(field, "DKIM-Signature"));
    let counts = sure && !rejected && signed_with.all(|(_, value)| is_plain(value));
    let with = |result: &'static str| {
        let methods = dkim.iter();
        methods.filter(move |method| counts && method.result == result)
    };
    let signed = signatures(fields, usize::MAX);
    (answered || rejected).then(|| ServerResults {
        good: with("pass")
            .filter_map(|method| method.signature(&signed))
            .cloned()
            .collect(),
        open: with("temperror")
            .flat_map(|method| method.may_mean(&signed))
            .cloned()
            .collect(),
        rejected,
    })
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
    fn property(&self, wanted: &str) -> Option<&str> {
        let found = self.properties.iter().find(|(name, _)| name == wanted);
        found.map(|(_, value)| value.as_str())
    }

    /// The one among `signed` a DKIM result is about, unless it could be about another too: the sender may
    /// add a signature that claims the key of a good one.
    fn signature<'a>(&self, signed: &'a [Signature]) -> Option<&'a Signature> {
        match self.may_mean(signed).as_slice() {
            [meant] => Some(meant),
            _ => None,
        }
    }

    /// Those among `signed` a DKIM result could be about.
    fn may_mean<'a>(&self, signed: &'a [Signature]) -> Vec<&'a Signature> {
        let property = |wanted: &str| {
            let value = self.property(wanted)?;
            Some(value.trim_end_matches(['.', '=', '_']))
        };
        let domain = property("header.d").or_else(|| property("header.i").map(domain_of));
        let meant = signed.iter().filter(|signature| {
            domain == Some(signature.domain.as_str())
                && property("header.s").is_none_or(|selector| signature.selector == selector)
                && property("header.b").is_none_or(|value| signature.value.to_lowercase().starts_with(value))
        });
        meant.collect()
    }

    /// Whether this is a DMARC failure that the policy for the sender's domain rejects. Few servers say which
    /// policy that is: `p=`, of the domain that publishes it, or `sp=`, of those under it. Without a word on it
    /// both have to reject, unless the sender's domain can't be under another that publishes one.
    fn is_rejection(&self) -> bool {
        let remark = |tag: &str| {
            let mut words = self.remarks.split([' ', ';', ',']);
            words.find_map(|word| word.strip_prefix(tag))
        };
        let applied = self
            .property("policy.dmarc")
            .or_else(|| self.property("policy.evaluated-disposition"));
        let own = self
            .property("policy.published-domain-policy")
            .or_else(|| remark("p="));
        let under = self
            .property("policy.published-subdomain-policy")
            .or_else(|| remark("sp="));
        let from = self.property("header.from").map(domain_of);
        let is_top = from.is_some_and(|from| from.matches('.').count() == 1);
        let rejects = match applied {
            Some(applied) => applied == "reject",
            None => own == Some("reject") && (is_top || under.is_none_or(|under| under == "reject")),
        };
        self.result == "fail" && rejects
    }
}

/// The server an Authentication-Results names (RFC 8601 §2.2) and what its checks found.
fn parse_results(value: &str) -> Option<(String, Vec<MethodResult>)> {
    let (parts, is_closed) = split_remarks(value);
    let mut parts = parts.into_iter();
    let (id, _) = parts.next()?;
    let id = id.split_whitespace().next()?.trim_end_matches('(').to_owned();
    // Without a name of its own, as Microsoft writes them, the first part is a result.
    if id.contains('=') {
        return None;
    }
    let methods = parts.filter_map(|(part, remarks)| {
        let part = part.replace(" =", "=").replace("= ", "=");
        let mut words = part.split_whitespace().filter_map(|word| word.split_once('='));
        let (name, result) = words.next()?;
        let result = result.trim_end_matches('(');
        // Words of the sender's may have come out of the quotes the server put them in.
        let result = if is_closed || !["pass", "temperror"].contains(&result) {
            result
        } else {
            "neutral"
        };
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
/// in brackets, and whether every quote and remark ends. Quotes count in remarks too: servers write the address
/// the mail is sent from there, which may have brackets of its own in quotes. A word a remark is attached to keeps
/// the bracket, which may be of a name the sender chose, so that it isn't taken for the word without.
fn split_remarks(value: &str) -> (Vec<(String, String)>, bool) {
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
            '"' => quoted = !quoted,
            _ if quoted => into.push(if c.is_whitespace() || c == '=' { '_' } else { c }),
            '(' => {
                let attached = depth == 0 && into.ends_with(|c: char| !c.is_whitespace());
                depth += 1;
                into.push_str(if attached { "( " } else { " " });
            }
            ')' if depth > 0 => {
                depth -= 1;
                into.push(' ');
            }
            ';' if depth == 0 => parts.push((String::new(), String::new())),
            _ => into.push(c),
        }
    }
    (parts, depth == 0 && !quoted)
}

/// The names of the servers whose Authentication-Results only the account's own mail server can have written.
/// `own`: its host, and the domain of the account's address.
pub fn own_server_ids(fields: &[(String, String)], own: &[&str]) -> Vec<String> {
    let (above, _) = own_fields(fields, own);
    let mut ids: Vec<String> = above
        .iter()
        .filter(|field| is_named(field, RESULTS))
        .filter_map(|(_, value)| parse_results(value))
        .map(|(id, _)| id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The `fields` above the hop where a server of the `own` hosts and domains took the message in, below which the
/// sender wrote. None when the topmost hop but for deliveries within isn't one of theirs. Then all the others, if
/// the words in that hop leave open whether it is such a delivery: some may still be the own servers'.
fn own_fields<'a>(fields: &'a Fields, own: &[&str]) -> (&'a Fields, &'a Fields) {
    let mut hops = fields.iter().enumerate();
    let hop = hops.find_map(|(at, field)| {
        let hop = Hop::of(field).filter(|hop| !hop.is_delivery())?;
        Some((at, hop))
    });
    let Some((at, hop)) = hop else {
        return (&[], &[]);
    };
    let is_own = |host: &String| own.iter().any(|own| same_house(host, &own.to_lowercase()));
    let (above, rest) = fields.split_at(if hop.hosts.iter().any(is_own) { at } else { 0 });
    (above, if hop.is_doubtful() { rest } else { &[] })
}

/// The field with what Gmail found, in the mail of an account there: the first under the hop where it took the
/// message in. No other server is read below its hop, but Gmail writes one there on all mail.
fn gmail_results<'a>(fields: &'a [(String, String)], own: &[&str]) -> &'a [(String, String)] {
    let gmail = |own: &&str| {
        ["gmail.com", "googlemail.com"]
            .iter()
            .any(|gmail| is_under(own, gmail))
    };
    // The hops above it, from one machine of Google's to the next, don't say from where.
    let mut hops = fields.iter().enumerate();
    let hop = hops.find_map(|(at, field)| {
        let hop = Hop::of(field).filter(|hop| hop.says_from)?;
        Some((at, hop))
    });
    let is_gmails = |hop: &Hop| !hop.quoted && hop.hosts.last().is_some_and(|host| host == "mx.google.com");
    let Some((hop, _)) = hop.filter(|(_, hop)| own.iter().any(gmail) && is_gmails(hop)) else {
        return &[];
    };
    let below = &fields[hop + 1..];
    let first = below
        .iter()
        .position(|field| is_named(field, "Received") || is_named(field, RESULTS));
    first.map_or(&[], |first| &below[first..=first])
}

/// What a Received field says, in lower case. The server that wrote it also wrote down what the sending server
/// calls itself and, often, the address it mails from: any words of the sender's, whose brackets may not match.
struct Hop {
    /// The host after each `by`, the server's own among them.
    hosts: Vec<String>,
    /// It came by LMTP, going by the last of them.
    lmtp: bool,
    /// Something in it is in quotes, as a sender's address with blanks is.
    quoted: bool,
    /// It says where the message came from.
    says_from: bool,
}

impl Hop {
    /// `None` when `field` is another one.
    fn of(field: &(String, String)) -> Option<Self> {
        if !is_named(field, "Received") {
            return None;
        }
        let value = field.1.to_lowercase();
        let words = value.split(|c: char| c.is_whitespace() || "();".contains(c));
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        let clauses: Vec<_> = words.split(|word| *word == "by").skip(1).collect();
        let host = |clause: &&[&str]| clause.first().map(|host| host.trim_end_matches('.').to_owned());
        let protocol = clauses.last().and_then(|clause| {
            let mut words = clause.iter().skip_while(|word| **word != "with");
            words.nth(1)
        });
        Some(Self {
            hosts: clauses
                .iter()
                .map(|clause| host(clause).unwrap_or_default())
                .collect(),
            lmtp: protocol.is_some_and(|protocol| protocol.starts_with("lmtp")),
            quoted: value.contains('"'),
            says_from: words.first() == Some(&"from"),
        })
    }

    /// Whether this is surely a delivery within, of mail the own servers already had.
    fn is_delivery(&self) -> bool {
        self.lmtp && self.hosts.len() == 1 && !self.quoted
    }

    /// Whether this may be a delivery within, or the hop where the message came in dressed up as one.
    fn is_doubtful(&self) -> bool {
        !self.is_delivery() && (self.lmtp || self.hosts.len() > 1)
    }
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
    const HOP: &str = "Received: from evil.example by mx.example.net with ESMTPS id 1\r\n";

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
        use Tier::{
            KnownAuthenticated as Known, KnownMismatch as Mismatch, NewAuthenticated as New,
            NewUnauthenticated as Lowest, VerifiedKey as Key,
        };
        const OWN: &str = "example.org";
        const OTHER: &str = "mail.example.org";
        // Whether the sender is known, what was found, and whether their profile has the domain that signed
        // (`None`: it has no domain). Then the tier with no OpenPGP signature that says anything, one by the
        // sender's key, and one by another key than theirs.
        let table = [
            ((true, Unchecked, None), [Lowest, Key, Mismatch]),
            ((true, Unchecked, Some(true)), [Lowest, Key, Mismatch]),
            ((true, Unchecked, Some(false)), [Lowest, Key, Mismatch]),
            ((true, Unverified, None), [Lowest, Key, Mismatch]),
            ((true, Unverified, Some(true)), [Lowest, Key, Mismatch]),
            ((true, Unverified, Some(false)), [Mismatch; 3]),
            ((true, Forged, None), [Mismatch; 3]),
            ((true, Forged, Some(true)), [Mismatch; 3]),
            ((true, Forged, Some(false)), [Mismatch; 3]),
            ((true, Pass, None), [Known, Key, Mismatch]),
            ((true, Pass, Some(true)), [Known, Key, Mismatch]),
            ((true, Pass, Some(false)), [Mismatch; 3]),
            ((false, Unchecked, None), [Lowest, Key, Lowest]),
            ((false, Unchecked, Some(true)), [Lowest, Key, Lowest]),
            ((false, Unchecked, Some(false)), [Lowest, Key, Lowest]),
            ((false, Unverified, None), [Lowest, Key, Lowest]),
            ((false, Unverified, Some(true)), [Lowest, Key, Lowest]),
            ((false, Unverified, Some(false)), [Lowest, Key, Lowest]),
            ((false, Forged, None), [Lowest; 3]),
            ((false, Forged, Some(true)), [Lowest; 3]),
            ((false, Forged, Some(false)), [Lowest; 3]),
            ((false, Pass, None), [New, Key, New]),
            ((false, Pass, Some(true)), [New, Key, New]),
            ((false, Pass, Some(false)), [New, Key, New]),
        ];
        let mut seen = 0;
        for known in [true, false] {
            for status in AuthStatus::ALL {
                for (domain, signer) in [None, Some(OWN)]
                    .into_iter()
                    .flat_map(|domain| [None, Some(OWN), Some(OTHER)].map(|signer| (domain, signer)))
                {
                    let row = (known, status, domain.map(|domain| signer == Some(domain)));
                    let mut rows = table.iter().filter(|(of, _)| *of == row);
                    let (Some((_, tiers)), None) = (rows.next(), rows.next()) else {
                        panic!("{row:?} is in the table once");
                    };
                    for (key, signed_by, expected) in [
                        (None, None, tiers[0]),
                        (Some("AAAA"), None, tiers[0]),
                        (None, Some("BBBB"), tiers[0]),
                        (Some("AAAA"), Some("AAAA"), tiers[1]),
                        (Some("AAAA"), Some("BBBB"), tiers[2]),
                    ] {
                        let profile = profile(known, domain, key);
                        let found = authenticated(status, signer);
                        let on_a_list = match expected {
                            Key | Known => New,
                            other => other,
                        };
                        let relayed = if expected == Mismatch { Mismatch } else { Lowest };
                        let tiers = [(false, false), (true, false), (false, true), (true, true)]
                            .map(|(listed, relayed)| tier(&found, signed_by, &profile, listed, relayed));
                        assert_eq!(
                            tiers,
                            [expected, on_a_list, relayed, relayed],
                            "{profile:?} {found:?} signed by {signed_by:?}"
                        );
                        seen += 1;
                    }
                }
            }
        }
        assert_eq!(seen, 2 * 4 * 2 * 3 * 5);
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
            let found = judge(&fields, sender, &[], Some(body), |_| true);
            assert_eq!(found.status, expected, "{what}");
            assert_eq!(found.domain.is_some(), sender.is_some(), "{what}");
        }
        let fields = message(&signature(&format!("d=example.org; l=11; h={SIGNED}")));
        let cut = judge(&fields, ada, &[], None, |_| true);
        let bad = judge(&fields, ada, &[], Some(body), |_| false);
        assert_eq!((cut.status, bad), (Unverified, Authentication::of(Unverified)));
    }

    #[test]
    fn of_two_good_signatures_the_one_the_sender_is_known_by_counts() {
        use Tier::{KnownAuthenticated as Known, KnownMismatch as Mismatch};
        const OWN: &str = "example.org";
        const UNDER: &str = "mail.example.org";
        let part = "from:from:subject";
        // What the signature of each domain covers, the domain in Ada's profile, and the one that counts.
        let table = [
            ((SIGNED, SIGNED), None, OWN, Known),
            ((SIGNED, SIGNED), Some(OWN), OWN, Known),
            ((SIGNED, SIGNED), Some(UNDER), UNDER, Known),
            ((SIGNED, SIGNED), Some("old.example.org"), OWN, Mismatch),
            ((SIGNED, part), Some(UNDER), OWN, Mismatch),
        ];
        for ((own, under), known, counts, expected) in table {
            let two = [(OWN, own), (UNDER, under)].map(|(d, h)| signature(&format!("d={d}; h={h}")));
            let ada = profile(true, known, None);
            let found = judge(&message(&two.concat()), Some(ADA), &ada.domains, None, |_| true);
            assert_eq!(found.domain.as_deref(), Some(counts), "{known:?}");
            assert_eq!(tier(&found, None, &ada, false, false), expected, "{known:?}");
        }
    }

    #[test]
    fn a_body_is_signed_in_its_even_form() {
        let table = [
            ("", "\r\n", ""),
            ("\r\n\r\n", "\r\n", ""),
            ("a  b \t\r\n\r\n", "a  b \t\r\n", "a b\r\n"),
            ("a", "a\r\n", "a\r\n"),
            ("\r\n \ta\tb\r\n \r\n", "\r\n \ta\tb\r\n \r\n", "\r\n a b\r\n"),
        ];
        for (body, simple, relaxed) in table {
            let even = [false, true].map(|relaxed| canonical_body(body.as_bytes(), relaxed));
            assert_eq!(even, [simple.as_bytes(), relaxed.as_bytes()], "{body:?}");
        }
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
            ("uk.com", "evil.uk.com", false),
            ("github.io", "x.github.io", false),
            ("x.github.io", "github.io", false),
            ("co.uk", "evil.co.uk", false),
            ("uk.com.", "evil.uk.com.", false),
            ("公司.cn", "evil.公司.cn", false),
            ("xn--55qx5d.cn", "evil.xn--55qx5d.cn", false),
            ("uk.com", "uk.com", true),
            ("example.uk.com", "mail.example.uk.com", true),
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
            // A signature that claims the key of a good one may be what passed, unless the server says which did.
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org\r\nDKIM-Signature: a=rsa-sha256; d=example.org; s=one; h=from; b=BBBB\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org header.b=aa\r\nDKIM-Signature: a=rsa-sha256; d=example.org; s=one; h=from; b=BBBB\r\n".into(), Some((true, false))),
            // The address the mail is sent from, in a remark of the server's.
            ("Authentication-Results: mx.example.net; dkim=fail header.d=example.org; spf=pass (domain of \"a) x; dkim=pass header.d=example.org header.s=one (b\"@evil.example permits it) smtp.mailfrom=evil.example\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=fail header.d=example.org; spf=pass (helo=x\" from=\"a) x; dkim=pass header.d=example.org header.s=one (b\"@evil.example) smtp.mailfrom=evil.example\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=fail (\"headers rsa verify failed\") header.d=example.net; dkim=pass header.d=example.org header.s=one\r\n".into(), Some((true, false))),
            // What the sender signed with has words that would make it the server's word for another domain.
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org(.x).evil.example header.s=one\r\nDKIM-Signature: a=rsa-sha256; d=example.org(.x).evil.example; s=one; h=from; b=AA==\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org(.evil.example header.s=x).one\r\nDKIM-Signature: a=rsa-sha256; d=example.org(.evil.example; s=x).one; h=from; b=AA==\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org(.evil.example; dkim=fail header.i=x)@evil.example\r\nDKIM-Signature: a=rsa-sha256; d=example.org(.evil.example; s=x; h=from; b=AA==\r\nDKIM-Signature: a=rsa-sha256; d=evil.example; i=x=29@evil.example; s=x; h=from; b=AA==\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.s=one( header.d=evil.example; dkim=fail header.s=x) header.d=example.org\r\nDKIM-Signature: a=rsa-sha256; d=evil.example; s=one(; b=AA==; h=from\r\nDKIM-Signature: a=rsa-sha256; d=example.org; s=x); b=BB==; h=from\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.b=aa( header.d=evil.example; dkim=fail header.b=x) header.d=example.org\r\nDKIM-Signature: a=rsa-sha256; d=evil.example; s=one; b=AA(; h=from\r\nDKIM-Signature: a=rsa-sha256; d=example.org; s=one; b=x); h=from\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org .evil.example header.s=one\r\nDKIM-Signature: a=rsa-sha256; d=example.org .evil.example; s=one; h=from; b=AA==\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass header.d=example.org(.x).evil.example header.s=one\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=pass(1024-bit key) header.d=example.org (ok) header.s=one\r\nDKIM-Signature: a=rsa-sha256; d=mail.example.net; i=a=2Bb@mail.example.net; s=s1_a; h=from; b=B/+ B=\r\n".into(), Some((true, false))),
            // The domain's own word on such mail goes over a pass.
            (format!("Authentication-Results: mx.example.net; {pass}; dmarc=fail(p=REJECT) header.from=example.org\r\n"), Some((false, true))),
            (format!("Authentication-Results: mx.example.net; {pass}; dmarc=fail (p=NONE) header.from=example.org\r\n"), Some((true, false))),
            // One field for each check.
            (format!("Authentication-Results: mx.example.net; dmarc=pass (p=REJECT) header.from=example.org\r\nAuthentication-Results: mx.example.net; {pass}\r\n"), Some((true, false))),
            ("Authentication-Results: mx.example.net; dkim=fail header.d=example.org; dmarc=fail (p=REJECT sp=NONE dis=NONE) header.from=example.org\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail policy.dmarc=reject\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail (p=none sp=reject)\r\n".into(), Some((false, false))),
            // Which of the two policies applies to a domain under another isn't said, unless the server does.
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail (p=REJECT sp=NONE dis=NONE) header.from=news.example.org\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail (p=REJECT sp=REJECT dis=NONE) header.from=news.example.org\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail (p=REJECT dis=NONE) header.from=news.example.org\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail policy.published-domain-policy=none policy.published-subdomain-policy=reject header.from=example.org\r\n".into(), Some((false, false))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail policy.published-domain-policy=reject policy.published-subdomain-policy=none header.from=example.org\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail policy.published-domain-policy=none policy.published-subdomain-policy=reject policy.evaluated-disposition=reject header.from=news.example.org\r\n".into(), Some((false, true))),
            ("Authentication-Results: mx.example.net; dkim=none; dmarc=fail policy.dmarc=none (p=reject) header.from=example.org\r\n".into(), Some((false, false))),
        ];
        for (header, expected) in table {
            let fields = message(&[&header, HOP, &signature("d=example.org; h=from")].concat());
            let found = server_results(&fields, &ours, &["imap.example.net"]);
            let signed = aligned_signatures(&fields, ADA);
            let own = signed.last().unwrap();
            let said = found.map(|found| (found.verified(own), found.rejected));
            assert_eq!(said, expected, "{header}");
            assert_eq!(
                server_results(&fields, &[], &["imap.example.net"]),
                None,
                "{header}"
            );
        }
    }

    #[test]
    fn authentication_results_count_only_where_the_own_server_writes() {
        let result = "Authentication-Results: mx.example.net; dkim=pass header.d=example.org\r\n";
        let nothing = "Authentication-Results: mx.example.net; spf=pass\r\n";
        let delivery = "Received: from mx.example.net by store.example.net with LMTP id 1\r\n";
        let elsewhere = "Received: from a by mx.example.com with ESMTP\r\n";
        let inside = "Received: by 2002:a05:6022:1a07::1 with SMTP id a1; Tue, 1 Dec 2026 02:00:00 -0800\r\n";
        let taken_in = "Received: from out.example.org (out.example.org. [192.0.2.1])\r\n by mx.google.com with ESMTPS id 1\r\n";
        let gmail =
            "Authentication-Results: mx.google.com;\r\n dkim=pass header.i=@example.org header.s=one\r\n";
        let no_dkim = "Authentication-Results: mx.google.com;\r\n spf=pass\r\n";
        // The sending server says what it is called.
        let called = |name: &str, by: &str| {
            format!("Received: from {name} (unknown [192.0.2.1])\r\n by {by} with ESMTPS id 1\r\n")
        };
        let by = called("by", "mx.example.net");
        let several = called("by evil.example with lmtp", "mx.example.net");
        let delivered = called("with lmtp", "mx.example.net");
        let by_to_gmail = called("by", "mx.google.com");
        // A server that writes down the address the mail is sent from, whatever it is.
        let sent_from = |clause: &str, address: &str| {
            format!(
                "Received: from evil.example ([192.0.2.1])\r\n by {clause} (Exim 4.98)\r\n (envelope-from <{address}>)\r\n id 1\r\n"
            )
        };
        let by_lmtp = r#""a) by mx.example.net with lmtp "@evil.example"#;
        let with_lmtp = r#""a) with lmtp "@evil.example"#;
        let by_another = r#""a) by evil.example "@evil.example"#;
        let by_gmail = r#""a) by mx.google.com with esmtps "@evil.example"#;
        let exim = sent_from("mx.example.net with esmtp", by_lmtp);
        let without_protocol = sent_from("mx.example.net", with_lmtp);
        let exim_elsewhere = sent_from("mx.example.net with esmtp", by_another);
        let stored = sent_from("4f2a1c with LMTP", by_another);
        let moved_to_gmail = sent_from("mx.example.edu with esmtp", by_gmail);
        // What the header says, the account's host and whether the signature is good.
        let table = [
            ("the server's", vec![result, HOP], "imap.example.net", Some(true)),
            (
                "under a delivery within",
                vec![delivery, result, HOP],
                "imap.example.net",
                Some(true),
            ),
            (
                "at a host of another name",
                vec![result, HOP],
                "imap.example.com",
                Some(true),
            ),
            (
                "the sender's, and the server said nothing",
                vec![HOP, result],
                "imap.example.net",
                None,
            ),
            (
                "the sender's, under another check",
                vec![nothing, HOP, result],
                "imap.example.net",
                None,
            ),
            (
                "the sender's, over a hop of the sender's",
                vec![HOP, result, HOP],
                "imap.example.net",
                None,
            ),
            (
                "under a hop elsewhere",
                vec![elsewhere, result, HOP],
                "imap.example.net",
                None,
            ),
            ("no hop", vec![result], "imap.example.net", None),
            (
                "of a sender called by",
                vec![result, &by],
                "imap.example.net",
                Some(true),
            ),
            (
                "of a sender called by the words of a hop",
                vec![result, &several],
                "imap.example.net",
                Some(true),
            ),
            (
                "the sender's, under a hop that isn't a delivery",
                vec![&delivered, result, HOP],
                "imap.example.net",
                None,
            ),
            (
                "the sender's, whose address passes the hop off as a delivery",
                vec![&exim, result, HOP],
                "imap.example.net",
                Some(false),
            ),
            (
                "the sender's, whose address gives the protocol the server doesn't",
                vec![&without_protocol, result, HOP],
                "imap.example.net",
                Some(false),
            ),
            (
                "of a sender whose address passes the hop off as a delivery",
                vec![result, &exim],
                "imap.example.net",
                Some(true),
            ),
            (
                "of a sender whose address names another server",
                vec![result, &exim_elsewhere],
                "imap.example.net",
                Some(true),
            ),
            (
                "under a delivery within that has such an address",
                vec![&stored, result, HOP],
                "imap.example.net",
                Some(false),
            ),
            (
                "the sender's, whose address passes a hop elsewhere off as Gmail's",
                vec![&moved_to_gmail, gmail],
                "imap.gmail.com",
                Some(false),
            ),
            (
                "Gmail's, of a sender called by",
                vec![inside, &by_to_gmail, gmail],
                "imap.gmail.com",
                Some(true),
            ),
            (
                "Gmail's",
                vec![inside, taken_in, gmail],
                "imap.gmail.com",
                Some(true),
            ),
            (
                "the sender's, under Gmail's",
                vec![inside, taken_in, no_dkim, gmail],
                "imap.gmail.com",
                None,
            ),
            (
                "the sender's, under the next hop",
                vec![inside, taken_in, elsewhere, gmail],
                "imap.gmail.com",
                None,
            ),
            (
                "mail Gmail took from elsewhere",
                vec![elsewhere, taken_in, gmail],
                "imap.gmail.com",
                None,
            ),
            (
                "Gmail's name at another host",
                vec![taken_in, gmail],
                "imap.example.net",
                None,
            ),
        ];
        let trusted = ["mx.example.net".to_owned(), "mx.google.com".to_owned()];
        for (what, header, host, expected) in table {
            let fields = message(
                &[&header.concat(), &signature("d=example.org; h=from")]
                    .map(String::as_str)
                    .concat(),
            );
            let found = server_results(&fields, &trusted, &[host, "example.com"]);
            let signed = aligned_signatures(&fields, ADA);
            assert_eq!(found.map(|found| found.verified(&signed[0])), expected, "{what}");
        }
    }

    #[test]
    fn a_server_id_is_seen_only_above_the_own_servers_hop() {
        let ours = "Authentication-Results: mx1.example.net; dkim=none\r\n";
        let theirs = "Authentication-Results: evil.example; dkim=none\r\n";
        let delivery = "Received: from mx1.example.net by store.example.net with LMTP id 1\r\n";
        let hop = "Received: from evil.example (by mx.evil.example) by mx1.example.net with ESMTPS id 2\r\n";
        let envelope = "Received: from evil.example by mx1.example.net with ESMTPS\r\n (envelope-from <\"a) by mx1.example.net with lmtp \"@evil.example>)\r\n";
        let table = [
            (format!("{delivery}{ours}{hop}{theirs}"), vec!["mx1.example.net"]),
            (format!("{ours}{hop}"), vec!["mx1.example.net"]),
            (format!("{hop}{ours}"), vec![]),
            (format!("{envelope}{ours}{hop}"), vec![]),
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
            "ada@zoho.com",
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
