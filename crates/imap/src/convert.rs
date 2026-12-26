use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{
    Address, BodyPart, Day, Envelope, Error, FlagUpdate, Flags, HeaderMarks, Mailbox, MailboxRole,
    MessageStructure, MessageSummary, ModSeq, Query, Result, Section, SyncState, Term, Uid, UidRange,
    UidValidity, header_fields, list_id,
};
use io_imap::rfc3501::select::ImapMailboxSelectData;
use io_imap::types::body::{BodyStructure, SpecificFields};
use io_imap::types::core::{AString, Atom, IString, NString, NString8, QuotedChar, Vec1};
use io_imap::types::datetime::NaiveDate;
use io_imap::types::envelope::{Address as ImapAddress, Envelope as ImapEnvelope};
use io_imap::types::fetch::{MessageDataItem, Part, Section as ImapSection};
use io_imap::types::flag::{Flag, FlagFetch, FlagNameAttribute, FlagPerm};
use io_imap::types::mailbox::Mailbox as ImapMailbox;
use io_imap::types::search::SearchKey;
use io_imap::types::sequence::{SeqOrUid, Sequence, SequenceSet};
use io_imap::types::status::StatusDataItem;
use mail_parser::{DateTime, HeaderForm};

pub(crate) fn mailbox_name(mailbox: &ImapMailbox<'_>) -> String {
    match mailbox {
        ImapMailbox::Inbox => "INBOX".to_owned(),
        ImapMailbox::Other(other) => String::from_utf8_lossy(other.inner().as_ref()).into_owned(),
    }
}

/// A LIST row: name, delimiter and attributes.
type Row<'a> = (ImapMailbox<'a>, Option<QuotedChar>, Vec<FlagNameAttribute<'a>>);

/// The roles a usual name gives a mailbox.
const NAMED_ROLES: [MailboxRole; 5] = [
    MailboxRole::Archive,
    MailboxRole::Trash,
    MailboxRole::Drafts,
    MailboxRole::Sent,
    MailboxRole::Junk,
];

