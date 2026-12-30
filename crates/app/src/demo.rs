//! A demo account for tests, scripted runs and memory checks: an Inbox of the five corpus
//! newsletters (#12) on top of `count` generated messages, newest first. It has no password, so
//! it never syncs.

use std::path::Path;
use std::time::{Duration, SystemTime};
use std::{fs, io};

use engine::{
    Account, AccountId, Address, CategoryStore as _, Envelope, Filed, Flags, Identities, Identity, Lacking,
    Mailbox, MailboxRole, MessageId, MessageSummary, SyncState, TlsMode, Uid, UidValidity,
};
use jiff::civil::{Date, date};
use mail_store::Store;

const SENDERS: [&str; 16] = [
    "Ada Lovelace",
    "Grace Hopper",
    "Alan Turing",
    "Katherine Johnson",
    "Linus Torvalds",
    "Margaret Hamilton",
    "Dennis Ritchie",
    "Barbara Liskov",
    "Ken Thompson",
    "Frances Allen",
    "Donald Knuth",
    "Radia Perlman",
    "GitHub",
    "Hetzner Billing",
    "Deutsche Bahn",
    "Mailing list: rust-users",
];

const SUBJECTS: [&str; 12] = [
    "Invoice {} for your account",
    "Build {} passed on main",
    "Notes from the planning call ({})",
    "Your order {} has shipped",
    "Ticket {}: login fails on Wayland",
    "Weekly digest, issue {}",
    "Slides for talk {}",
    "Booking confirmation {}",
    "Review of patch {}",
    "Reminder: dentist appointment {}",
    "[rust-users] Thread {}: async traits",
    "Draft agenda {} for Thursday",
];

pub(crate) const BODIES: [&str; 7] = [
    "Thanks, the second option reads better to me.",
    "Attached is the summary we talked about on Tuesday.",
    "Can you take a look before Thursday?",
    "The build finished in 4 minutes with no warnings.",
    "Your receipt and the delivery details are below.",
    "Quick reminder about the change to the schedule.",
    "I think we can ship this once the tests pass.",
];

/// A letter of the mail window beside Appearance's choices.
pub(crate) struct Letter {
    pub(crate) sender: &'static str,
    pub(crate) address: &'static str,
    /// How many messages its thread holds.
    pub(crate) count: usize,
    pub(crate) subject: &'static str,
    pub(crate) snippet: &'static str,
    pub(crate) time: &'static str,
    pub(crate) unread: bool,
    pub(crate) flagged: bool,
}

