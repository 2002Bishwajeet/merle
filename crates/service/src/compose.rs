//! What a message being written may do, the same in every app: how an answer starts, whether it goes out
//! protected, and what stops or questions sending it. What it has to say comes as types, which `Display` puts in
//! English and the desktop in the language in use.

use std::fmt;

use engine::{AccountId, Answer, Identities, LocalDraft, MessageId, is_valid_email, mentions_attachment};
use mail_mime::Uneditable;
use mail_pgp::Unusable;

use crate::openpgp::{KeyStatus, Readable};

/// What to ask before sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    NoSubject,
    ForgottenAttachment,
}

/// Why a draft can't be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unsendable {
    #[error("Add a recipient to send the message.")]
    NoRecipient,
    #[error("\u{201c}{0}\u{201d} isn't an email address. Correct it to send the message.")]
    NotAnAddress(String),
}

/// The questions to ask before sending `draft`, in order, or why it can't be sent.
pub fn before_sending(draft: &LocalDraft) -> Result<Vec<Check>, Unsendable> {
    let recipients = draft.recipients();
    if recipients.is_empty() {
        return Err(Unsendable::NoRecipient);
    }
    if let Some(wrong) = recipients.iter().find(|address| !is_valid_email(&address.email)) {
        return Err(Unsendable::NotAnAddress(wrong.email.clone()));
    }
    let mut checks = Vec::new();
    if draft.subject.trim().is_empty() {
        checks.push(Check::NoSubject);
    }
    if draft.attachments.is_empty()
        && (mentions_attachment(&draft.subject) || mentions_attachment(draft.text.as_str()))
    {
        checks.push(Check::ForgottenAttachment);
    }
    Ok(checks)
}

/// The address a link typed as `typed` goes to: one without a scheme is a web page, or a mailbox. `None` for what no
/// mail app would open.
pub fn link_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let lower = typed.to_ascii_lowercase();
    if ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme) && lower.len() > scheme.len())
    {
        return Some(typed.to_owned());
    }
    if is_valid_email(typed) {
        return Some(format!("mailto:{typed}"));
    }
    let host = typed.split(['/', '?', '#']).next()?;
    (host.contains('.') && !typed.contains("://")).then(|| format!("https://{typed}"))
}

/// Whether `draft` goes out encrypted and signed unless the user says otherwise: when the
/// auto-encrypt setting is on, every recipient and the sender have a key, and none is in Bcc.
pub fn protected_by_default(keys: &KeyStatus, draft: &LocalDraft, auto_encrypt: bool) -> bool {
    auto_encrypt
        && keys.encrypts
        && !draft.recipients().is_empty()
        && draft.bcc.is_empty()
        && keys.missing.is_empty()
}

/// Whether Encrypt can be turned on: the sender has a key, and with S/MIME, which encrypts to
/// certificates only, every recipient has a certificate.
pub fn encrypt_offered(keys: &KeyStatus) -> bool {
    (keys.own || keys.encrypts) && !(keys.smime && !keys.missing.is_empty())
}

/// Why some of the recipients can't be encrypted to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyLack {
    /// No key at all, or with `smime` no certificate, for these addresses.
    Missing { addresses: Vec<String>, smime: bool },
    /// The key found for these addresses isn't accepted yet.
    Unaccepted(Vec<String>),
    /// The key kept for the address can't be encrypted to now.
    Unusable(String, Unusable),
}

impl fmt::Display for KeyLack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { addresses, smime } => {
                write!(f, "No {} for {}.", key_word(*smime), addresses.join(", "))
            }
            Self::Unaccepted(addresses) => {
                write!(f, "The key found for {} isn't in use yet.", addresses.join(", "))
            }
            Self::Unusable(address, why) => write!(f, "The key for {address} {why}."),
        }
    }
}

fn key_word(smime: bool) -> &'static str {
    if smime { "certificate" } else { "key" }
}

