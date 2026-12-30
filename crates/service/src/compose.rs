//! What a message being written may do, the same in every app: how an answer starts, whether it goes out
//! protected, and what stops or questions sending it.

use engine::{AccountId, Answer, Identities, LocalDraft, MessageId, is_valid_email, mentions_attachment};

use crate::openpgp::{KeyStatus, Readable};

/// What to ask before sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    NoSubject,
    ForgottenAttachment,
}

/// The questions to ask before sending `draft`, in order, or why it can't be sent.
pub fn before_sending(draft: &LocalDraft) -> Result<Vec<Check>, String> {
    let recipients = draft.recipients();
    if recipients.is_empty() {
        return Err("Add a recipient to send the message.".into());
    }
    if let Some(wrong) = recipients.iter().find(|address| !is_valid_email(&address.email)) {
        return Err(format!(
            "\u{201c}{}\u{201d} isn't an email address. Correct it to send the message.",
            wrong.email
        ));
    }
    let mut checks = Vec::new();
    if draft.subject.trim().is_empty() {
        checks.push(Check::NoSubject);
    }
    if draft.attachments.is_empty()
        && (mentions_attachment(&draft.subject) || mentions_attachment(&draft.text))
    {
        checks.push(Check::ForgottenAttachment);
    }
    Ok(checks)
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

fn key_word(keys: &KeyStatus) -> &'static str {
    if keys.smime { "certificate" } else { "key" }
}

/// Which recipients' keys are missing, and why, as far as that is known.
pub fn lacking(keys: &KeyStatus) -> String {
    let without_keys: Vec<&str> = keys
        .missing
        .iter()
        .filter(|email| {
            !keys.unaccepted.contains(email) && !keys.unusable.iter().any(|(unusable, _)| unusable == *email)
        })
        .map(String::as_str)
        .collect();
    let mut lacking = Vec::new();
    if !without_keys.is_empty() {
        lacking.push(format!("No {} for {}.", key_word(keys), without_keys.join(", ")));
    }
    if !keys.unaccepted.is_empty() {
        lacking.push(format!(
            "The key found for {} isn't in use yet.",
            keys.unaccepted.join(", ")
        ));
    }
    lacking.extend(
        keys.unusable
            .iter()
            .map(|(email, why)| format!("The key for {email} {why}.")),
    );
    lacking.join(" ")
}

/// The lines over the bottom bar, each with whether it stops the draft being sent.
pub struct Notes {
    pub lines: Vec<(String, bool)>,
    /// The line the Sign button stands beside.
    pub about_sign: Option<usize>,
}

/// The lines about encryption and signing.
pub fn key_notes(draft: &LocalDraft, keys: &KeyStatus) -> Notes {
    let mut notes = Vec::new();
    let mut about_sign = None;
    if keys.lapsed {
        let lapsed = format!(
            "No key that can be used now for {}: it has expired or was revoked.",
            draft.from.email
        );
        let turn_off = match (draft.encrypt, draft.sign) {
            (true, true) => Some("Encrypt and Sign"),
            (true, false) => Some("Encrypt"),
            (false, true) => Some("Sign"),
            (false, false) => None,
        };
        about_sign = draft.sign.then_some(notes.len());
        notes.push(match turn_off {
            Some(toggles) => (
                format!(
                    "{lapsed} This message can't be encrypted or signed. Make or import a key in Settings, or turn off {toggles}."
                ),
                true,
            ),
            None => (
                format!("{lapsed} This message won't be encrypted or signed. Make or import a key in Settings."),
                false,
            ),
        });
    } else {
        if draft.encrypt && !keys.own && !keys.encrypts {
            notes.push((
                format!(
                    "No key of yours for {}. Generate or import one in Settings, or turn off Encrypt.",
                    draft.from.email
                ),
                true,
            ));
        } else if draft.encrypt && !keys.encrypts {
            notes.push((
                format!(
                    "Your key for {} can't encrypt. Import one that can in Settings, or turn off Encrypt.",
                    draft.from.email
                ),
                true,
            ));
        }
        if draft.sign && !keys.own {
            about_sign = Some(notes.len());
            notes.push((
                format!(
                    "No key of yours can sign for {}. Generate or import one in Settings, or turn off Sign.",
                    draft.from.email
                ),
                true,
            ));
        }
    }
    if draft.encrypt && !draft.bcc.is_empty() {
        notes.push((
            "Bcc recipients can't read encrypted mail. Move them to Cc or turn off Encrypt.".into(),
            true,
        ));
    }
    let lacking = lacking(keys);
    if draft.encrypt && !keys.missing.is_empty() {
        let fix = if keys.smime {
            "Ask them to send you signed mail, or turn off Encrypt."
        } else if !keys.unusable.is_empty() {
            "Import a new one in Settings or turn off Encrypt."
        } else if keys.unaccepted.is_empty() {
            "Import it in Settings or turn off Encrypt."
        } else {
            "Check it in Settings or turn off Encrypt."
        };
        notes.push((format!("{lacking} {fix}"), true));
    }
    if !keys.pending.is_empty() {
        notes.push((
            format!(
                "Mail from {} offered a new key. Nothing changes until you review it in Settings.",
                keys.pending.join(", ")
            ),
            false,
        ));
    }
    let some_have_keys = keys.missing.len() < draft.recipients().len();
    if !draft.encrypt && keys.encrypts && !keys.missing.is_empty() && some_have_keys {
        let note = if keys.unaccepted.is_empty() && keys.unusable.is_empty() {
            format!(
                "Won't be encrypted: there's no {} for {}.",
                key_word(keys),
                keys.missing.join(", ")
            )
        } else {
            format!("Won't be encrypted. {lacking}")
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
pub fn editable(saved: &Readable, identities: &Identities) -> Result<mail_mime::Draft, String> {
    if saved.trust.encrypted {
        return Err("An encrypted draft can't be edited here.".to_owned());
    }
    mail_mime::Draft::edit(&saved.message, identities)
}

#[cfg(test)]
mod tests {
    use engine::{Address, AttachedFile};
    use mail_pgp::Unusable;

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
            key_notes(&encrypted, &status).lines,
            vec![
                (
                    "No key for barbara@example.org. Import it in Settings or turn off Encrypt.".into(),
                    true
                ),
                (
                    "Mail from alan@example.org offered a new key. Nothing changes until you review it in Settings."
                        .into(),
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
            key_notes(&grace_alan_and_barbara(), &status).lines,
            vec![
                (
                    "Mail from alan@example.org offered a new key. Nothing changes until you review it in Settings."
                        .into(),
                    false
                ),
                (
                    "Won't be encrypted: there's no key for barbara@example.org.".into(),
                    false
                ),
            ]
        );
    }

    /// Every note `key_notes` gives, joined by newlines, and whether any blocks sending.
    fn key_note(draft: &LocalDraft, keys: &KeyStatus) -> Option<(String, bool)> {
        let notes = key_notes(draft, keys).lines;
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
                    "Mail from alan@example.org offered a new key. Nothing changes until you review it in \
                     Settings.",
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
            key_notes(&draft, &lapsed).lines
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
            [before_sending(&nobody), before_sending(&wrong)],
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