/// The mailboxes of a whole LIST response. A role goes to the first mailbox with its special-use
/// attribute; without one, to a selectable top-level mailbox with a usual name.
pub(crate) fn mailboxes(rows: &[Row<'_>]) -> Vec<Mailbox> {
    let mut mailboxes: Vec<Mailbox> = Vec::with_capacity(rows.len());
    for (name, delimiter, attributes) in rows {
        let mut mailbox = mailbox(name, delimiter.as_ref(), attributes);
        if mailboxes.iter().any(|m| m.role == mailbox.role) {
            mailbox.spare_role = mailbox.role.take();
        }
        mailboxes.push(mailbox);
    }
    for role in NAMED_ROLES {
        if mailboxes.iter().any(|m| m.role == Some(role)) {
            continue;
        }
        let named = role.usual_names().iter().find_map(|name| {
            rows.iter()
                .zip(&mailboxes)
                .position(|((_, _, attributes), mailbox)| {
                    mailbox.purpose().is_none()
                        && mailbox.name.eq_ignore_ascii_case(name)
                        && !attributes.contains(&FlagNameAttribute::Noselect)
                })
        });
        if let Some(named) = named {
            mailboxes[named].role = Some(role);
        }
    }
    mailboxes
}

/// A LIST row, with the role its RFC 6154 special-use attributes give it.
fn mailbox(
    name: &ImapMailbox<'_>,
    delimiter: Option<&QuotedChar>,
    attributes: &[FlagNameAttribute<'_>],
) -> Mailbox {
    let role = match name {
        ImapMailbox::Inbox => Some(MailboxRole::Inbox),
        ImapMailbox::Other(_) => attributes.iter().find_map(special_use),
    };
    Mailbox {
        name: mailbox_name(name),
        delimiter: delimiter.map(QuotedChar::inner),
        role,
        spare_role: None,
        sync: None,
    }
}

fn special_use(attribute: &FlagNameAttribute<'_>) -> Option<MailboxRole> {
    match attribute.to_string().to_ascii_lowercase().as_str() {
        "\\sent" => Some(MailboxRole::Sent),
        "\\drafts" => Some(MailboxRole::Drafts),
        "\\trash" => Some(MailboxRole::Trash),
        "\\archive" => Some(MailboxRole::Archive),
        "\\junk" => Some(MailboxRole::Junk),
        _ => None,
    }
}

pub(crate) fn sync_state(data: &ImapMailboxSelectData) -> Result<SyncState> {
    let missing = |what: &str| Error::Protocol(format!("SELECT response lacks {what}"));
    let uid_validity = data
        .uid_validity
        .and_then(|v| UidValidity::new(v.get()))
        .ok_or_else(|| missing("UIDVALIDITY"))?;
    let uid_next = data
        .uid_next
        .and_then(|v| Uid::new(v.get()))
        .ok_or_else(|| missing("UIDNEXT"))?;
    let highest_modseq = match data.no_mod_seq {
        true => None,
        false => data.highest_mod_seq.and_then(ModSeq::new),
    };
    Ok(SyncState {
        uid_validity,
        uid_next,
        message_count: data.exists.unwrap_or(0),
        highest_modseq,
    })
}

/// Whether the selected mailbox keeps keywords a client makes up: PERMANENTFLAGS lists `\*`, or
/// is missing, which means every flag is kept (RFC 3501 §7.1).
pub(crate) fn keywords_allowed(data: &ImapMailboxSelectData) -> bool {
    data.permanent_flags
        .as_ref()
        .is_none_or(|flags| flags.contains(&FlagPerm::Asterisk))
}

pub(crate) fn status(items: &[StatusDataItem]) -> Result<SyncState> {
    let missing = |what: &str| Error::Protocol(format!("STATUS response lacks {what}"));
    let (mut uid_validity, mut uid_next, mut message_count, mut highest_modseq) = (None, None, None, None);
    for item in items {
        match *item {
            StatusDataItem::UidValidity(v) => uid_validity = UidValidity::new(v.get()),
            StatusDataItem::UidNext(n) => uid_next = Uid::new(n.get()),
            StatusDataItem::Messages(n) => message_count = Some(n),
            StatusDataItem::HighestModSeq(m) => highest_modseq = ModSeq::new(m),
            _ => {}
        }
    }
    Ok(SyncState {
        uid_validity: uid_validity.ok_or_else(|| missing("UIDVALIDITY"))?,
        uid_next: uid_next.ok_or_else(|| missing("UIDNEXT"))?,
        message_count: message_count.ok_or_else(|| missing("MESSAGES"))?,
        highest_modseq,
    })
}

pub(crate) fn flags(fetched: &[FlagFetch<'_>]) -> Flags {
    let mut flags = Flags::default();
    for flag in fetched {
        match flag {
            FlagFetch::Flag(Flag::Seen) => flags.seen = true,
            FlagFetch::Flag(Flag::Answered) => flags.answered = true,
            FlagFetch::Flag(Flag::Flagged) => flags.flagged = true,
            FlagFetch::Flag(Flag::Deleted) => flags.deleted = true,
            FlagFetch::Flag(Flag::Draft) => flags.draft = true,
            FlagFetch::Flag(Flag::Keyword(atom)) => flags.keywords.push(atom.inner().to_owned()),
            FlagFetch::Flag(Flag::Extension(_)) | FlagFetch::Recent => {}
        }
    }
    flags
}

pub(crate) fn imap_flags(flags: &Flags) -> Result<Vec<Flag<'static>>> {
    let system = [
        (flags.seen, Flag::Seen),
        (flags.answered, Flag::Answered),
        (flags.flagged, Flag::Flagged),
        (flags.deleted, Flag::Deleted),
        (flags.draft, Flag::Draft),
    ];
    let mut out: Vec<Flag<'static>> = system
        .into_iter()
        .filter_map(|(set, flag)| set.then_some(flag))
        .collect();
    for keyword in &flags.keywords {
        let atom = Atom::try_from(keyword.clone())
            .map_err(|_| Error::Protocol(format!("{keyword:?} is not a valid IMAP keyword")))?;
        out.push(Flag::Keyword(atom));
    }
    Ok(out)
}

/// The SEARCH key for `query`, every term as it is: give it a [`Query::for_server`], which leaves
/// out `has:attachment`, a criterion IMAP lacks.
pub(crate) fn search_key(query: &Query) -> Result<SearchKey<'static>> {
    let keys = |parts: &[Query]| parts.iter().map(search_key).collect::<Result<Vec<_>>>();
    Ok(match query {
        Query::And(parts) => Vec1::try_from(keys(parts)?).map_or(SearchKey::All, SearchKey::And),
        Query::Or(parts) => keys(parts)?
            .into_iter()
            .reduce(|a, b| SearchKey::Or(Box::new(a), Box::new(b)))
            .unwrap_or_else(|| SearchKey::Not(Box::new(SearchKey::All))),
        Query::Not(inner) => SearchKey::Not(Box::new(search_key(inner)?)),
        Query::Term(term) => match term {
            Term::Text(text) => SearchKey::Text(astring(text)?),
            Term::From(text) => SearchKey::From(astring(text)?),
            Term::To(text) => SearchKey::Or(
                Box::new(SearchKey::To(astring(text)?)),
                Box::new(SearchKey::Cc(astring(text)?)),
            ),
            Term::Subject(text) => SearchKey::Subject(astring(text)?),
            Term::Body(text) => SearchKey::Body(astring(text)?),
            Term::HasAttachment => SearchKey::All,
            Term::Unread => SearchKey::Unseen,
            Term::Read => SearchKey::Seen,
            Term::Starred => SearchKey::Flagged,
            Term::Before(day) => SearchKey::SentBefore(imap_date(*day)?),
            Term::After(day) => SearchKey::SentSince(imap_date(*day)?),
        },
    })
}

pub(crate) fn header_key(name: &str, value: &str) -> Result<SearchKey<'static>> {
    Ok(SearchKey::Header(astring(name)?, astring(value)?))
}