fn sentences(lacking: &[KeyLack]) -> String {
    let sentences: Vec<_> = lacking.iter().map(KeyLack::to_string).collect();
    sentences.join(" ")
}

/// Which recipients' keys are missing, and why, as far as that is known.
pub fn lacking(keys: &KeyStatus) -> Vec<KeyLack> {
    let without_keys: Vec<String> = keys
        .missing
        .iter()
        .filter(|email| {
            !keys.unaccepted.contains(email) && !keys.unusable.iter().any(|(unusable, _)| unusable == *email)
        })
        .cloned()
        .collect();
    let mut lacking = Vec::new();
    if !without_keys.is_empty() {
        lacking.push(KeyLack::Missing {
            addresses: without_keys,
            smime: keys.smime,
        });
    }
    if !keys.unaccepted.is_empty() {
        lacking.push(KeyLack::Unaccepted(keys.unaccepted.clone()));
    }
    lacking.extend(
        keys.unusable
            .iter()
            .map(|(email, why)| KeyLack::Unusable(email.clone(), *why)),
    );
    lacking
}

/// What to do about recipients who can't be encrypted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFix {
    AskForSignedMail,
    ImportNew,
    Import,
    Check,
}

impl fmt::Display for KeyFix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AskForSignedMail => "Ask them to send you signed mail, or turn off Encrypt.",
            Self::ImportNew => "Import a new one in Settings or turn off Encrypt.",
            Self::Import => "Import it in Settings or turn off Encrypt.",
            Self::Check => "Check it in Settings or turn off Encrypt.",
        })
    }
}

/// One line about encryption or signing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// The sender's key has expired or was revoked, with Encrypt and Sign as they are.
    Lapsed {
        address: String,
        encrypt: bool,
        sign: bool,
    },
    NoKeyOfYours(String),
    CannotEncrypt(String),
    CannotSign(String),
    Bcc,
    /// Encrypt is on and these recipients can't be encrypted to.
    Lacking(Vec<KeyLack>, KeyFix),
    /// Mail from these addresses offered a new key.
    NewKeyOffered(Vec<String>),
    /// Encrypt is off, only because there is no key, or with `smime` no certificate, for these.
    WontEncryptWithout {
        addresses: Vec<String>,
        smime: bool,
    },
    /// Encrypt is off, and the keys that would be needed aren't in use or can't be.
    WontEncrypt(Vec<KeyLack>),
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lapsed {
                address,
                encrypt,
                sign,
            } => {
                write!(
                    f,
                    "No key that can be used now for {address}: it has expired or was revoked. "
                )?;
                let toggles = match (encrypt, sign) {
                    (true, true) => "Encrypt and Sign",
                    (true, false) => "Encrypt",
                    (false, true) => "Sign",
                    (false, false) => {
                        return f.write_str(
                            "This message won't be encrypted or signed. Make or import a key in Settings.",
                        );
                    }
                };
                write!(
                    f,
                    "This message can't be encrypted or signed. Make or import a key in Settings, or turn off {toggles}."
                )
            }
            Self::NoKeyOfYours(address) => write!(
                f,
                "No key of yours for {address}. Generate or import one in Settings, or turn off Encrypt."
            ),
            Self::CannotEncrypt(address) => write!(
                f,
                "Your key for {address} can't encrypt. Import one that can in Settings, or turn off Encrypt."
            ),
            Self::CannotSign(address) => write!(
                f,
                "No key of yours can sign for {address}. Generate or import one in Settings, or turn off Sign."
            ),
            Self::Bcc => {
                f.write_str("Bcc recipients can't read encrypted mail. Move them to Cc or turn off Encrypt.")
            }
            Self::Lacking(lacking, fix) => write!(f, "{} {fix}", sentences(lacking)),
            Self::NewKeyOffered(addresses) => write!(
                f,
                "Mail from {} offered a new key. Review it in Settings.",
                addresses.join(", ")
            ),
            Self::WontEncryptWithout { addresses, smime } => write!(
                f,
                "Won't be encrypted: there's no {} for {}.",
                key_word(*smime),
                addresses.join(", ")
            ),
            Self::WontEncrypt(lacking) => write!(f, "Won't be encrypted. {}", sentences(lacking)),
        }
    }
}

