//! Made-up mail, so the apps have something to show before they can sign in to an account: every kind of
//! email the reader handles, and enough older ones to scroll through.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use engine::{
    Acceptance, Account, AccountId, Address, CategoryStore as _, Condition, Envelope, Flags, Identities,
    Identity, Mailbox, MailboxId, MailboxRole, Matches, MessageSummary, Operator, Protocol, Rule, RuleAction,
    SmtpServer, SyncState, TextField, TlsMode, Uid, UidValidity,
};
use mail_mime::{Draft, NewAttachment, build_message};
use mail_pgp::testing::TestKey;
use mail_pgp::{
    Fingerprint, HttpsKeys, KeyClient, Protection, PublicKey, SecretKeyStore, generate_key, protect,
};
use mail_service::openpgp::Keys;
use mail_store::{Store, Template};

use crate::{Look, MailError, MailStore, Mark, RichText};

const BEA: (&str, &str) = ("Bea Moreau", "bea@example.org");
const STUDIO: (&str, &str) = ("Bea Moreau, studio", "studio@example.net");
const INES: (&str, &str) = ("Inès Laurent", "ines@example.org");
const CAROL: (&str, &str) = ("Carol Jones", "carol@example.net");
const HUGO: (&str, &str) = ("Hugo Brandt", "hugo@example.org");
const NORA: (&str, &str) = ("Nora Lindqvist", "nora@example.org");
const PAOLA: (&str, &str) = ("Paola Conti", "paola@example.net");

const HOUR: u64 = 60;
const DAY: u64 = 24 * HOUR;

/// Sender, address and subject of the older mail.
const OLDER: [(&str, &str, &str); 6] = [
    ("Ada Moreau", "ada@example.org", "Notes from Tuesday"),
    (
        "Jonas Lind",
        "jonas@example.net",
        "The train is at 9:40, not 9:14",
    ),
    (
        "Harbour Library",
        "loans@library.example",
        "Two books are due on Friday",
    ),
    ("Mira Okafor", "mira@example.org", "Photos from the lake"),
    (
        "Print shop",
        "orders@print.example",
        "Your proof is ready to check",
    ),
    ("Tomas Reyes", "tomas@example.net", "Dinner on Saturday?"),
];
/// How far apart two of them were sent.
const APART: Duration = Duration::from_secs(47 * 60);

/// An email to store: `minutes` old.
struct Letter {
    raw: Vec<u8>,
    minutes: u64,
    flags: Flags,
}

#[uniffi::export]
impl MailStore {
    /// Fills an empty store with an account and an Inbox of `count` made-up conversations: first one of each
    /// kind, then older ones. A store that has an account already is left as it is.
    pub fn add_sample_mail(&self, count: u32) -> Result<(), MailError> {
        let mut store = self.lock();
        if !store.accounts()?.is_empty() {
            return Ok(());
        }
        let account = store.add_account(&sample_account())?;
        let mut folders = HashMap::new();
        for (name, role) in [
            ("INBOX", MailboxRole::Inbox),
            ("Drafts", MailboxRole::Drafts),
            ("Sent", MailboxRole::Sent),
            ("Archive", MailboxRole::Archive),
            ("Junk", MailboxRole::Junk),
            ("Trash", MailboxRole::Trash),
        ] {
            folders.insert(name, store.save_mailbox(account, &sample_mailbox(name, role))?);
        }
        for rule in sample_rules(account) {
            store.save_rule(None, rule)?;
        }
        store.save_template(None, &sample_template())?;
        let mut conversations = sample_conversations(&mut store)?;
        conversations.truncate(usize::try_from(count).unwrap_or(usize::MAX));
        let older = count.saturating_sub(u32::try_from(conversations.len()).unwrap_or(u32::MAX));
        let mut letters = HashMap::from([("Junk", vec![junk()]), ("Drafts", unfinished())]);
        for (folder, letter) in conversations.into_iter().flatten() {
            letters.entry(folder).or_default().push(letter);
        }
        add_older(&mut store, folders["INBOX"], older)?;
        for (folder, letters) in letters {
            add(&mut store, folders[folder], older, &letters)?;
        }
        for folder in folders.into_values() {
            store.settle_moves(folder)?;
        }
        Ok(())
    }
}