fn astring(text: &str) -> Result<AString<'static>> {
    AString::try_from(text.to_owned()).map_err(|e| Error::Protocol(format!("search for {text:?}: {e}")))
}

fn imap_date(day: Day) -> Result<NaiveDate> {
    let (month, day_of_month) = (day.month().unsigned_abs(), day.day().unsigned_abs());
    chrono::NaiveDate::from_ymd_opt(day.year().into(), month.into(), day_of_month.into())
        .and_then(|date| NaiveDate::try_from(date).ok())
        .ok_or_else(|| Error::Protocol(format!("{day:?} is not an IMAP date")))
}

pub(crate) fn uid_range(range: UidRange) -> SequenceSet {
    let first = SeqOrUid::Value(non_zero(range.first()));
    let last = SeqOrUid::Value(non_zero(range.last()));
    Sequence::Range(first, last).into()
}

/// The ranges as sent: a server may report `1:4294967295` (RFC 7162 §3.2.10).
pub(crate) fn uid_ranges(ranges: &[RangeInclusive<NonZeroU32>]) -> Vec<UidRange> {
    ranges
        .iter()
        .filter_map(|range| UidRange::new(Uid::new(range.start().get())?, Uid::new(range.end().get())?))
        .collect()
}

/// `None` when `uids` is empty.
pub(crate) fn uid_set(uids: &[Uid]) -> Option<SequenceSet> {
    SequenceSet::try_from(uids.iter().copied().map(non_zero).collect::<Vec<_>>()).ok()
}

fn non_zero(uid: Uid) -> NonZeroU32 {
    NonZeroU32::new(uid.get()).unwrap_or(NonZeroU32::MIN)
}

/// The section numbers of the part at `path`, as BINARY names a part.
pub(crate) fn part_numbers(path: &[u32]) -> Result<Vec<NonZeroU32>> {
    let numbers: Option<Vec<NonZeroU32>> = path.iter().map(|&n| NonZeroU32::new(n)).collect();
    numbers
        .filter(|numbers| !numbers.is_empty())
        .ok_or_else(|| Error::Protocol(format!("no MIME part at {path:?}")))
}

/// The `BODY.PEEK[...]` section that fetches `section`; `None` for the whole message.
pub(crate) fn imap_section(section: &Section) -> Result<Option<ImapSection<'static>>> {
    let part = |path: &[u32]| {
        let numbers = part_numbers(path)?;
        Vec1::try_from(numbers)
            .map(Part)
            .map_err(|_| Error::Protocol(format!("no MIME part at {path:?}")))
    };
    Ok(match section {
        Section::Full => None,
        Section::Header => Some(ImapSection::Header(None)),
        Section::Text => Some(ImapSection::Text(None)),
        Section::Part(path) => Some(ImapSection::Part(part(path)?)),
        Section::Mime(path) => Some(ImapSection::Mime(part(path)?)),
    })
}