/// The lines over the bottom bar, each with whether it stops the draft being sent.
pub struct Notes {
    pub lines: Vec<(Note, bool)>,
    /// The line the Sign button stands beside.
    pub about_sign: Option<usize>,
}

/// The lines about encryption and signing.
pub fn key_notes(draft: &LocalDraft, keys: &KeyStatus) -> Notes {
    let own = || draft.from.email.clone();
    let mut notes = Vec::new();
    let mut about_sign = None;
    if keys.lapsed {
        about_sign = draft.sign.then_some(notes.len());
        let note = Note::Lapsed {
            address: own(),
            encrypt: draft.encrypt,
            sign: draft.sign,
        };
        notes.push((note, draft.encrypt || draft.sign));
    } else {
        if draft.encrypt && !keys.own && !keys.encrypts {
            notes.push((Note::NoKeyOfYours(own()), true));
        } else if draft.encrypt && !keys.encrypts {
            notes.push((Note::CannotEncrypt(own()), true));
        }
        if draft.sign && !keys.own {
            about_sign = Some(notes.len());
            notes.push((Note::CannotSign(own()), true));
        }
    }
    if draft.encrypt && !draft.bcc.is_empty() {
        notes.push((Note::Bcc, true));
    }
    if draft.encrypt && !keys.missing.is_empty() {
        let fix = if keys.smime {
            KeyFix::AskForSignedMail
        } else if !keys.unusable.is_empty() {
            KeyFix::ImportNew
        } else if keys.unaccepted.is_empty() {
            KeyFix::Import
        } else {
            KeyFix::Check
        };
        notes.push((Note::Lacking(lacking(keys), fix), true));
    }
    if !keys.pending.is_empty() {
        notes.push((Note::NewKeyOffered(keys.pending.clone()), false));
    }
    let some_have_keys = keys.missing.len() < draft.recipients().len();
    let had_a_key = keys.missing.iter().any(|email| keys.pending.contains(email));
    if !draft.encrypt && keys.encrypts && !keys.missing.is_empty() && (some_have_keys || had_a_key) {
        let note = if keys.unaccepted.is_empty() && keys.unusable.is_empty() {
            Note::WontEncryptWithout {
                addresses: keys.missing.clone(),
                smime: keys.smime,
            }
        } else {
            Note::WontEncrypt(lacking(keys))
        };
        notes.push((note, false));
    }
    Notes {
        lines: notes,
        about_sign,
    }
}

/// A draft from what the mime crate prepared: a new message, or a reply or forward with its
/// headers and quote.
pub fn local_draft(
    id: u64,
    account: AccountId,
    answers: Option<(MessageId, Answer)>,
    draft: mail_mime::Draft,
) -> LocalDraft {
    LocalDraft {
        answers,
        to: draft.to,
        cc: draft.cc,
        subject: draft.subject,
        text: draft.text,
        plain: !draft.rich,
        quoted: draft.quoted,
        quoted_html: draft.quoted_html,
        written_html: draft.written_html,
        inline: draft.inline,
        in_reply_to: draft.in_reply_to,
        references: draft.references,
        ..LocalDraft::new(id, account, draft.from)
    }
}