fn failed(error: impl std::fmt::Display) -> MailError {
    MailError::Store {
        reason: error.to_string(),
    }
}

fn address((name, email): (&str, &str)) -> Address {
    Address {
        name: Some(name.to_owned()),
        email: email.to_owned(),
    }
}

fn identity((name, email): (&str, &str)) -> Identity {
    Identity {
        name: Some(name.to_owned()),
        email: email.to_owned(),
        reply_to: None,
        signature: String::new(),
    }
}

fn sample_account() -> Account {
    let (_, username) = BEA;
    let mut identities = Identities::new(identity(BEA));
    identities.add(Identity {
        signature: "Studio Moreau, Paris".to_owned(),
        ..identity(STUDIO)
    });
    Account {
        id: AccountId(0),
        name: None,
        protocol: Protocol::Imap,
        host: "imap.example.org".to_owned(),
        port: 993,
        tls: TlsMode::Implicit,
        username: username.to_owned(),
        smtp: SmtpServer::named_like("imap.example.org", username),
        identities,
        oauth: None,
    }
}

fn sample_rules(account: AccountId) -> [Rule; 2] {
    let contains = |field, value: &str| Condition::Text {
        field,
        operator: Operator::Contains,
        value: value.to_owned(),
    };
    let rule = |name: &str, conditions, action| Rule {
        account,
        name: name.to_owned(),
        enabled: true,
        matches: Matches::All,
        conditions,
        actions: vec![action],
    };
    [
        rule(
            "Receipts",
            vec![contains(TextField::Subject, "invoice")],
            RuleAction::Move("Archive".to_owned()),
        ),
        rule(
            "Choir files",
            vec![Condition::Attachment(true), contains(TextField::From, "Théo")],
            RuleAction::Flag,
        ),
    ]
}

fn sample_template() -> Template {
    let hours =
        "The studio is at 14 rue des Martyrs, second courtyard.\n\nWe are open Tuesday to Saturday, 10 to 6.";
    let start = u32::try_from(hours.find("Tuesday").unwrap_or(0)).unwrap_or(0);
    let body = RichText {
        text: hours.to_owned(),
        marks: vec![Mark {
            start,
            end: start + 19,
            look: Look::Bold,
        }],
    };
    Template {
        name: "Studio address and opening hours".to_owned(),
        subject: "Visiting the studio".to_owned(),
        html: body.html(),
        text: body.text,
    }
}

/// The numbering every sample folder is under.
const NUMBERING: Option<UidValidity> = UidValidity::new(1);

fn sample_mailbox(name: &str, role: MailboxRole) -> Mailbox {
    let last = Uid::new(u32::MAX);
    Mailbox {
        name: name.to_owned(),
        delimiter: Some('/'),
        role: Some(role),
        spare_role: None,
        sync: NUMBERING.zip(last).map(|(uid_validity, uid_next)| SyncState {
            uid_validity,
            uid_next,
            message_count: 0,
            highest_modseq: None,
        }),
    }
}

/// Stores `letters` in `folder` with their bodies, numbered on from `after`.
fn add(store: &mut Store, folder: MailboxId, after: u32, letters: &[Letter]) -> Result<(), MailError> {
    let now = SystemTime::now();
    let summaries: Vec<MessageSummary> = letters
        .iter()
        .zip(after + 1..)
        .filter_map(|(letter, uid)| {
            Some(MessageSummary {
                uid: Uid::new(uid)?,
                flags: letter.flags.clone(),
                envelope: Envelope {
                    date: now.checked_sub(Duration::from_secs(letter.minutes * 60)),
                    ..mail_mime::parse(&letter.raw).envelope
                },
                modseq: None,
            })
        })
        .collect();
    let ids = store.add_messages(folder, &summaries)?;
    for (id, letter) in ids.into_iter().zip(letters) {
        store.save_body(id, &letter.raw)?;
        store.file(id, None).map_err(failed)?;
    }
    Ok(())
}