pub(crate) fn body_part(structure: &BodyStructure<'_>) -> BodyPart {
    match structure {
        BodyStructure::Single { body, extension_data } => {
            let (kind, subtype) = match &body.specific {
                SpecificFields::Basic { r#type, subtype } => (text(r#type), text(subtype)),
                SpecificFields::Message { .. } => ("message".into(), "rfc822".into()),
                SpecificFields::Text { subtype, .. } => ("text".into(), text(subtype)),
            };
            let disposition = extension_data
                .as_ref()
                .and_then(|e| e.tail.as_ref())
                .and_then(|d| d.disposition.as_ref());
            let named = |params: &[(IString, IString)], name: &str| {
                params.iter().any(|(key, _)| text(key).eq_ignore_ascii_case(name))
            };
            let attachment = named(&body.basic.parameter_list, "name")
                || disposition.is_some_and(|(kind, params)| {
                    text(kind).eq_ignore_ascii_case("attachment") || named(params, "filename")
                });
            BodyPart {
                content_type: format!("{kind}/{subtype}").to_ascii_lowercase(),
                size: body.basic.size.into(),
                attachment,
                parts: Vec::new(),
            }
        }
        BodyStructure::Multi { bodies, subtype, .. } => BodyPart {
            content_type: format!("multipart/{}", text(subtype)).to_ascii_lowercase(),
            size: 0,
            attachment: false,
            parts: bodies.as_ref().iter().map(body_part).collect(),
        },
    }
}

fn text(value: &IString<'_>) -> String {
    lossy(value.as_ref())
}

/// The items of one FETCH response that the engine reads.
#[derive(Default)]
pub(crate) struct Fetched<'a> {
    pub uid: Option<Uid>,
    pub flags: Option<Flags>,
    pub envelope: Option<&'a ImapEnvelope<'a>>,
    pub modseq: Option<ModSeq>,
    /// The `BODY[...]` item: a header section or a body chunk, whichever was asked for.
    pub body: Option<&'a [u8]>,
    /// Every `BODY[...]` item, by section: `None` for NIL.
    pub sections: Vec<(Option<&'a ImapSection<'a>>, Option<&'a [u8]>)>,
    pub size: Option<u32>,
    pub structure: Option<&'a BodyStructure<'a>>,
}

impl<'a> Fetched<'a> {
    pub fn new(items: &'a [MessageDataItem<'a>]) -> Self {
        let mut fetched = Self::default();
        for item in items {
            match item {
                MessageDataItem::Uid(uid) => fetched.uid = Uid::new(uid.get()),
                MessageDataItem::Flags(list) => fetched.flags = Some(flags(list)),
                MessageDataItem::Envelope(envelope) => fetched.envelope = Some(envelope),
                MessageDataItem::ModSeq(modseq) => fetched.modseq = ModSeq::new(modseq.get()),
                MessageDataItem::BodyExt { section, data, .. } => {
                    let data = bytes(data);
                    fetched.body = Some(data.unwrap_or_default());
                    fetched.sections.push((section.as_ref(), data));
                }
                MessageDataItem::Binary { value, .. } => {
                    fetched.body = Some(match value {
                        NString8::NString(value) => bytes(value).unwrap_or_default(),
                        NString8::Literal8(literal) => literal.data.as_ref(),
                    });
                }
                MessageDataItem::Rfc822Size(size) => fetched.size = Some(*size),
                MessageDataItem::BodyStructure(structure) => fetched.structure = Some(structure),
                _ => {}
            }
        }
        fetched
    }

    /// The body item, when fetched as `BODY.PEEK[HEADER.FIELDS (...)]` of
    /// [`summary_fields`], holds the References header and those of [`HeaderMarks`].
    pub fn summary(self) -> Option<MessageSummary> {
        Some(MessageSummary {
            uid: self.uid?,
            flags: self.flags.unwrap_or_default(),
            envelope: self.envelope.map_or_default(|e| envelope(e, self.body)),
            modseq: self.modseq,
        })
    }

    pub fn structure(self) -> Option<MessageStructure> {
        Some(MessageStructure {
            uid: self.uid?,
            size: self.size?.into(),
            body: body_part(self.structure?),
        })
    }

    /// The content of `section`, when the response has it: `None` within for NIL.
    pub fn section(&self, section: Option<&ImapSection<'_>>) -> Option<Option<&'a [u8]>> {
        self.sections
            .iter()
            .find(|(s, _)| *s == section)
            .map(|(_, data)| *data)
    }

    pub fn flag_update(self) -> Option<FlagUpdate> {
        Some(FlagUpdate {
            uid: self.uid?,
            flags: self.flags?,
            modseq: self.modseq,
        })
    }
}

/// The header fields a summary fetches besides the ENVELOPE: References, and those that say how
/// the message was sent.
pub(crate) fn summary_fields() -> impl Iterator<Item = &'static str> {
    ["References"].into_iter().chain(HeaderMarks::fields())
}

pub(crate) fn envelope(envelope: &ImapEnvelope<'_>, header: Option<&[u8]>) -> Envelope {
    let fields = header.map_or_default(header_fields);
    Envelope {
        from: addresses(&envelope.from),
        to: addresses(&envelope.to),
        cc: addresses(&envelope.cc),
        subject: bytes(&envelope.subject).map(decode),
        date: bytes(&envelope.date).and_then(date),
        message_id: bytes(&envelope.message_id).map(lossy),
        in_reply_to: bytes(&envelope.in_reply_to).map(lossy),
        references: fields
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("references"))
            .flat_map(|(_, ids)| message_ids(ids))
            .collect(),
        marks: HeaderMarks::of(&fields),
        list_id: list_id(&fields),
    }
}