/// The draft with `id` that answers `original`, message `message` of `account`, that way. The answer to an
/// encrypted message starts encrypted and signed, since it quotes what was protected.
pub fn answer(
    id: u64,
    account: AccountId,
    (message, answer): (MessageId, Answer),
    original: &Readable,
    identities: &Identities,
    rich: bool,
) -> LocalDraft {
    let (raw, parsed) = (&original.raw, &original.message);
    let draft = match answer {
        Answer::Reply => mail_mime::Draft::reply(parsed, identities, false),
        Answer::ReplyAll => mail_mime::Draft::reply(parsed, identities, true),
        Answer::Forward => mail_mime::Draft::forward(parsed, &identities.for_reply(&parsed.envelope)),
    };
    let mut draft = mail_mime::Draft { rich, ..draft };
    if rich {
        draft = draft.with_quoted_images(parsed, raw);
    }
    LocalDraft {
        encrypt: original.trust.encrypted,
        sign: original.trust.encrypted,
        ..local_draft(id, account, Some((message, answer)), draft)
    }
}

/// The draft a saved message in Drafts opens as. Decrypting PGP/MIME hands back the inner entity,
/// so only the read's trust says the saved copy was encrypted.
pub fn editable(saved: &Readable, identities: &Identities) -> Result<mail_mime::Draft, Uneditable> {
    if saved.trust.encrypted {
        return Err(Uneditable::Encrypted);
    }
    mail_mime::Draft::edit(&saved.message, identities)
}

#[cfg(test)]
mod tests {
    use engine::{Address, AttachedFile};

    use super::*;
    use crate::trust::Trust;

    fn draft() -> LocalDraft {
        let ada = Address {
            name: None,
            email: "ada@example.org".into(),
        };
        LocalDraft {
            to: vec![Address {
                name: Some("Grace".into()),
                email: "grace@example.org".into(),
            }],
            subject: "Slides".into(),
            text: "Here they are.".into(),
            plain: true,
            ..LocalDraft::new(1, AccountId(1), ada)
        }
    }

    fn worded(draft: &LocalDraft, keys: &KeyStatus) -> Vec<(String, bool)> {
        let lines = key_notes(draft, keys).lines.into_iter();
        lines.map(|(note, blocks)| (note.to_string(), blocks)).collect()
    }

    fn keys(own: bool, missing: &[&str]) -> KeyStatus {
        KeyStatus {
            own,
            encrypts: own,
            missing: missing.iter().map(|email| (*email).to_owned()).collect(),
            ..KeyStatus::default()
        }
    }

    fn unaccepted(missing: &[&str], unaccepted: &[&str]) -> KeyStatus {
        KeyStatus {
            unaccepted: unaccepted.iter().map(|email| (*email).to_owned()).collect(),
            ..keys(true, missing)
        }
    }

    #[test]
    fn recipient_notes_show_at_once_on_a_draft_to_be_encrypted() {
        let encrypted = LocalDraft {
            encrypt: true,
            ..grace_alan_and_barbara()
        };
        let status = KeyStatus {
            pending: vec!["alan@example.org".into()],
            ..keys(true, &["barbara@example.org"])
        };
        assert_eq!(
            worded(&encrypted, &status),
            vec![
                (
                    "No key for barbara@example.org. Import it in Settings or turn off Encrypt.".into(),
                    true
                ),
                (
                    "Mail from alan@example.org offered a new key. Review it in Settings.".into(),
                    false
                ),
            ]
        );
    }

    #[test]
    fn recipient_notes_show_at_once_pending_missing_and_unencrypted() {
        let status = KeyStatus {
            pending: vec!["alan@example.org".into()],
            ..keys(true, &["barbara@example.org"])
        };
        assert_eq!(
            worded(&grace_alan_and_barbara(), &status),
            vec![
                (
                    "Mail from alan@example.org offered a new key. Review it in Settings.".into(),
                    false
                ),
                (
                    "Won't be encrypted: there's no key for barbara@example.org.".into(),
                    false
                ),
            ]
        );
    }

    #[test]
    fn the_only_recipient_with_an_expired_key_and_a_new_one_waiting_is_not_written_to_in_plain_text_unsaid() {
        let grace = || vec!["grace@example.org".to_owned()];
        let status = KeyStatus {
            pending: grace(),
            unusable: vec![(grace().remove(0), Unusable::Expired)],
            ..keys(true, &["grace@example.org"])
        };
        assert_eq!(
            worded(&draft(), &status),
            vec![
                (
                    "Mail from grace@example.org offered a new key. Review it in Settings.".into(),
                    false
                ),
                (
                    "Won't be encrypted. The key for grace@example.org has expired.".into(),
                    false
                ),
            ]
        );
    }