const fn letter(
    [sender, address, subject, snippet, time]: [&'static str; 5],
    count: usize,
    unread: bool,
    flagged: bool,
) -> Letter {
    Letter {
        sender,
        address,
        count,
        subject,
        snippet,
        time,
        unread,
        flagged,
    }
}

/// The day the mail window beside Appearance's choices is read on.
pub(crate) const LETTERS_READ: Date = date(2026, 12, 24);

/// Made-up letters under the day each came, newest first. The first is the open one, whose text is
/// [`OPEN_LETTER`].
pub(crate) const LETTERS: [(Date, &[Letter]); 3] = [
    (
        LETTERS_READ,
        &[
            letter(
                [
                    "Inès Laurent",
                    "ines@example.org",
                    "Keys to the flat on rue Lepic",
                    "The spare keys are with Madame Roy",
                    "08:49",
                ],
                1,
                true,
                false,
            ),
            letter(
                [
                    "Atelier Vasseur",
                    "atelier@example.org",
                    "Proofs of the winter poster",
                    "Both blues are on the table by the window",
                    "08:31",
                ],
                1,
                true,
                true,
            ),
            letter(
                [
                    "Marek Dvořák",
                    "marek@example.org",
                    "Minutes from Thursday",
                    "Short this time. Who does what is at the end",
                    "07:58",
                ],
                1,
                false,
                false,
            ),
            letter(
                [
                    "Nora Lindqvist",
                    "nora@example.org",
                    "Lisbon in March",
                    "The night train is back, so we could skip the flight",
                    "06:55",
                ],
                6,
                true,
                false,
            ),
        ],
    ),
    (
        date(2026, 12, 23),
        &[
            letter(
                [
                    "Théo Marchand",
                    "theo@example.org",
                    "Rehearsal moved to Tuesday",
                    "Same room, an hour later",
                    "18:05",
                ],
                1,
                false,
                false,
            ),
            letter(
                [
                    "Carol Jones",
                    "carol@example.org",
                    "Signed copy for your records",
                    "Nothing changed since the draft",
                    "17:20",
                ],
                1,
                true,
                false,
            ),
            letter(
                [
                    "Δήμητρα Κάλλας",
                    "dimitra@example.org",
                    "Τα εισιτήρια του πλοίου για τον Απρίλιο",
                    "Τα πήρα σήμερα το πρωί",
                    "14:37",
                ],
                1,
                true,
                false,
            ),
            letter(
                [
                    "Paola Conti",
                    "paola@example.org",
                    "Invoice 218",
                    "Attached, with the travel split out",
                    "11:09",
                ],
                1,
                false,
                false,
            ),
            letter(
                [
                    "Hugo Brandt",
                    "hugo@example.org",
                    "A date for the roof repair",
                    "They need the ladder from your side",
                    "09:30",
                ],
                2,
                true,
                false,
            ),
        ],
    ),
    (
        date(2026, 12, 22),
        &[
            letter(
                [
                    "Maison Keller",
                    "maison@example.org",
                    "The piano tuner can come on the 29th",
                    "Before noon, if that suits you",
                    "17:48",
                ],
                1,
                true,
                false,
            ),
            letter(
                [
                    "Samuel Okafor",
                    "samuel@example.org",
                    "Photos from the lighthouse walk",
                    "The last one is my favourite",
                    "12:15",
                ],
                1,
                false,
                false,
            ),
            letter(
                [
                    "Librairie Morel",
                    "librairie@example.org",
                    "Your book has arrived",
                    "We keep it for you until the 10th",
                    "10:02",
                ],
                1,
                false,
                false,
            ),
        ],
    ),
];

/// The faces of three who wrote [`LETTERS`], by address (docs/brand/BRAND.md, "Sample photos").
pub(crate) const FACES: [(&str, &[u8]); 3] = [
    ("ines@example.org", include_bytes!("../assets/people/ines.jpg")),
    ("nora@example.org", include_bytes!("../assets/people/nora.jpg")),
    ("hugo@example.org", include_bytes!("../assets/people/hugo.jpg")),
];

/// The paragraphs of the first of [`LETTERS`].
pub(crate) const OPEN_LETTER: [&str; 5] = [
    "Hello Bea,",
    "The spare keys are with Madame Roy on the second floor. She is in until eleven, then again after \
     four. The street door sticks when it rains, so give it a push.",
    "The heating takes an hour to warm up. If the balcony door won't close, lift it first and then pull.",
    "See you on the 28th,",
    "Inès",
];

/// The corpus newsletters the reader renders (#12), newest first.
pub(crate) const NEWSLETTERS: [&[u8]; 5] = [
    include_bytes!("../../mime/tests/corpus/01-newsletter-tables.eml"),
    include_bytes!("../../mime/tests/corpus/29-newsletter-essay.eml"),
    include_bytes!("../../mime/tests/corpus/30-newsletter-receipt.eml"),
    include_bytes!("../../mime/tests/corpus/31-newsletter-release-notes.eml"),
    include_bytes!("../../mime/tests/corpus/32-newsletter-promo-columns.eml"),
];

/// A message with a `cid:` banner in its HTML and photos, a PDF, a CSV and a script attached, for
/// [`deliver`].
pub const PHOTOS: &[u8] = include_bytes!("../../mime/tests/corpus/33-photos-attachments.eml");

const MAILBOXES: [(&str, Option<MailboxRole>); 6] = [
    ("INBOX", Some(MailboxRole::Inbox)),
    ("Drafts", Some(MailboxRole::Drafts)),
    ("Sent", Some(MailboxRole::Sent)),
    ("Archive", Some(MailboxRole::Archive)),
    ("Junk", Some(MailboxRole::Junk)),
    ("Trash", Some(MailboxRole::Trash)),
];

/// The one message in Junk, read, with a remote image that must never load.
const JUNK_MAIL: &[u8] = b"From: Prize Desk <winner@prizes.example>\r\n\
    Subject: You won a gift card\r\n\
    Message-ID: <gift-card@prizes.example>\r\n\
    Content-Type: text/html; charset=utf-8\r\n\r\n\
    <p>Dear winner,</p><p>Claim your gift card before midnight.</p>\
    <img src=\"https://prizes.example/banner.png\" width=\"480\" height=\"120\">\r\n";

/// A shop's sale, which is filed under Promotions by its header.
pub const PROMOTION: &[u8] = b"From: Kettle & Co <hello@kettle.example>\r\n\
    Subject: 20% off every teapot this weekend\r\n\
    Message-ID: <teapots@kettle.example>\r\n\
    List-Unsubscribe: <https://kettle.example/unsubscribe>\r\n\
    Feedback-ID: teapots:kettle:campaign:mailer\r\n\
    Content-Type: text/plain; charset=utf-8\r\n\r\n\
    Every teapot is 20% off until Sunday. Shop the sale now.\r\n";

const SOCIAL: &[u8] = b"From: LinkedIn <notifications@linkedin.com>\r\n\
    Subject: Grace Hopper wants to connect\r\n\
    Message-ID: <connect@linkedin.com>\r\n\
    List-Unsubscribe: <https://www.linkedin.com/unsubscribe>\r\n\
    Content-Type: text/plain; charset=utf-8\r\n\r\n\
    Grace Hopper sent you an invitation to connect.\r\n";

const MINUTES_BETWEEN_MESSAGES: u64 = 37;
/// Every tenth generated message answers the one before it, so some threads hold two.
const REPLY_EVERY: usize = 10;

/// Saves the demo account with its mailboxes, and `count` generated messages plus the five
/// newsletters in its Inbox, every third generated one unread, and one message in Junk. Returns the
/// account.
pub fn seed(store: &mut Store, count: usize) -> mail_store::Result<AccountId> {
    store.take_sender_photos_question()?;
    seed_unasked(store, count)
}

/// [`seed`] in a profile that hasn't been asked whose photos show: every other scripted run has
/// answered, so no question stands in its way.
pub(crate) fn seed_unasked(store: &mut Store, count: usize) -> mail_store::Result<AccountId> {
    let last = store.accounts()?.iter().map(|account| account.id.0).max();
    let id = AccountId(last.unwrap_or(0) + 1);
    let email = format!("demo{}@example.org", id.0);
    store.save_account(&Account {
        id,
        name: None,
        protocol: engine::Protocol::Imap,
        host: "imap.example.org".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: email.clone(),
        smtp: engine::SmtpServer::named_like("imap.example.org", &email),
        identities: Identities::new(Identity {
            name: Some("Ada Lovelace".into()),
            email: email.clone(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    })?;
    let total = count + NEWSLETTERS.len();
    let (mut inbox, mut junk) = (None, None);
    for (name, role) in MAILBOXES {
        let messages = match role {
            Some(MailboxRole::Inbox) => total,
            Some(MailboxRole::Junk) => 1,
            _ => 0,
        };
        let mailbox = store.save_mailbox(id, &mailbox(name, role, messages))?;
        match role {
            Some(MailboxRole::Inbox) => inbox = Some(mailbox),
            Some(MailboxRole::Junk) => junk = Some(mailbox),
            _ => {}
        }
    }
    let inbox = inbox.expect("the demo mailboxes include an Inbox");
    let junk = junk.expect("the demo mailboxes include Junk");

    let now = SystemTime::now();
    let generated: Vec<_> = (0..count)
        .map(|index| generated(index, count, now, &email))
        .collect();
    let ids = store.add_messages(inbox, &generated)?;
    for (index, id) in ids.into_iter().enumerate() {
        let body = BODIES[index % BODIES.len()];
        let raw = format!("Content-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n");
        store.set_body(id, raw.as_bytes(), body)?;
    }

    let parsed: Vec<_> = NEWSLETTERS.iter().map(|raw| mail_mime::parse(raw)).collect();
    let newsletters: Vec<_> = parsed
        .iter()
        .enumerate()
        .map(|(index, message)| MessageSummary {
            uid: uid(total - index),
            flags: Flags::default(),
            envelope: Envelope {
                date: Some(now - minutes(index as u64)),
                ..message.envelope.clone()
            },
            modseq: None,
        })
        .collect();
    let ids = store.add_messages(inbox, &newsletters)?;
    for (id, raw) in ids.into_iter().zip(NEWSLETTERS) {
        store.save_body(id, raw)?;
    }

    let prize = MessageSummary {
        uid: uid(1),
        flags: Flags {
            seen: true,
            ..Flags::default()
        },
        envelope: Envelope {
            date: Some(now - minutes(MINUTES_BETWEEN_MESSAGES)),
            ..mail_mime::parse(JUNK_MAIL).envelope
        },
        modseq: None,
    };
    for id in store.add_messages(junk, &[prize])? {
        store.save_body(id, JUNK_MAIL)?;
    }
    Ok(id)
}

/// An invitation from Marek Dvořák, as Google sends one, to the first demo account.
pub const INVITATION: &[u8] = include_bytes!("../../mime/tests/corpus/34-invitation-google.eml");

/// A later mail about the meeting of [`INVITATION`]: another time, or that it is off.
macro_rules! rehearsal {
    ($subject:literal, $method:literal, $starts:literal, $ends:literal, $sequence:literal) => {
        concat!(
            "From: =?UTF-8?B?TWFyZWsgRHZvxZnDoWs=?= <marek@choir.example>\r\nTo: demo1@example.org\r\n",
            "Subject: ",
            $subject,
            ": Rehearsal for the spring concert\r\nMessage-ID: <",
            $sequence,
            "@choir.example>\r\nMIME-Version: 1.0\r\n",
            "Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n",
            "--b\r\nContent-Type: text/plain\r\n\r\n",
            "The church has a funeral on Tuesday. See you soon.\r\n\r\nMarek\r\n",
            "--b\r\nContent-Type: text/calendar; charset=utf-8; method=",
            $method,
            "\r\n\r\nBEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\n",
            "UID:7kukuqrfedlm2f9t0@google.com\r\nSEQUENCE:",
            $sequence,
            "\r\nDTSTAMP:20261229T080000Z\r\nDTSTART:",
            $starts,
            "\r\nDTEND:",
            $ends,
            "\r\nSUMMARY:Rehearsal for the spring concert\r\n",
            "LOCATION:Studio 2\\, 14 Rue de la Lune\\, Paris\r\n",
            "ORGANIZER;CN=Marek Dvořák:mailto:marek@choir.example\r\n",
            "ATTENDEE;PARTSTAT=ACCEPTED:mailto:marek@choir.example\r\n",
            "ATTENDEE;RSVP=TRUE:mailto:demo1@example.org\r\nATTENDEE;RSVP=TRUE:mailto:theo@choir.example\r\n",
            "END:VEVENT\r\nEND:VCALENDAR\r\n--b--\r\n"
        )
        .as_bytes()
    };
}

/// [`INVITATION`] moved to the next day.
pub const INVITATION_UPDATE: &[u8] = rehearsal!(
    "Updated invitation",
    "REQUEST",
    "20270113T170000Z",
    "20270113T183000Z",
    "1"
);

/// [`INVITATION`] taken back.
pub const INVITATION_CANCELLED: &[u8] = rehearsal!(
    "Cancelled event",
    "CANCEL",
    "20270113T170000Z",
    "20270113T183000Z",
    "2"
);

/// A message for [`announce`]: its header only, as sync lists one before downloading its body.
pub const UNDOWNLOADED: &[u8] =
    b"From: Grace Hopper <grace@example.org>\r\nTo: demo@example.org\r\nSubject: Minutes from Thursday\r\n\r\n";

/// What Thunderbird would keep: each folder, and for each message its marks (`X-Mozilla-Status`), day in March
/// 2024, sender, subject and text.
type Kept = (
    &'static str,
    &'static [(&'static str, u8, &'static str, &'static str, &'static str)],
);

const KEPT: [Kept; 5] = [
    (
        "Inbox",
        &[
            (
                "0001",
                4,
                "Harbour Office <office@harbour.example>",
                "Your berth for the season",
                "Berth 14 is yours from the first of April until the end of September.",
            ),
            (
                "0007",
                11,
                "Ada Lovelace <ada@example.org>",
                "Charts for the crossing",
                "The new charts arrived. Shall we go through them on Sunday?",
            ),
            (
                "0000",
                18,
                "Katherine Johnson <katherine@example.org>",
                "Tide tables",
                "High water is at 6:12 and 18:37 all week.",
            ),
            (
                "0009",
                19,
                "Prize Desk <winner@prizes.example>",
                "You won a boat",
                "Deleted long ago.",
            ),
        ],
    ),
    (
        "Sent",
        &[
            (
                "0001",
                12,
                "Demo <demo@example.org>",
                "Re: Charts for the crossing",
                "Sunday at ten works for me.",
            ),
            (
                "0001",
                20,
                "Demo <demo@example.org>",
                "Mooring lines",
                "Could you order two more of the twelve metre ones?",
            ),
        ],
    ),
    (
        "Sailing club",
        &[
            (
                "0001",
                6,
                "Grace Hopper <grace@example.org>",
                "Winter storage",
                "The hall is free from November. Tell me by Friday if you want a place.",
            ),
            (
                "0005",
                21,
                "Theo <theo@club.example>",
                "Race on Saturday",
                "The start is at ten, weather permitting.",
            ),
        ],
    ),
    (
        "Sailing club.sbd/Invoices",
        &[(
            "0001",
            27,
            "Treasurer <treasurer@club.example>",
            "Invoice for 2024",
            "Membership for the year: 180 euros.",
        )],
    ),
    ("Drafts", &[]),
];

/// The HTML newsletter among [`KEPT`], whose picture is on a server.
const KEPT_NEWSLETTER: &str = "From - Fri Mar 22 08:00:00 2024\nX-Mozilla-Status: 0001\n\
    From: The Lighthouse <news@lighthouse.example>\nSubject: Lights of the north coast\n\
    Date: Fri, 22 Mar 2024 08:00:00 +0000\nMessage-ID: <lights@lighthouse.example>\n\
    Content-Type: text/html; charset=utf-8\n\n\
    <h1>Lights of the north coast</h1><p>Twelve lighthouses you can visit this summer.</p>\
    <img src=\"https://lighthouse.example/coast.jpg\" width=\"480\" height=\"240\" alt=\"The coast\">\n\n";

/// Contacts another app exported, of whom `other-keys` of the driver gives the first four a key.
pub(crate) const CONTACTS: &str = "BEGIN:VCARD\nVERSION:3.0\nUID:ines\nN:Laurent;Inès;;;\nFN:Inès Laurent\n\
    ORG:Atelier Laurent\nEMAIL;TYPE=work:ines@example.org\nEMAIL;TYPE=home:ines.laurent@post.example\n\
    TEL;TYPE=cell:+33 6 12 34 56 78\nNOTE:Prints the etchings. Call before noon\\, never on Mondays.\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:3.0\nUID:hugo\nN:Brandt;Hugo;;;\nFN:Hugo Brandt\nORG:Brandt & Söhne\n\
    EMAIL:hugo@example.org\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:3.0\nUID:marek\nN:Novák;Marek;;;\nFN:Marek Novák\nEMAIL:marek@example.org\n\
    TEL:+420 601 234 567\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:4.0\nUID:theo\nN:Marchand;Théo;;;\nFN:Théo Marchand\nEMAIL:theo@example.org\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:4.0\nUID:amara\nN:Okafor;Amara;;;\nFN:Amara Okafor\nORG:Harbour Authority\n\
    EMAIL:amara.okafor@harbour.example\nTEL:+234 803 123 4567\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:4.0\nUID:harbour\nFN:Harbour Office\nORG:Harbour Authority\n\
    TEL:+351 21 392 2000\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:3.0\nUID:jun\nN:Tanaka;Jun;;;\nFN:Jun Tanaka\nEMAIL:jun@tanaka.example\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:3.0\nUID:priya\nN:Raman;Priya;;;\nFN:Priya Raman\nEMAIL:priya@raman.example\n\
    TEL:+91 98765 43210\nEND:VCARD\n\
    BEGIN:VCARD\nVERSION:3.0\nUID:sofia\nN:Marques;Sofia;;;\nFN:Sofia Marques\n\
    EMAIL:sofia.marques@lisboa.example\nEND:VCARD\n";

/// Writes the mail of another app to `directory`, as Thunderbird keeps it. One message of its Inbox is
/// damaged.
pub fn write_thunderbird(directory: &Path) -> io::Result<()> {
    for (name, messages) in KEPT {
        let mut mbox = String::new();
        for (marks, day, from, subject, text) in messages {
            let id = subject.replace(' ', "-");
            mbox += &format!(
                "From - Mon Mar {day:02} 09:30:00 2024\nX-Mozilla-Status: {marks}\nFrom: {from}\n\
                 To: Demo <demo@example.org>\nSubject: {subject}\nDate: {day} Mar 2024 09:30:00 +0000\n\
                 Message-ID: <{id}@kept.example>\n\n{text}\n\n"
            );
        }
        if name == "Inbox" {
            mbox += "From - Sat Mar 23 09:30:00 2024\nThe disk was full, so only this is left of it.\n\n";
            mbox += KEPT_NEWSLETTER;
        }
        let path = directory.join(name);
        if let Some(above) = path.parent() {
            fs::create_dir_all(above)?;
        }
        fs::write(path, mbox)?;
    }
    Ok(())
}

/// Puts the raw message `raw` in the Inbox of the last demo account, stored whole, as its newest
/// message. `None` when there is no demo account.
pub fn deliver(store: &mut Store, raw: &[u8]) -> mail_store::Result<Option<MessageId>> {
    deliver_in(store, MailboxRole::Inbox, raw)
}

/// As [`deliver`], in the account's mailbox for `role`.
pub(crate) fn deliver_in(
    store: &mut Store,
    role: MailboxRole,
    raw: &[u8],
) -> mail_store::Result<Option<MessageId>> {
    let Some(id) = announce_in(store, role, raw)? else {
        return Ok(None);
    };
    store.save_body(id, raw)?;
    Ok(Some(id))
}

/// As [`deliver`], with only the envelope stored: a message whose body isn't downloaded yet.
pub fn announce(store: &mut Store, raw: &[u8]) -> mail_store::Result<Option<MessageId>> {
    announce_in(store, MailboxRole::Inbox, raw)
}

fn announce_in(store: &mut Store, role: MailboxRole, raw: &[u8]) -> mail_store::Result<Option<MessageId>> {
    let Some(account) = store.accounts()?.into_iter().map(|account| account.id).max() else {
        return Ok(None);
    };
    let Some(mailbox) = store
        .mailboxes(account)?
        .into_iter()
        .find_map(|(id, mailbox)| (mailbox.role == Some(role)).then_some(id))
    else {
        return Ok(None);
    };
    let last = store.uids(mailbox)?.last().map_or(0, |uid| uid.get());
    let message = MessageSummary {
        uid: uid(last as usize + 1),
        flags: Flags::default(),
        envelope: Envelope {
            date: Some(SystemTime::now()),
            ..mail_mime::parse(raw).envelope
        },
        modseq: None,
    };
    Ok(Some(store.add_messages(mailbox, &[message])?[0]))
}

/// Adds a promotion and a social network's mail to the last demo Inbox, then files all demo mail
/// under categories by what is stored of it.
pub fn categorise(store: &mut Store) -> engine::Result<()> {
    for raw in [PROMOTION, SOCIAL] {
        deliver(store, raw)?;
    }
    file(store)
}

/// Files all demo mail under categories by what is stored of it.
pub fn file(store: &mut Store) -> engine::Result<()> {
    for account in store.accounts()? {
        loop {
            let batch = store.file_due(account.id, 500)?;
            if batch == Filed::default() {
                break;
            }
            for lacking in batch.lacking {
                let (Lacking::Header(message) | Lacking::Body(message)) = lacking;
                store.file(message, None)?;
            }
        }
    }
    Ok(())
}

fn mailbox(name: &str, role: Option<MailboxRole>, messages: usize) -> Mailbox {
    Mailbox {
        name: name.into(),
        delimiter: Some('/'),
        role,
        spare_role: None,
        sync: Some(SyncState {
            uid_validity: UidValidity::new(1).expect("1 is a valid UIDVALIDITY"),
            uid_next: uid(messages + 1),
            message_count: messages as u32,
            highest_modseq: None,
        }),
    }
}

fn generated(index: usize, count: usize, now: SystemTime, to: &str) -> MessageSummary {
    let number = count - index;
    let replies = index.is_multiple_of(REPLY_EVERY) && index + 1 < count;
    let subject = if replies {
        format!("Re: {}", subject(index + 1, number - 1))
    } else {
        subject(index, number)
    };
    let previous = || message_id(number - 1);
    MessageSummary {
        uid: uid(number),
        flags: Flags {
            seen: !index.is_multiple_of(3),
            ..Flags::default()
        },
        envelope: Envelope {
            from: vec![Address {
                name: Some(SENDERS[index % SENDERS.len()].into()),
                email: format!("sender{}@example.org", index % SENDERS.len()),
            }],
            to: vec![Address {
                name: None,
                email: to.into(),
            }],
            subject: Some(subject),
            date: Some(now - minutes(10 + index as u64 * MINUTES_BETWEEN_MESSAGES)),
            message_id: Some(message_id(number)),
            in_reply_to: replies.then(previous),
            references: replies.then(previous).into_iter().collect(),
            ..Envelope::default()
        },
        modseq: None,
    }
}

fn subject(index: usize, number: usize) -> String {
    SUBJECTS[index % SUBJECTS.len()].replace("{}", &number.to_string())
}

fn message_id(number: usize) -> String {
    format!("demo-{number}@example.org")
}

fn minutes(minutes: u64) -> Duration {
    Duration::from_secs(minutes * 60)
}

fn uid(number: usize) -> Uid {
    Uid::new(number as u32).expect("demo UIDs start at 1")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded(count: usize) -> (tempfile::TempDir, Store, AccountId) {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::open(
            &directory.path().join("mail.db"),
            &mail_store::Key::from_bytes([1; 32]),
        )
        .unwrap();
        let account = seed(&mut store, count).unwrap();
        (directory, store, account)
    }

    fn inbox(store: &Store, account: AccountId) -> engine::MailboxId {
        let mailboxes = store.mailboxes(account).unwrap();
        let (id, _) = mailboxes
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap();
        id
    }

    #[test]
    fn every_tenth_message_answers_the_one_before() {
        let (_directory, store, account) = seeded(20);
        let threads = store.threads(inbox(&store, account)).unwrap();
        assert_eq!(threads.len(), 5 + 20 - 2);
    }

    #[test]
    fn a_delivered_message_is_the_newest_thread_with_its_body_stored() {
        let (_directory, mut store, account) = seeded(3);
        let raw = b"Subject: Photos from Lisbon\r\n\r\nSee attached.\r\n";
        let id = deliver(&mut store, raw).unwrap().unwrap();
        let inbox = inbox(&store, account);
        let threads = store.threads(inbox).unwrap();
        let rows = store.thread_rows(inbox, &threads[..1]).unwrap();
        assert_eq!(
            (rows[0].subject.as_deref(), store.body(id).unwrap().as_deref()),
            (Some("Photos from Lisbon"), Some(&raw[..]))
        );
    }
}