/// Group markers (RFC 3501 §7.4.2: NIL host) carry no address and are skipped.
fn addresses(list: &[ImapAddress<'_>]) -> Vec<Address> {
    list.iter()
        .filter_map(|address| {
            let mailbox = bytes(&address.mailbox)?;
            let host = bytes(&address.host)?;
            Some(Address {
                name: bytes(&address.name).map(decode).filter(|n| !n.is_empty()),
                email: format!("{}@{}", lossy(mailbox), lossy(host)),
            })
        })
        .collect()
}

fn bytes<'a>(value: &'a NString<'_>) -> Option<&'a [u8]> {
    value.0.as_ref().map(AsRef::as_ref)
}

fn decode(raw: &[u8]) -> String {
    HeaderForm::Text
        .parse(raw)
        .value()
        .as_text()
        .unwrap_or_default()
        .to_owned()
}

fn lossy(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).trim().to_owned()
}

fn date(raw: &[u8]) -> Option<SystemTime> {
    let date = HeaderForm::Date
        .parse(raw)
        .value()
        .as_datetime()
        .filter(DateTime::is_valid)?;
    let seconds = u64::try_from(date.to_timestamp()).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
}

/// The `<id>` tokens of a References header (RFC 5322 §3.6.4).
fn message_ids(header: &str) -> Vec<String> {
    header
        .split('<')
        .skip(1)
        .filter_map(|rest| rest.split_once('>'))
        .map(|(id, _)| format!("<{id}>"))
        .collect()
}

#[cfg(test)]
mod tests {
    use io_imap::codec::ResponseCodec;
    use io_imap::codec::decode::Decoder;
    use std::collections::BTreeSet;

    use engine::StoreMode;
    use io_imap::types::response::{Data, Response};
    use proptest::prelude::*;

    use super::*;