    /// Every note `key_notes` gives, joined by newlines, and whether any blocks sending.
    fn key_note(draft: &LocalDraft, keys: &KeyStatus) -> Option<(String, bool)> {
        let notes = worded(draft, keys);
        let blocks = notes.iter().any(|(_, blocks)| *blocks);
        let text = notes
            .into_iter()
            .map(|(note, _)| note)
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then_some((text, blocks))
    }

    fn grace_alan_and_barbara() -> LocalDraft {
        let mut draft = grace_and_alan();
        draft.cc.push(Address {
            name: None,
            email: "barbara@example.org".into(),
        });
        draft
    }

    #[test]
    fn a_note_says_what_keeps_a_draft_from_being_encrypted_and_blocks_sending_only_when_asked_to() {
        const ALAN: &str = "alan@example.org";
        let encrypted = |draft: LocalDraft| LocalDraft {
            encrypt: true,
            ..draft
        };
        let pending = KeyStatus {
            pending: vec![ALAN.into()],
            ..keys(true, &[])
        };
        let smime = KeyStatus {
            smime: true,
            ..keys(true, &[ALAN])
        };
        let not_signing = KeyStatus {
            encrypts: true,
            ..keys(false, &[])
        };
        for (draft, status, note) in [
            (
                encrypted(grace_and_alan()),
                unaccepted(&[ALAN], &[ALAN]),
                Some((
                    "The key found for alan@example.org isn't in use yet. Check it in Settings or turn off \
                     Encrypt.",
                    true,
                )),
            ),
            (
                grace_and_alan(),
                unaccepted(&[ALAN], &[ALAN]),
                Some((
                    "Won't be encrypted. The key found for alan@example.org isn't in use yet.",
                    false,
                )),
            ),
            (
                encrypted(grace_alan_and_barbara()),
                expired(&[ALAN]),
                Some((
                    "The key for alan@example.org has expired. Import a new one in Settings or turn off Encrypt.",
                    true,
                )),
            ),
            (
                encrypted(grace_alan_and_barbara()),
                expired(&[ALAN, "barbara@example.org"]),
                Some((
                    "No key for barbara@example.org. The key for alan@example.org has expired. \
                     Import a new one in Settings or turn off Encrypt.",
                    true,
                )),
            ),
            (
                grace_and_alan(),
                expired(&[ALAN]),
                Some((
                    "Won't be encrypted. The key for alan@example.org has expired.",
                    false,
                )),
            ),
            (
                encrypted(grace_and_alan()),
                pending,
                Some((
                    "Mail from alan@example.org offered a new key. Review it in Settings.",
                    false,
                )),
            ),
            (
                encrypted(grace_and_alan()),
                keys(true, &[ALAN]),
                Some((
                    "No key for alan@example.org. Import it in Settings or turn off Encrypt.",
                    true,
                )),
            ),
            (
                grace_and_alan(),
                keys(true, &[ALAN]),
                Some(("Won't be encrypted: there's no key for alan@example.org.", false)),
            ),
            (
                encrypted(grace_and_alan()),
                smime,
                Some((
                    "No certificate for alan@example.org. Ask them to send you signed mail, or turn off \
                     Encrypt.",
                    true,
                )),
            ),
            (
                encrypted(draft()),
                keys(false, &[]),
                Some((
                    "No key of yours for ada@example.org. Generate or import one in Settings, or turn off \
                     Encrypt.",
                    true,
                )),
            ),
            (
                encrypted(draft()),
                signing_only(),
                Some((
                    "Your key for ada@example.org can't encrypt. Import one that can in Settings, or turn off \
                     Encrypt.",
                    true,
                )),
            ),
            (encrypted(draft()), not_signing, None),
            (draft(), keys(true, &["grace@example.org"]), None),
            (grace_and_alan(), keys(false, &[ALAN]), None),
        ] {
            let note = note.map(|(text, blocks)| (text.to_owned(), blocks));
            assert_eq!(
                key_note(&draft, &status),
                note,
                "encrypt {}, {status:?}",
                draft.encrypt
            );
        }
        let bcc = key_note(&encrypted(grace_bcc_alan()), &keys(true, &[]));
        assert!(matches!(bcc, Some((_, true))), "{bcc:?}");
    }

