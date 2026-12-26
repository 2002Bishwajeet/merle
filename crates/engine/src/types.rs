use std::num::{NonZeroU32, NonZeroU64};
use std::time::SystemTime;

use crate::Identities;

/// Local identifier of a configured account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AccountId(pub u64);

/// Local identifier of a stored message, stable across mailboxes and UIDVALIDITY changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(pub u64);

/// Local identifier of a stored mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MailboxId(pub u64);

/// Local identifier of a conversation thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThreadId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TlsMode {
    /// TLS from the first byte (IMAPS 993, SMTPS 465).
    Implicit,
    StartTls,
    /// Unencrypted; only for the local test fixture.
    Plain,
}

/// An IMAP/SMTP or POP3/SMTP account. `host`, `port` and `tls` name the incoming server. The
/// password, or the OAuth refresh token, lives in the OS keyring, never here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    /// What the user calls the account, such as "Work"; `None` names it by its address.
    pub name: Option<String>,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: String,
    /// Where the account submits mail.
    pub smtp: SmtpServer,
    pub identities: Identities,
    /// Signs in to IMAP and SMTP with this provider's OAuth 2.0 access tokens instead of a password.
    pub oauth: Option<crate::Provider>,
}

impl Account {
    /// Whether both sign in to the same server as the same user, and so share one saved password.
    pub fn same_login(&self, other: &Account) -> bool {
        self.host.eq_ignore_ascii_case(&other.host) && self.username == other.username
    }
}

/// How an account receives mail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Protocol {
    #[default]
    Imap,
    /// Mail is downloaded from the server's one mailbox into the local Inbox; the account's
    /// other mailboxes are local (SPEC §3.2a).
    Pop3 {
        /// Days after its download at which a message is deleted from the server. `None` leaves
        /// it there (the default); `Some(0)` deletes it as soon as it is stored.
        delete_after_days: Option<u32>,
    },
}

/// Where and as whom an account submits mail. The password lives in the OS keyring, never here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpServer {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: String,
}

impl SmtpServer {
    /// The SMTP server named like the IMAP or POP3 server `incoming_host`, as providers name them:
    /// `imap.example.org` and `pop.example.org` submit to `smtp.example.org`, over implicit TLS on
    /// port 465 (RFC 8314), with the same login.
    pub fn named_like(incoming_host: &str, username: &str) -> Self {
        let domain = ["imap.", "pop.", "pop3."]
            .into_iter()
            .find_map(|prefix| incoming_host.strip_prefix(prefix));
        let host = match domain {
            Some(domain) => format!("smtp.{domain}"),
            None => incoming_host.to_owned(),
        };
        Self {
            host,
            port: 465,
            tls: TlsMode::Implicit,
            username: username.to_owned(),
        }
    }
}

/// IMAP message UID; never zero (RFC 9051 §2.3.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Uid(NonZeroU32);