/// `count` emails of which only the header is here, the newest four days old.
fn add_older(store: &mut Store, inbox: MailboxId, count: u32) -> Result<(), MailError> {
    let newest = SystemTime::now() - Duration::from_secs(4 * DAY * 60);
    let messages: Vec<MessageSummary> = (1..=count)
        .filter_map(|n| {
            Some(MessageSummary {
                uid: Uid::new(n)?,
                flags: read(),
                envelope: older(n, newest - APART * (count - n)),
                modseq: None,
            })
        })
        .collect();
    store.add_messages(inbox, &messages)?;
    Ok(())
}

fn older(n: u32, date: SystemTime) -> Envelope {
    let letter = usize::try_from(n).unwrap_or(0) % OLDER.len();
    let (name, email, subject) = OLDER[letter];
    Envelope {
        from: vec![address((name, email))],
        to: vec![address(BEA)],
        // Numbered, so that no two of them are one conversation.
        subject: Some(format!("{subject} ({n})")),
        date: Some(date),
        message_id: Some(format!("sample-{n}@merle.example")),
        ..Envelope::default()
    }
}

fn read() -> Flags {
    Flags {
        seen: true,
        ..Flags::default()
    }
}

fn unread() -> Flags {
    Flags::default()
}

fn draft(from: (&str, &str), to: (&str, &str), subject: &str, text: &str) -> Draft {
    Draft {
        to: vec![address(to)],
        subject: subject.to_owned(),
        text: text.into(),
        ..Draft::new(&identity(from))
    }
}