    fn expired(missing: &[&str]) -> KeyStatus {
        KeyStatus {
            unusable: vec![("alan@example.org".into(), Unusable::Expired)],
            ..keys(true, missing)
        }
    }

    #[test]
    fn encrypt_is_offered_to_a_key_that_encrypts_and_with_smime_only_to_recipients_with_certificates() {
        let smime = |missing: &[&str]| KeyStatus {
            smime: true,
            ..keys(true, missing)
        };
        assert_eq!(
            (
                encrypt_offered(&smime(&[])),
                encrypt_offered(&smime(&["bob@example.org"])),
                encrypt_offered(&keys(true, &["bob@example.org"])),
                encrypt_offered(&KeyStatus {
                    encrypts: true,
                    ..keys(false, &[])
                })
            ),
            (true, false, true, true)
        );
    }

    fn signing_only() -> KeyStatus {
        KeyStatus {
            encrypts: false,
            ..keys(true, &[])
        }
    }

    fn grace_and_alan() -> LocalDraft {
        LocalDraft {
            cc: vec![Address {
                name: None,
                email: "alan@example.org".into(),
            }],
            ..draft()
        }
    }

    fn grace_bcc_alan() -> LocalDraft {
        LocalDraft {
            bcc: grace_and_alan().cc,
            ..draft()
        }
    }

    #[test]
    fn a_draft_is_protected_by_default_only_with_every_key_and_the_setting() {
        assert_eq!(
            [
                protected_by_default(&keys(true, &[]), &grace_and_alan(), true),
                protected_by_default(&keys(true, &["alan@example.org"]), &grace_and_alan(), true),
                protected_by_default(&expired(&["alan@example.org"]), &grace_and_alan(), true),
                protected_by_default(&keys(false, &[]), &grace_and_alan(), true),
                protected_by_default(
                    &keys(true, &[]),
                    &LocalDraft {
                        to: Vec::new(),
                        ..draft()
                    },
                    true
                ),
                protected_by_default(&keys(true, &[]), &grace_and_alan(), false),
                protected_by_default(&keys(true, &[]), &grace_bcc_alan(), true),
                protected_by_default(&signing_only(), &grace_and_alan(), true),
            ],
            [true, false, false, false, false, false, false, false]
        );
    }

    #[test]
    fn a_draft_from_a_lapsed_key_has_one_note() {
        let lapsed = KeyStatus {
            lapsed: true,
            ..keys(false, &[])
        };
        let notes = [(false, false), (true, false), (false, true), (true, true)].map(|(encrypt, sign)| {
            let draft = LocalDraft {
                encrypt,
                sign,
                ..draft()
            };
            worded(&draft, &lapsed)
        });
        let note = |text: &str, blocks| {
            vec![(
                format!(
                    "No key that can be used now for ada@example.org: it has expired or was revoked. {text}"
                ),
                blocks,
            )]
        };
        let off = |toggles: &str| {
            note(
                &format!(
                    "This message can't be encrypted or signed. Make or import a key in Settings, or turn off {toggles}."
                ),
                true,
            )
        };
        assert_eq!(
            notes,
            [
                note(
                    "This message won't be encrypted or signed. Make or import a key in Settings.",
                    false
                ),
                off("Encrypt"),
                off("Sign"),
                off("Encrypt and Sign"),
            ]
        );
    }