    fn data(line: &str) -> Data<'static> {
        match ResponseCodec::new().decode_static(line.as_bytes()) {
            Ok((_, Response::Data(data))) => data,
            other => panic!("not a data response: {other:?}"),
        }
    }

    fn row(line: &str) -> Row<'static> {
        match data(line) {
            Data::List {
                items,
                delimiter,
                mailbox: name,
            } => (name, delimiter, items),
            other => panic!("not LIST: {other:?}"),
        }
    }

    fn listed(line: &str) -> Mailbox {
        mailboxes(&[row(line)]).remove(0)
    }

    fn roles(lines: &[&str]) -> Vec<Option<MailboxRole>> {
        let rows: Vec<_> = lines
            .iter()
            .map(|line| row(&format!("* LIST {line}\r\n")))
            .collect();
        mailboxes(&rows).into_iter().map(|m| m.role).collect()
    }

    fn fetch_items(line: &str) -> Vec<MessageDataItem<'static>> {
        match data(line) {
            Data::Fetch { items, .. } => items.into_inner(),
            other => panic!("not FETCH: {other:?}"),
        }
    }

    fn uid(n: u32) -> Uid {
        Uid::new(n).unwrap()
    }

    fn search_command(query: &str) -> String {
        use io_imap::codec::CommandCodec;
        use io_imap::codec::encode::Encoder;
        use io_imap::types::command::{Command, CommandBody};

        let key = search_key(&Query::parse(query).for_server()).unwrap();
        let command = Command::new("A", CommandBody::search(None, Vec1::from(key), true)).unwrap();
        String::from_utf8(CommandCodec::default().encode(&command).dump()).unwrap()
    }

    #[test]
    fn search_sends_operators_or_groups_and_negation() {
        assert_eq!(
            search_command("from:ada (invoice OR receipt) -is:unread to:bob before:2026-03-15"),
            "A UID SEARCH (FROM ada OR TEXT invoice TEXT receipt NOT UNSEEN OR TO bob CC bob \
             SENTBEFORE \"16-Mar-2026\")\r\n"
        );
    }

    #[test]
    fn search_for_what_imap_cannot_express_is_all() {
        assert_eq!(search_command("has:attachment"), "A UID SEARCH ALL\r\n");
    }

    const ENVELOPE: &str = r#"("Wed, 11 Nov 2026 17:00:00 +0000" "=?utf-8?q?Gr=C3=BC=C3=9Fe_aus_M=C3=BCnchen?=" (("=?utf-8?B?RGF2ZSBNw7xsbGVy?=" NIL "dave" "example.net")) NIL NIL (("Alice Example" NIL "alice" "rust-mail.test")("Team" NIL NIL NIL)("Carol" NIL "carol" "example.org")(NIL NIL NIL NIL)) (("Bob" NIL "bob" "rust-mail.test")) NIL "<31@corpus.rust-mail.test>" "<32@corpus.rust-mail.test>")"#;

    fn summary_with_references() -> MessageSummary {
        let references = "References: <30@corpus.rust-mail.test>\r\n <31@corpus.rust-mail.test>\r\n\r\n";
        let line = format!(
            "* 29 FETCH (UID 29 FLAGS (\\Seen $Work) ENVELOPE {ENVELOPE} MODSEQ (40) BODY[HEADER.FIELDS (REFERENCES)] {{{}}}\r\n{references})\r\n",
            references.len()
        );
        Fetched::new(&fetch_items(&line)).summary().unwrap()
    }

    #[test]
    fn inbox_has_the_inbox_role() {
        assert_eq!(
            listed("* LIST () \"/\" \"INBOX\"\r\n").role,
            Some(MailboxRole::Inbox)
        );
    }

    #[test]
    fn special_use_attribute_sets_the_role() {
        let sent = listed("* LIST (\\HasNoChildren \\Sent) \"/\" \"Sent Items\"\r\n");
        assert_eq!(
            (sent.name.as_str(), sent.delimiter, sent.role),
            ("Sent Items", Some('/'), Some(MailboxRole::Sent))
        );
    }

    #[test]
    fn special_use_matches_case_insensitively() {
        assert_eq!(
            listed("* LIST (\\JUNK) \"/\" \"Junk Mail\"\r\n").role,
            Some(MailboxRole::Junk)
        );
    }

    #[test]
    fn mailbox_without_special_use_has_no_role() {
        assert_eq!(listed("* LIST (\\HasChildren) \".\" \"Projects\"\r\n").role, None);
    }

    #[test]
    fn usual_names_give_roles_without_attributes() {
        assert_eq!(
            roles(&[
                r#"() "/" "Bin""#,
                r#"() "/" "SENT""#,
                r#"() "/" "archive""#,
                r#"() "/" "Drafts""#,
                r#"() "/" "Spam""#,
                r#"() "/" "Projects""#,
            ]),
            [
                Some(MailboxRole::Trash),
                Some(MailboxRole::Sent),
                Some(MailboxRole::Archive),
                Some(MailboxRole::Drafts),
                Some(MailboxRole::Junk),
                None
            ]
        );
    }

    #[test]
    fn usual_name_gives_no_role_to_a_nested_or_unselectable_mailbox() {
        assert_eq!(
            roles(&[
                r#"() "/" "Projects/Archive""#,
                r#"(\Noselect) "/" "Archive""#,
                r#"() "/" "Archives""#,
            ]),
            [None, None, Some(MailboxRole::Archive)]
        );
    }

    #[test]
    fn attribute_wins_over_a_usual_name_listed_before_it() {
        assert_eq!(
            roles(&[r#"() "/" "Trash""#, r#"(\Trash) "/" "Papierkorb""#]),
            [None, Some(MailboxRole::Trash)]
        );
    }

    #[test]
    fn attribute_wins_over_the_name_of_its_own_mailbox() {
        assert_eq!(
            roles(&[r#"(\Archive) "/" "Trash""#]),
            [Some(MailboxRole::Archive)]
        );
    }

    #[test]
    fn two_folders_with_usual_names_share_no_role_and_the_likelier_name_gets_it() {
        assert_eq!(
            roles(&[r#"() "/" "Deleted Items""#, r#"() "/" "Trash""#]),
            [None, Some(MailboxRole::Trash)]
        );
    }

    #[test]
    fn two_folders_with_one_attribute_share_no_role() {
        assert_eq!(
            roles(&[r#"(\Sent) "/" "Outgoing""#, r#"(\Sent) "/" "Sent""#]),
            [Some(MailboxRole::Sent), None]
        );
    }

    #[test]
    fn a_second_folder_with_an_attribute_keeps_its_purpose_and_takes_no_role_by_name() {
        let rows = [
            row("* LIST (\\Junk) \"/\" \"Spam\"\r\n"),
            row("* LIST (\\Junk) \"/\" \"Archive\"\r\n"),
        ];
        let second = &mailboxes(&rows)[1];
        assert_eq!((second.role, second.purpose()), (None, Some(MailboxRole::Junk)));
    }

    #[test]
    fn select_data_becomes_sync_state() {
        let data = ImapMailboxSelectData {
            exists: Some(30),
            uid_next: NonZeroU32::new(31),
            uid_validity: NonZeroU32::new(7),
            highest_mod_seq: Some(53),
            ..Default::default()
        };
        assert_eq!(
            sync_state(&data).unwrap(),
            SyncState {
                uid_validity: UidValidity::new(7).unwrap(),
                uid_next: uid(31),
                message_count: 30,
                highest_modseq: ModSeq::new(53),
            }
        );
    }

    #[test]
    fn new_keywords_are_allowed_unless_permanentflags_leaves_out_the_asterisk() {
        let with = |permanent_flags| ImapMailboxSelectData {
            permanent_flags,
            ..Default::default()
        };
        assert!(keywords_allowed(&with(None)));
        assert!(keywords_allowed(&with(Some(vec![
            FlagPerm::Flag(Flag::Seen),
            FlagPerm::Asterisk
        ]))));
        assert!(!keywords_allowed(&with(Some(vec![FlagPerm::Flag(Flag::Seen)]))));
    }

    #[test]
    fn nomodseq_mailbox_has_no_highest_modseq() {
        let data = ImapMailboxSelectData {
            uid_next: NonZeroU32::new(1),
            uid_validity: NonZeroU32::new(1),
            highest_mod_seq: Some(9),
            no_mod_seq: true,
            ..Default::default()
        };
        assert_eq!(sync_state(&data).unwrap().highest_modseq, None);
    }

    #[test]
    fn select_without_uidvalidity_is_a_protocol_error() {
        let data = ImapMailboxSelectData {
            uid_next: NonZeroU32::new(1),
            ..Default::default()
        };
        assert!(matches!(sync_state(&data), Err(Error::Protocol(_))));
    }

    #[test]
    fn fetch_reads_uid_flags_and_modseq() {
        let summary = summary_with_references();
        let expected = Flags {
            seen: true,
            keywords: vec!["$Work".into()],
            ..Flags::default()
        };
        assert_eq!(
            (summary.uid, summary.flags, summary.modseq),
            (uid(29), expected, ModSeq::new(40))
        );
    }

    #[test]
    fn subject_encoded_words_are_decoded() {
        assert_eq!(
            summary_with_references().envelope.subject.as_deref(),
            Some("Grüße aus München")
        );
    }

    #[test]
    fn address_names_are_decoded() {
        assert_eq!(
            summary_with_references().envelope.from,
            [Address {
                name: Some("Dave Müller".into()),
                email: "dave@example.net".into()
            }]
        );
    }

    #[test]
    fn group_markers_are_skipped() {
        let to: Vec<String> = summary_with_references()
            .envelope
            .to
            .into_iter()
            .map(|a| a.email)
            .collect();
        assert_eq!(to, ["alice@rust-mail.test", "carol@example.org"]);
    }

    #[test]
    fn envelope_date_is_parsed() {
        let date = summary_with_references().envelope.date.unwrap();
        assert_eq!(date.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1_794_416_400);
    }

    #[test]
    fn wrong_weekday_still_parses() {
        assert_eq!(
            date(b"Mon, 11 Nov 2026 17:00:00 +0000"),
            date(b"Wed, 11 Nov 2026 17:00:00 +0000")
        );
    }

    #[test]
    fn message_ids_keep_their_angle_brackets() {
        let envelope = summary_with_references().envelope;
        assert_eq!(
            (envelope.message_id, envelope.in_reply_to),
            (
                Some("<32@corpus.rust-mail.test>".into()),
                Some("<31@corpus.rust-mail.test>".into())
            )
        );
    }

    #[test]
    fn folded_references_header_lists_every_id() {
        assert_eq!(
            summary_with_references().envelope.references,
            ["<30@corpus.rust-mail.test>", "<31@corpus.rust-mail.test>"]
        );
    }

    #[test]
    fn a_list_id_among_the_fields_marks_bulk_mail_names_its_list_and_is_no_reference() {
        let header =
            "References: <30@corpus.rust-mail.test>\r\nList-Id: Users <users.rust-mail.test>\r\n\r\n";
        let line = format!(
            "* 29 FETCH (UID 29 FLAGS () ENVELOPE {ENVELOPE} BODY[HEADER.FIELDS (REFERENCES LIST-ID)] {{{}}}\r\n{header})\r\n",
            header.len()
        );
        let envelope = Fetched::new(&fetch_items(&line)).summary().unwrap().envelope;
        assert_eq!(
            (
                envelope.references,
                envelope.marks.sent_in_bulk(),
                envelope.list_id
            ),
            (
                vec!["<30@corpus.rust-mail.test>".to_owned()],
                true,
                Some("users.rust-mail.test".to_owned())
            )
        );
    }

    #[test]
    fn fetch_without_uid_is_no_summary() {
        let items = fetch_items("* 1 FETCH (FLAGS (\\Seen))\r\n");
        assert!(Fetched::new(&items).summary().is_none());
    }

    #[test]
    fn changedsince_fetch_becomes_a_flag_update() {
        let items = fetch_items("* 5 FETCH (UID 5 FLAGS (\\Flagged) MODSEQ (60))\r\n");
        assert_eq!(
            Fetched::new(&items).flag_update(),
            Some(FlagUpdate {
                uid: uid(5),
                flags: Flags {
                    flagged: true,
                    ..Flags::default()
                },
                modseq: ModSeq::new(60),
            })
        );
    }

    #[test]
    fn body_chunk_is_the_literal() {
        let items = fetch_items("* 3 FETCH (UID 3 BODY[]<0> {5}\r\nFrom:)\r\n");
        assert_eq!(Fetched::new(&items).body, Some(&b"From:"[..]));
    }

    #[test]
    fn nil_body_is_empty() {
        let items = fetch_items("* 3 FETCH (UID 3 BODY[]<900> NIL)\r\n");
        assert_eq!(Fetched::new(&items).body, Some(&b""[..]));
    }

    #[test]
    fn nil_section_is_told_apart_from_an_empty_literal() {
        let nil = fetch_items("* 3 FETCH (UID 3 BODY[] NIL)\r\n");
        let empty = fetch_items("* 3 FETCH (UID 3 BODY[] {0}\r\n)\r\n");
        assert_eq!(
            (
                Fetched::new(&nil).section(None),
                Fetched::new(&empty).section(None)
            ),
            (Some(None), Some(Some(&b""[..])))
        );
    }

    #[test]
    fn keyword_with_a_space_is_rejected() {
        let flags = Flags {
            keywords: vec!["two words".into()],
            ..Flags::default()
        };
        assert!(matches!(imap_flags(&flags), Err(Error::Protocol(_))));
    }

    #[test]
    fn date_with_comments_and_obsolete_zone_parses() {
        assert_eq!(
            date(b"Wed, 11 Nov 2026 12:00:00 EST (Eastern)"),
            date(b"Wed, 11 Nov 2026 17:00:00 +0000")
        );
    }

    #[test]
    fn unparseable_date_is_none() {
        assert_eq!(date(b"yesterday"), None);
    }

    #[test]
    fn empty_uid_list_has_no_set() {
        assert!(uid_set(&[]).is_none());
    }

    /// A UID near either end of the range, or anywhere.
    fn any_uid() -> impl Strategy<Value = u32> {
        prop_oneof![1..=64u32, u32::MAX - 64..=u32::MAX, 1..=u32::MAX]
    }

    /// Flags as the engine builds them: a STORE onto no flags, which drops repeated keywords.
    fn engine_flags() -> impl Strategy<Value = Flags> {
        let keyword = "[!#$&'+-\\[^-z|}~]{1,16}";
        (any::<[bool; 5]>(), prop::collection::vec(keyword, 0..6)).prop_map(
            |([seen, answered, flagged, deleted, draft], keywords)| {
                let mut flags = Flags::default();
                let requested = Flags {
                    seen,
                    answered,
                    flagged,
                    deleted,
                    draft,
                    keywords,
                };
                flags.apply(StoreMode::Add, &requested);
                flags
            },
        )
    }

    proptest! {
        #[test]
        fn prop_uid_set_exact(spans in prop::collection::vec((any_uid(), 0..64u32), 0..8)) {
            let positive = |n| NonZeroU32::new(n).unwrap();
            let ranges: Vec<_> = spans
                .iter()
                .map(|&(start, len)| positive(start)..=positive(start.saturating_add(len)))
                .collect();
            let expected: BTreeSet<u32> = spans
                .iter()
                .flat_map(|&(start, len)| start..=start.saturating_add(len))
                .collect();
            let uids: Vec<Uid> = uid_ranges(&ranges)
                .into_iter()
                .flat_map(|range| (range.first().get()..=range.last().get()).map(uid))
                .collect();
            let listed: BTreeSet<u32> = uid_set(&uids)
                .map_or_default(|set| set.iter(NonZeroU32::MAX).map(NonZeroU32::get).collect());
            prop_assert_eq!(listed, expected);
        }

        #[test]
        fn prop_flags_round_trip(flags in engine_flags()) {
            let fetched: Vec<FlagFetch> = imap_flags(&flags)
                .unwrap()
                .into_iter()
                .map(FlagFetch::Flag)
                .collect();
            prop_assert_eq!(super::flags(&fetched), flags);
        }
    }
}