/// One conversation: its emails, each with the folder it is in.
type Letters = Vec<(&'static str, Letter)>;

fn inbox(raw: Vec<u8>, minutes: u64, flags: Flags) -> Letters {
    vec![("INBOX", Letter { raw, minutes, flags })]
}

/// The secret keys of the people who write to Bea, which her store never sees.
struct Theirs(Vec<Vec<u8>>);

impl SecretKeyStore for Theirs {
    fn save_secret_key(&mut self, _: &Fingerprint, key: Vec<u8>) -> mail_pgp::Result<()> {
        self.0.push(key);
        Ok(())
    }

    fn secret_keys(&self) -> mail_pgp::Result<Vec<Vec<u8>>> {
        Ok(self.0.clone())
    }
}

/// The keys that can be found online, but for the made-up domains, which are never asked: of the people there only
/// Paola has published one, and offline@example.net can't be asked about.
#[derive(Default)]
pub(crate) struct SampleKeys(HttpsKeys);

impl KeyClient for SampleKeys {
    fn get(&self, url: &str) -> mail_pgp::Result<Option<Vec<u8>>> {
        if ![
            "example.org",
            "example.net",
            "%40example.",
            ".example/",
            ".invalid",
        ]
        .iter()
        .any(|made_up| url.contains(made_up))
        {
            return self.0.get(url);
        }
        if url.contains("offline") {
            return Err(mail_pgp::Error::Lookup("offline".to_owned()));
        }
        match url.to_lowercase().ends_with("/by-email/paola%40example.net") {
            true => generate_key(&address(PAOLA), &mut Theirs(Vec::new()))?
                .to_bytes()
                .map(Some),
            false => Ok(None),
        }
    }
}

/// Makes a key for `who` and keeps its public half in `store`, as far as Bea accepted it.
fn meet(
    who: (&str, &str),
    accepted: Acceptance,
    theirs: &mut Theirs,
    store: &mut Store,
) -> Result<(), MailError> {
    let key = generate_key(&address(who), theirs).map_err(failed)?;
    let bytes = key.to_bytes().map_err(failed)?;
    store.import_public_key(who.1, &bytes)?;
    store.set_acceptance(who.1, &bytes, accepted)?;
    Ok(())
}

/// One conversation of each kind the reader handles, newest first.
fn sample_conversations(store: &mut Store) -> Result<Vec<Letters>, MailError> {
    // The kind of key Homebase makes, which the phones must open (#393).
    let own: PublicKey = TestKey::p384(&[BEA.1]).save(&mut Keys(&mut *store));
    let mut theirs = Theirs(Vec::new());
    meet(INES, Acceptance::Verified, &mut theirs, store)?;
    meet(CAROL, Acceptance::Accepted, &mut theirs, store)?;
    meet(HUGO, Acceptance::Verified, &mut theirs, store)?;
    let new = generate_key(&address(HUGO), &mut Theirs(Vec::new())).map_err(failed)?;
    let an_hour_ago = SystemTime::now() - Duration::from_secs(60 * 60);
    store.collect_autocrypt_key(HUGO.1, &new.to_bytes().map_err(failed)?, an_hour_ago)?;
    let to_bea = [(BEA.1.to_owned(), own)];
    let sealed = |draft: &Draft| protect(draft, Protection::SignAndEncrypt, &to_bea, &theirs).map_err(failed);

    let keys = sealed(&draft(
        INES,
        BEA,
        "Keys to the flat on rue Lepic",
        "Hello Bea,\n\nThe spare keys are with Madame Roy on the second floor. She is in until eleven, then again \
         after four. The street door code is 4071B, so please don’t forward this one.\n\nThe heating takes an hour \
         to warm up. If the kitchen window sticks, lift it first and then pull.\n\nSee you on Saturday,\nInès",
    ))?;
    let minutes = build_message(&Draft {
        cc: vec![address(NORA), address(CAROL)],
        ..draft(
            ("Marek Dvořák", "marek@example.org"),
            BEA,
            "Minutes from Thursday",
            "Short this time. The hall is booked for the ninth and the caretaker has the plan of the stage.\n\nOpen: \
             who brings the second projector, and whether we print the programme or put it on the wall.\n\nThe \
             rest is at https://example.org/minutes/2026-12.\n\nMarek",
        )
    });
    let rehearsal = build_message(&draft(
        ("Théo Marchand", "theo@example.net"),
        BEA,
        "Rehearsal moved to Tuesday",
        "Same room, half an hour later. Bring the pencil copy, there are two new cuts in the third movement.",
    ));
    let records = sealed(&draft(
        CAROL,
        BEA,
        "Signed copy for your records",
        "Hello Bea,\n\nNothing changed since the draft. Keep this one, the notary has the other.\n\nCarol",
    ))?;
    let ferry = build_message(&draft(
        ("Δήμητρα Κάλλας", "dimitra@example.org"),
        BEA,
        "Τα εισιτήρια του πλοίου για τον Απρίλιο",
        "Καλησπέρα Μπέα,\n\nΒρήκα θέσεις στο πλοίο της Παρασκευής. Να τις κλείσω;\n\nΔήμητρα",
    ));
    let invoice = build_message(&Draft {
        attachments: vec![NewAttachment {
            name: "Invoice 218.pdf".to_owned(),
            content_type: "application/pdf".to_owned(),
            data: page("Invoice 218"),
        }],
        ..draft(
            PAOLA,
            BEA,
            "Invoice 218",
            "Attached, with the travel split out as you asked.",
        )
    });
    let signed = protect(
        &draft(
            HUGO,
            BEA,
            "New account number for the roof repair",
            "Hello Bea,\n\nPlease send the last payment to the old account.\n\nHugo",
        ),
        Protection::Sign,
        &[],
        &theirs,
    )
    .map_err(failed)?;
    let tampered = String::from_utf8_lossy(&signed).replace("the old account", "the new account");

    let starred = Flags {
        flagged: true,
        ..unread()
    };
    Ok(vec![
        inbox(keys, 4, unread()),
        inbox(posters(), 22, starred),
        inbox(minutes, 55, read()),
        lisbon(),
        inbox(rehearsal, DAY - 9 * HOUR, read()),
        inbox(records, DAY + HOUR, unread()),
        inbox(ferry, DAY + 3 * HOUR, unread()),
        inbox(invoice, 2 * DAY, read()),
        inbox(tampered.into_bytes(), 2 * DAY + HOUR, unread()),
        inbox(invited(), 2 * DAY + 2 * HOUR, read()),
    ])
}

/// A conversation of six, with Bea's two answers in Sent.
fn lisbon() -> Letters {
    let turns = [
        (
            NORA,
            3 * DAY,
            "Shall we go to Lisbon in March? The choir is off for the last two weeks.",
        ),
        (BEA, 3 * DAY - 2 * HOUR, "Yes. Flying or the train?"),
        (
            NORA,
            2 * DAY + 5 * HOUR,
            "Train, if there is one. I'll look tonight.",
        ),
        (
            NORA,
            2 * DAY,
            "The day train takes eleven hours and changes twice.",
        ),
        (
            BEA,
            DAY + 6 * HOUR,
            "Eleven hours is a book and a half. Is there a night one?",
        ),
        (
            NORA,
            2 * HOUR,
            "The night train is back, so I would take that one: it leaves Madrid at ten and gets in for breakfast.\n\n\
             I can hold two berths until Friday. Do you want the upper or the lower one?\n\nNora",
        ),
    ];
    let mut references: Vec<String> = Vec::new();
    let mut letters = Vec::new();
    for (from, minutes, text) in turns {
        let (to, folder) = if from == BEA {
            (NORA, "Sent")
        } else {
            (BEA, "INBOX")
        };
        let subject = if references.is_empty() {
            "Lisbon in March"
        } else {
            "Re: Lisbon in March"
        };
        let raw = build_message(&Draft {
            in_reply_to: references.last().cloned(),
            references: references.clone(),
            ..draft(from, to, subject, text)
        });
        references.extend(mail_mime::parse(&raw).envelope.message_id);
        let flags = if minutes == 2 * HOUR { unread() } else { read() };
        letters.push((folder, Letter { raw, minutes, flags }));
    }
    letters
}

/// A PDF of one page that says `words`.
fn page(words: &str) -> Vec<u8> {
    let text = format!("BT /F 28 Tf 72 720 Td ({words}) Tj ET");
    let mut file = "%PDF-1.4\n".to_owned();
    let mut places = String::new();
    for (n, object) in (1..).zip([
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>"
            .to_owned(),
        format!("<</Length {}>>stream\n{text}\nendstream", text.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_owned(),
    ]) {
        places += &format!("{:010} 00000 n \n", file.len());
        file += &format!("{n} 0 obj{object}endobj\n");
    }
    let table = file.len();
    file += &format!(
        "xref\n0 6\n0000000000 65535 f \n{places}trailer<</Size 6/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n"
    );
    file.into_bytes()
}

/// An invitation to a meeting in five days, with a second file.
fn invited() -> Vec<u8> {
    let now = jiff::Timestamp::now();
    let stamp = now.strftime("%Y%m%dT%H%M%SZ");
    let day = (now + Duration::from_secs(5 * DAY * 60)).strftime("%Y%m%d");
    let programme = String::from_utf8_lossy(&page("The programme, first sketch")).into_owned();
    format!(
        "From: =?utf-8?Q?Marek_Dvo=C5=99=C3=A1k?= <marek@example.org>\r\nTo: Bea Moreau <bea@example.org>\r\n\
         Subject: Sketch of the programme\r\nMessage-ID: <sketch@merle.example>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=part\r\n\r\n\
         --part\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
         An hour is enough if everyone reads the sketch first.\r\n\
         --part\r\nContent-Type: text/calendar; charset=utf-8; method=REQUEST\r\n\r\n\
         BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:sketch@merle.example\r\n\
         DTSTAMP:{stamp}\r\nSEQUENCE:0\r\nDTSTART:{day}T140000Z\r\nDTEND:{day}T150000Z\r\n\
         SUMMARY:The programme\r\nLOCATION:Studio 2\r\nORGANIZER;CN=Marek:mailto:marek@example.org\r\n\
         ATTENDEE;RSVP=TRUE:mailto:bea@example.org\r\nATTENDEE;RSVP=TRUE:mailto:nora@example.org\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n\
         --part\r\nContent-Type: application/pdf\r\n\
         Content-Disposition: attachment; filename=\"Programme.pdf\"\r\n\r\n{programme}\r\n--part--\r\n"
    )
    .into_bytes()
}

/// A newsletter: tables, a fixed width, images on the sender's server and an address to leave it by.
fn posters() -> Vec<u8> {
    let letter = html_letter(
        "Atelier Vasseur <studio@vasseur.example>",
        "Two proofs of the winter poster",
        "<table width=\"600\" cellpadding=\"0\" cellspacing=\"0\"><tr><td colspan=\"2\" style=\"padding:0 0 16px\">\
         <p style=\"font-size:18px;line-height:28px;margin:0\">Hello Bea, both proofs are ready. The left one is \
         printed on the grey stock you liked, the right one on white.</p></td></tr><tr>\
         <td width=\"300\"><img src=\"https://vasseur.example/proof-a.jpg\" alt=\"Proof A, grey stock\" \
         width=\"292\" height=\"400\"></td>\
         <td width=\"300\"><img src=\"https://vasseur.example/proof-b.jpg\" alt=\"Proof B, white stock\" \
         width=\"292\" height=\"400\"></td></tr><tr><td colspan=\"2\" style=\"padding:16px 0 0\">\
         <p style=\"font-size:18px;line-height:28px;margin:0\">Tell us by Thursday and it goes to press on Friday. \
         <a href=\"https://vasseur.example/proofs\">See them at full size</a></p>\
         <p style=\"font-size:14px;color:#6b6b6b\">Atelier Vasseur, 12 quai de la Pêcherie, Lyon</p>\
         </td></tr></table>",
    );
    [b"List-Unsubscribe: <mailto:leave@vasseur.example>\r\n", &*letter].concat()
}

fn junk() -> Letter {
    let raw = html_letter(
        "Parcel Desk <desk@parcels.example>",
        "Your parcel is waiting for a fee",
        "<p>Pay 1.99 to have it delivered today.</p>\
         <img src=\"https://parcels.example/opened.png?to=bea\" alt=\"\" width=\"400\" height=\"120\">",
    );
    Letter {
        raw,
        minutes: 5 * HOUR,
        flags: unread(),
    }
}

fn html_letter(from: &str, subject: &str, html: &str) -> Vec<u8> {
    let name: String = subject.chars().filter(char::is_ascii_alphanumeric).collect();
    format!(
        "From: {from}\r\nTo: Bea Moreau <bea@example.org>\r\nSubject: {subject}\r\nMessage-ID: <{name}@merle.example>\r\n\
         MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n\
         <html><body>{html}</body></html>\r\n"
    )
    .into_bytes()
}

/// A conversation of two, neither of them sent.
fn unfinished() -> Vec<Letter> {
    let written = |minutes, subject, text, references| Letter {
        raw: build_message(&Draft {
            references,
            ..draft(BEA, CAROL, subject, text)
        }),
        minutes,
        flags: Flags {
            draft: true,
            ..read()
        },
    };
    let first = written(
        7 * HOUR,
        "The list of furniture",
        "Hello Carol,\n\nCould you send me the inventory",
        Vec::new(),
    );
    let its = mail_mime::parse(&first.raw).envelope.message_id;
    let second = written(
        6 * HOUR,
        "Questions about the lease",
        "Hello Carol,\n\nTwo things before I sign:",
        its.into_iter().collect(),
    );
    vec![first, second]
}