    /// Gives ada a key that expired long ago, and sets auto-encrypt.

    #[test]
    fn a_link_typed_without_a_scheme_is_a_web_page_or_a_mailbox() {
        for (typed, address) in [
            (" https://example.org/a ", Some("https://example.org/a")),
            ("HTTP://example.org", Some("HTTP://example.org")),
            ("example.org/a?b", Some("https://example.org/a?b")),
            ("ada@example.org", Some("mailto:ada@example.org")),
            ("mailto:ada@example.org", Some("mailto:ada@example.org")),
            ("javascript:alert(1)", None),
            ("file:///etc/hosts.txt", None),
            ("https://", None),
            ("two words.org", None),
            ("exam\u{7}ple.org", None),
            ("word", None),
            ("word/a.b", None),
            ("", None),
        ] {
            assert_eq!(link_address(typed).as_deref(), address, "{typed}");
        }
    }

    #[test]
    fn a_complete_draft_is_sent_without_asking() {
        assert_eq!(before_sending(&draft()), Ok(Vec::new()));
    }

    #[test]
    fn a_draft_without_recipients_or_with_a_wrong_address_is_not_sent() {
        let nobody = LocalDraft {
            to: Vec::new(),
            ..draft()
        };
        let wrong = LocalDraft {
            bcc: vec![Address {
                name: None,
                email: "grace at example.org".into(),
            }],
            ..draft()
        };
        assert_eq!(
            [&nobody, &wrong].map(|draft| before_sending(draft).map_err(|why| why.to_string())),
            [
                Err("Add a recipient to send the message.".into()),
                Err("\u{201c}grace at example.org\u{201d} isn't an email address. Correct it to send the message.".into())
            ]
        );
    }

    #[test]
    fn an_empty_subject_and_a_mentioned_but_missing_attachment_are_asked_about_in_order() {
        let forgetful = LocalDraft {
            subject: " ".into(),
            text: "The slides are attached.".into(),
            ..draft()
        };
        let attached = LocalDraft {
            attachments: vec![AttachedFile {
                path: "/tmp/slides.pdf".into(),
                name: "slides.pdf".into(),
                size: 1,
                kept: None,
            }],
            ..forgetful.clone()
        };
        assert_eq!(
            [before_sending(&forgetful), before_sending(&attached)],
            [
                Ok(vec![Check::NoSubject, Check::ForgottenAttachment]),
                Ok(vec![Check::NoSubject])
            ]
        );
    }

    #[test]
    fn an_answer_starts_protected_only_when_the_original_was_encrypted() {
        let identities = Identities::new(engine::Identity {
            name: None,
            email: "ada@example.org".into(),
            reply_to: None,
            signature: String::new(),
        });
        let raw = b"From: grace@example.org\r\nTo: ada@example.org, alan@example.org\r\nSubject: Slides\r\n\r\nHi\r\n";
        let answered = |how, encrypted| {
            let original = Readable {
                signer: None,
                raw: raw.to_vec(),
                message: mail_mime::parse(raw),
                trust: Trust {
                    encrypted,
                    ..Trust::default()
                },
            };
            let answers = (MessageId(7), how);
            let draft = answer(3, AccountId(1), answers, &original, &identities, true);
            assert_eq!((draft.id, draft.answers), (3, Some(answers)));
            let to: Vec<&str> = draft.to.iter().map(|to| to.email.as_str()).collect();
            (draft.subject.clone(), to.join(", "), (draft.encrypt, draft.sign))
        };
        assert_eq!(
            [
                answered(Answer::Reply, false),
                answered(Answer::ReplyAll, true),
                answered(Answer::Forward, true),
            ],
            [
                ("Re: Slides".into(), "grace@example.org".into(), (false, false)),
                (
                    "Re: Slides".into(),
                    "grace@example.org, alan@example.org".into(),
                    (true, true)
                ),
                ("Fwd: Slides".into(), String::new(), (true, true)),
            ]
        );
    }
}