impl Uid {
    pub const fn new(value: u32) -> Option<Self> {
        match NonZeroU32::new(value) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// Mailbox UIDVALIDITY; never zero (RFC 9051 §2.3.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UidValidity(NonZeroU32);

impl UidValidity {
    pub const fn new(value: u32) -> Option<Self> {
        match NonZeroU32::new(value) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// CONDSTORE mod-sequence; never zero (RFC 7162 §3.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModSeq(NonZeroU64);

impl ModSeq {
    pub const fn new(value: u64) -> Option<Self> {
        match NonZeroU64::new(value) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// An inclusive, non-empty range of UIDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UidRange {
    first: Uid,
    last: Uid,
}

impl UidRange {
    /// `None` when `first > last`.
    pub fn new(first: Uid, last: Uid) -> Option<Self> {
        (first <= last).then_some(Self { first, last })
    }

    pub fn first(self) -> Uid {
        self.first
    }

    pub fn last(self) -> Uid {
        self.last
    }

    pub fn contains(self, uid: Uid) -> bool {
        (self.first..=self.last).contains(&uid)
    }
}

/// Special-use role of a mailbox (RFC 6154), plus the Inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MailboxRole {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Archive,
    Junk,
}

impl MailboxRole {
    /// The names servers without special-use attributes give the role's mailbox, the likeliest
    /// first.
    pub fn usual_names(self) -> &'static [&'static str] {
        match self {
            Self::Inbox => &["INBOX"],
            Self::Sent => &["Sent", "Sent Items", "Sent Messages", "Sent Mail", "Sent-Mail"],
            Self::Drafts => &["Drafts", "Draft", "Draft Messages"],
            Self::Trash => &["Trash", "Deleted Items", "Deleted Messages", "Deleted", "Bin"],
            Self::Archive => &["Archive", "Archives"],
            Self::Junk => &[
                "Junk",
                "Spam",
                "Junk Mail",
                "Junk E-mail",
                "Junk Email",
                "Bulk Mail",
            ],
        }
    }
}

/// What SELECT reports, and what incremental sync compares against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncState {
    pub uid_validity: UidValidity,
    pub uid_next: Uid,
    /// Messages in the mailbox (EXISTS); fewer than cached means some were expunged.
    pub message_count: u32,
    /// `None` when the server lacks CONDSTORE or reports NOMODSEQ.
    pub highest_modseq: Option<ModSeq>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    /// Full hierarchical name, decoded to UTF-8.
    pub name: String,
    pub delimiter: Option<char>,
    /// Mail is filed by it, so no two mailboxes of an account have the same one.
    pub role: Option<MailboxRole>,
    /// The role the server marks it with, when another mailbox already has that role.
    pub spare_role: Option<MailboxRole>,
    /// `None` until the mailbox has been selected or STATUSed.
    pub sync: Option<SyncState>,
}

impl Mailbox {
    /// What the mailbox holds, as a role: a second `\Junk` mailbox holds junk too.
    pub fn purpose(&self) -> Option<MailboxRole> {
        self.role.or(self.spare_role)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub name: Option<String>,
    pub email: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Envelope {
    pub from: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub subject: Option<String>,
    pub date: Option<SystemTime>,
    /// Message ids here and in `in_reply_to`/`references` are bare, without the `<>` of
    /// RFC 5322 §3.6.4 (`id@host`, not `<id@host>`).
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub marks: HeaderMarks,
    /// The mailing list it was posted to, as [`list_id`](crate::list_id) reads it.
    pub list_id: Option<String>,
}

/// What a message's header says of how it was sent, without a word the sender chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeaderMarks {
    /// Posted to a list people write to: a List-Post address, the fields Discourse, GitHub or
    /// Google Groups add, or a List-Id (RFC 2919) that isn't a campaign's.
    pub discussion: bool,
    /// Has a List-Unsubscribe field (RFC 2369).
    pub unsubscribe: bool,
    /// Precedence `bulk`, `list` or `junk`.
    pub bulk: bool,
    /// Auto-Submitted, other than `no` (RFC 3834).
    pub automatic: bool,
    /// Has a field that services for sending campaigns add, such as Feedback-ID.
    pub campaign: bool,
    /// Its Content-Type says it is encrypted as a whole, with OpenPGP (RFC 3156) or S/MIME
    /// (RFC 8551 §3.2), or it came over POP3 with an armored OpenPGP message in its text.
    pub encrypted: bool,
}

/// The fields that name a discussion's software: GitHub's, Discourse's and Google Groups'.
const DISCUSSION_FIELDS: [&str; 3] = ["X-GitHub-Reason", "X-Discourse-Topic-Id", "X-Google-Group-Id"];
/// The fields Mailchimp, SendGrid and SparkPost add; Braze sends through the last two. Feedback-ID
/// is what Gmail asks of every bulk sender.
const CAMPAIGN_FIELDS: [&str; 4] = ["Feedback-ID", "X-MC-User", "X-SG-EID", "X-MSFBL"];

impl HeaderMarks {
    /// The header fields [`HeaderMarks::of`] reads.
    pub fn fields() -> Vec<&'static str> {
        [
            "List-Id",
            "List-Post",
            "List-Unsubscribe",
            "Precedence",
            "Auto-Submitted",
            "Content-Type",
        ]
        .into_iter()
        .chain(DISCUSSION_FIELDS)
        .chain(CAMPAIGN_FIELDS)
        .collect()
    }

    /// What header `fields` say.
    pub fn of(fields: &[(String, String)]) -> Self {
        let value = |wanted: &str| {
            fields
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                .map(|(_, value)| value.to_ascii_lowercase())
        };
        let has_any = |names: &[&str]| names.iter().any(|name| value(name).is_some());
        let unsubscribe = value("List-Unsubscribe").is_some();
        let campaign = has_any(&CAMPAIGN_FIELDS);
        Self {
            discussion: has_any(&DISCUSSION_FIELDS)
                || value("List-Post").is_some_and(|address| address != "no")
                || (value("List-Id").is_some() && !(campaign && unsubscribe)),
            unsubscribe,
            bulk: value("Precedence").is_some_and(|value| matches!(value.as_str(), "bulk" | "list" | "junk")),
            automatic: value("Auto-Submitted").is_some_and(|value| !value.is_empty() && value != "no"),
            campaign,
            encrypted: value("Content-Type").is_some_and(|kind| {
                let smime = kind.starts_with("application/pkcs7-mime")
                    || kind.starts_with("application/x-pkcs7-mime");
                kind.starts_with("multipart/encrypted") || smime && !kind.contains("signed-data")
            }),
        }
    }

    /// Whether the header may have a List-Id: one always leaves one of these marks.
    pub fn may_name_a_list(self) -> bool {
        self.discussion || (self.campaign && self.unsubscribe)
    }

    /// Whether the message went to a mailing list or out in bulk rather than from a person.
    /// `campaign` alone doesn't say so: a server that relays through such a service adds its
    /// field to personal mail too.
    pub fn sent_in_bulk(self) -> bool {
        self.discussion || self.unsubscribe || self.bulk || self.automatic
    }
}

/// The fields of a raw message header, unfolded (RFC 5322 §2.2.3), as name and value pairs in
/// order, up to the first blank line.
pub fn header_fields(raw: &[u8]) -> Vec<(String, String)> {
    let mut fields: Vec<(String, String)> = Vec::new();
    let lines = raw
        .split(|&b| b == b'\n')
        .take_while(|line| !line.trim_ascii().is_empty());
    for line in lines {
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end_matches('\r');
        match fields.last_mut() {
            Some((_, value)) if line.starts_with([' ', '\t']) => {
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(line.trim());
            }
            _ => {
                if let Some((name, value)) = line.split_once(':') {
                    fields.push((name.trim().to_owned(), value.trim().to_owned()));
                }
            }
        }
    }
    fields
}

/// IMAP system flags plus keywords. Keywords compare case-insensitively (RFC 9051 §2.3.2).
#[derive(Debug, Clone, Default)]
pub struct Flags {
    pub seen: bool,
    pub answered: bool,
    pub flagged: bool,
    pub deleted: bool,
    pub draft: bool,
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreMode {
    Add,
    Remove,
    Replace,
}

impl Flags {
    /// Applies a STORE of `flags` with `mode`; returns whether anything changed.
    pub fn apply(&mut self, mode: StoreMode, flags: &Flags) -> bool {
        let before = self.clone();
        match mode {
            StoreMode::Replace => *self = Flags::default(),
            StoreMode::Add | StoreMode::Remove => {}
        }
        let set = mode != StoreMode::Remove;
        let system = [
            (&mut self.seen, flags.seen),
            (&mut self.answered, flags.answered),
            (&mut self.flagged, flags.flagged),
            (&mut self.deleted, flags.deleted),
            (&mut self.draft, flags.draft),
        ];
        for (mine, requested) in system {
            if requested {
                *mine = set;
            }
        }
        for keyword in &flags.keywords {
            let existing = self.keywords.iter().position(|k| k.eq_ignore_ascii_case(keyword));
            match (set, existing) {
                (true, None) => self.keywords.push(keyword.clone()),
                (false, Some(i)) => {
                    self.keywords.remove(i);
                }
                _ => {}
            }
        }
        *self != before
    }
}

impl PartialEq for Flags {
    fn eq(&self, other: &Flags) -> bool {
        (self.seen, self.answered, self.flagged, self.deleted, self.draft)
            == (
                other.seen,
                other.answered,
                other.flagged,
                other.deleted,
                other.draft,
            )
            && self.keywords.len() == other.keywords.len()
            && self
                .keywords
                .iter()
                .all(|k| other.keywords.iter().any(|o| o.eq_ignore_ascii_case(k)))
    }
}

impl Eq for Flags {}

/// A message as shown in a list: enough to render a row without the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageSummary {
    pub uid: Uid,
    pub flags: Flags,
    pub envelope: Envelope,
    pub modseq: Option<ModSeq>,
}

/// Current flags of one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagUpdate {
    pub uid: Uid,
    pub flags: Flags,
    /// `None` when the server lacks CONDSTORE.
    pub modseq: Option<ModSeq>,
}

/// One part of a message's MIME tree as BODYSTRUCTURE describes it (RFC 9051 §7.5.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyPart {
    /// Lower-case MIME type, e.g. `text/plain` or `multipart/alternative`.
    pub content_type: String,
    /// Octets of the part's body in its transfer encoding; 0 for a multipart.
    pub size: u64,
    /// Whether the part is meant to be saved rather than shown: its disposition is `attachment`,
    /// or it has a file name.
    pub attachment: bool,
    /// The parts of a multipart, numbered from 1 in IMAP sections; empty for any other part.
    pub parts: Vec<BodyPart>,
}

/// The size and MIME structure of one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageStructure {
    pub uid: Uid,
    /// RFC822.SIZE: octets of the whole raw message.
    pub size: u64,
    pub body: BodyPart,
}

/// Something to fetch of a message (RFC 9051 §6.4.5).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Section {
    /// The whole raw message.
    Full,
    /// The message header, with the blank line that ends it.
    Header,
    /// The body of a message that isn't multipart.
    Text,
    /// The body of the part at this path, numbered from 1 as in `1.2`.
    Part(Vec<u32>),
    /// The MIME header of the part at this path.
    Mime(Vec<u32>),
}

/// A message stored without its body, which a background fetch should download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WantedBody {
    pub message: MessageId,
    pub uid: Uid,
    /// Background attempts that failed so far.
    pub failures: u32,
}

/// Unicode category Cf: bidirectional overrides, zero-width characters and the like, which
/// change how text reads without changing what it is.
pub fn is_format_char(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory as _};
    c.general_category() == GeneralCategory::Format
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid(n: u32) -> Uid {
        Uid::new(n).unwrap()
    }

    #[test]
    fn a_header_says_whether_the_whole_message_is_encrypted() {
        let encrypted = [
            "multipart/encrypted; protocol=\"application/pgp-encrypted\"",
            "Application/PKCS7-MIME; smime-type=enveloped-data",
            "application/x-pkcs7-mime; name=smime.p7m",
            "application/pkcs7-mime; smime-type=signed-data",
            "multipart/signed; protocol=\"application/pgp-signature\"",
            "text/plain",
        ]
        .map(|kind| HeaderMarks::of(&[("Content-type".into(), kind.into())]).encrypted);
        assert_eq!(encrypted, [true, true, true, false, false, false]);
    }

    #[test]
    fn an_smtp_server_is_named_like_the_incoming_one() {
        let named = |host| SmtpServer::named_like(host, "ada").host;
        assert_eq!(
            [
                "imap.example.org",
                "pop.example.org",
                "pop3.example.org",
                "mail.example.org"
            ]
            .map(named),
            [
                "smtp.example.org",
                "smtp.example.org",
                "smtp.example.org",
                "mail.example.org"
            ]
        );
    }

    #[test]
    fn the_guessed_smtp_server_is_named_like_the_imap_one() {
        let servers = ["imap.example.org", "mail.example.org", "IMAP.example.org"]
            .map(|host| SmtpServer::named_like(host, "ada"));
        assert_eq!(
            servers.map(|server| (server.host, server.port, server.tls, server.username)),
            [
                (
                    "smtp.example.org".to_owned(),
                    465,
                    TlsMode::Implicit,
                    "ada".to_owned()
                ),
                (
                    "mail.example.org".to_owned(),
                    465,
                    TlsMode::Implicit,
                    "ada".to_owned()
                ),
                (
                    "IMAP.example.org".to_owned(),
                    465,
                    TlsMode::Implicit,
                    "ada".to_owned()
                ),
            ]
        );
    }

    fn keywords(list: &[&str]) -> Flags {
        Flags {
            keywords: list.iter().map(std::string::ToString::to_string).collect(),
            ..Flags::default()
        }
    }

    #[test]
    fn zero_is_not_a_valid_uid() {
        assert_eq!(Uid::new(0), None);
    }

    #[test]
    fn zero_is_not_a_valid_uid_validity() {
        assert_eq!(UidValidity::new(0), None);
    }

    #[test]
    fn zero_is_not_a_valid_modseq() {
        assert_eq!(ModSeq::new(0), None);
    }

    #[test]
    fn uid_range_rejects_reversed_bounds() {
        assert_eq!(UidRange::new(uid(5), uid(4)), None);
    }

    #[test]
    fn uid_range_is_inclusive() {
        let range = UidRange::new(uid(2), uid(4)).unwrap();
        let inside: Vec<u32> = (1..=5).filter(|&n| range.contains(uid(n))).collect();
        assert_eq!(inside, [2, 3, 4]);
    }

    #[test]
    fn flags_compare_keywords_case_insensitively_in_any_order() {
        assert_eq!(keywords(&["$Later", "$Work"]), keywords(&["$work", "$Later"]));
    }

    #[test]
    fn flags_with_different_keywords_differ() {
        assert_ne!(keywords(&["$Work"]), keywords(&["$Later"]));
    }

    #[test]
    fn adding_a_set_flag_reports_no_change() {
        let mut flags = Flags {
            seen: true,
            ..Flags::default()
        };
        let seen = flags.clone();
        assert!(!flags.apply(StoreMode::Add, &seen));
    }

    #[test]
    fn add_leaves_other_flags_alone() {
        let mut flags = Flags {
            flagged: true,
            ..Flags::default()
        };
        flags.apply(
            StoreMode::Add,
            &Flags {
                seen: true,
                ..Flags::default()
            },
        );
        assert_eq!(
            flags,
            Flags {
                seen: true,
                flagged: true,
                ..Flags::default()
            }
        );
    }

    #[test]
    fn remove_clears_only_named_flags() {
        let mut flags = Flags {
            seen: true,
            flagged: true,
            ..Flags::default()
        };
        flags.apply(
            StoreMode::Remove,
            &Flags {
                seen: true,
                ..Flags::default()
            },
        );
        assert_eq!(
            flags,
            Flags {
                flagged: true,
                ..Flags::default()
            }
        );
    }

    #[test]
    fn replace_drops_unnamed_flags() {
        let mut flags = Flags {
            seen: true,
            keywords: vec!["$Work".into()],
            ..Flags::default()
        };
        let draft = Flags {
            draft: true,
            ..Flags::default()
        };
        flags.apply(StoreMode::Replace, &draft);
        assert_eq!(flags, draft);
    }

    #[test]
    fn keywords_match_case_insensitively() {
        let mut flags = keywords(&["$Work"]);
        assert!(!flags.apply(StoreMode::Add, &keywords(&["$work"])));
    }

    #[test]
    fn removing_a_keyword_ignores_case() {
        let mut flags = keywords(&["$Work", "$Later"]);
        flags.apply(StoreMode::Remove, &keywords(&["$WORK"]));
        assert_eq!(flags, keywords(&["$Later"]));
    }

    #[test]
    fn replacing_with_same_flags_in_other_case_reports_no_change() {
        let mut flags = keywords(&["$Work"]);
        assert!(!flags.apply(StoreMode::Replace, &keywords(&["$WORK"])));
    }

    #[test]
    fn header_fields_are_unfolded_up_to_the_blank_line() {
        let raw = b"Subject: two\r\n  lines\r\nMessage-ID:\r\n <a@example.org>\r\n\r\nBody: no\r\n";
        assert_eq!(
            header_fields(raw),
            [
                ("Subject".to_owned(), "two lines".to_owned()),
                ("Message-ID".to_owned(), "<a@example.org>".to_owned())
            ]
        );
    }

    #[test]
    fn list_and_bulk_fields_mean_sent_in_bulk() {
        for field in [
            "List-Id: Rust users <rust-users.example.org>",
            "list-unsubscribe: <mailto:leave@example.org>",
            "Precedence: Bulk",
            "Auto-Submitted: auto-generated",
        ] {
            assert!(
                HeaderMarks::of(&header_fields(field.as_bytes())).sent_in_bulk(),
                "{field}"
            );
        }
    }

    #[test]
    fn personal_mail_is_not_sent_in_bulk() {
        let raw = b"From: ada@example.org\r\nPrecedence: first-class\r\nAuto-Submitted: no\r\n";
        assert!(!HeaderMarks::of(&header_fields(raw)).sent_in_bulk());
    }
}
