//! How far a received message can be trusted, and the line that says it: the same words in every
//! client (docs/DESIGN.md, "Trust is visible").

use std::fmt;

use engine::KeyOrigin;
use engine::trust::{Authentication, Tier};
use mail_mime::ProtectedPart;

use crate::openpgp::origin_name;

/// The state of a message's OpenPGP signature.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Signature {
    #[default]
    None,
    /// Signed by the sender, named here, with the user's own key or one they verified.
    Verified(String),
    /// Signed by the sender, named here, with a key the user accepted without verifying it.
    Accepted(String),
    /// Signed by the sender, named here, with a key the user hasn't decided on, from where the
    /// second names: an Autocrypt header or a lookup online, which anyone could have answered.
    Undecided(String, KeyOrigin),
    /// Signed by the sender, named here, with a key the user rejected.
    Rejected(String),
    /// Signed, but no key is kept for the sender's address, named here, to check it with.
    UnknownKey(String),
    /// Signed with the key of this other address, not the sender's.
    OtherSigner(String),
    /// The signature does not match the message.
    Bad,
    /// Signed by the sender, named here, but it doesn't count, for the reason given: with an S/MIME
    /// certificate that isn't trusted, or an OpenPGP key that was revoked or had expired.
    Unverified(String, Doubt),
}

/// Why a signature that matches isn't trusted. An OpenPGP key is a certificate too (RFC 9580 §10.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    Expired,
    SelfSigned,
    /// No trusted authority issued the certificate.
    Untrusted,
    Revoked,
    Uncheckable,
}

/// In English, as [`Trust::summary`] says it.
impl fmt::Display for Doubt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Expired => "the certificate has expired",
            Self::SelfSigned => "the certificate is self-signed",
            Self::Untrusted => "no trusted authority issued the certificate",
            Self::Revoked => "the certificate was revoked",
            Self::Uncheckable => "the signature can't be checked",
        })
    }
}

/// Why an encrypted message couldn't be decrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undecryptable {
    NoKey,
    NoCertificate,
    TooLarge,
    /// It uses encryption Merle can't read.
    Unsupported,
    Damaged,
}

/// In English, as [`Trust::summary`] says it.
impl fmt::Display for Undecryptable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoKey => "none of your keys opens it",
            Self::NoCertificate => "none of your certificates opens it",
            Self::TooLarge => "it is too large",
            Self::Unsupported => "it uses encryption Merle can't read",
            Self::Damaged => "it is damaged",
        })
    }
}

/// Who a message is from, as far as it was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    pub address: String,
    /// The address is one of the user's own.
    pub own: bool,
    pub tier: Tier,
    pub found: Authentication,
}

/// What the reader shows about a message's sender and protection (docs/DESIGN.md, "Trust is visible").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    /// `None` when From names nobody.
    pub sender: Option<Sender>,
    pub encrypted: bool,
    /// Whether no copy of the message opens for a quantum computer, as far as is known. `None` when nothing was
    /// decrypted.
    pub quantum_safe: Option<bool>,
    pub signature: Signature,
    /// Why an encrypted message couldn't be decrypted.
    pub undecryptable: Option<Undecryptable>,
    /// None of the user's keys opens it, and there is somewhere to get another from.
    pub missing_key: bool,
    /// The message has attachments its protection doesn't cover, beside an inline PGP block.
    pub unprotected_attachments: bool,
    /// The signature covers the Subject, through protected headers (RFC 9788) that match it.
    pub subject_signed: bool,
    /// A signed or encrypted part inside a message that isn't protected as a whole.
    pub protected_part: Option<ProtectedPart>,
}

/// How a trust line reads at a glance: its glyph and colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// A signature that checks out with a key the user verified: an `ok` seal.
    Ok,
    /// Nothing to warn of, and nothing the user made sure of: an info glyph in `mute`.
    Plain,
    /// Protected, but something about it isn't checked: a warning glyph in `mute`.
    Unchecked,
    /// A signature that failed or was made with a rejected key, mail that can't be read, or a sender who
    /// isn't as the user knows them: in `error`.
    Failed,
}

/// A line under the sender: of mail whose sender was checked, or of encrypted or signed mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustLine {
    pub text: String,
    pub tone: Tone,
    /// The line offers Review key: the sender's key is kept but the user hasn't verified it.
    pub review_key: bool,
}

impl Trust {
    /// The line about the message's protection, or `None` for plain mail, which shows none: a line that is
    /// always there teaches people to ignore it.
    pub fn line(&self) -> Option<TrustLine> {
        let plain = !self.encrypted
            && self.signature == Signature::None
            && self.undecryptable.is_none()
            && self.protected_part.is_none();
        (!plain).then(|| TrustLine {
            text: self.summary(),
            tone: self.tone(),
            review_key: matches!(self.signature, Signature::Accepted(_) | Signature::Undecided(..)),
        })
    }

    /// The plain-language trust line, in English: "Encrypted · Signed by Alice".
    pub fn summary(&self) -> String {
        if let Some(reason) = &self.undecryptable {
            return format!("Encrypted · Can't decrypt: {reason}");
        }
        let signature = match &self.signature {
            Signature::None if self.encrypted => Some("Not signed".to_owned()),
            Signature::None => None,
            Signature::Verified(signer) => Some(format!("Signed by {signer}")),
            Signature::Accepted(signer) => Some(format!("Signed by {signer} · Key not verified")),
            Signature::Undecided(signer, origin) => Some(format!(
                "Signed by {signer} · Key not verified, offered by {}",
                origin_name(*origin)
            )),
            Signature::Rejected(signer) => Some(format!("Signed by {signer} with a key you rejected")),
            Signature::UnknownKey(address) => Some(format!("Signed · No key for {address} to check it")),
            Signature::OtherSigner(address) => Some(format!("Signed by {address}, not the sender")),
            Signature::Bad => Some("Signature failed: it doesn't match the message".to_owned()),
            Signature::Unverified(signer, reason) => {
                Some(format!("Signed by {signer} · Not verified: {reason}"))
            }
        };
        let subject = !self.subject_signed && !matches!(self.signature, Signature::None | Signature::Bad);
        let part = match self.protected_part {
            None => None,
            Some(ProtectedPart::Signed) => Some("Contains a signed part, not checked"),
            Some(ProtectedPart::Encrypted) => Some("Contains an encrypted part, not opened"),
        };
        let pieces: Vec<&str> = [
            self.encrypted.then_some("Encrypted"),
            signature.as_deref(),
            subject.then_some("Subject not signed"),
            self.unprotected_attachments
                .then_some("Attachments not protected"),
            part,
        ]
        .into_iter()
        .flatten()
        .collect();
        pieces.join(" · ")
    }

    fn tone(&self) -> Tone {
        match &self.signature {
            _ if self.undecryptable.is_some() => Tone::Failed,
            Signature::Bad | Signature::Rejected(_) => Tone::Failed,
            Signature::Verified(_)
                if self.protected_part.is_none() && !self.unprotected_attachments && self.subject_signed =>
            {
                Tone::Ok
            }
            _ => Tone::Unchecked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trust(encrypted: bool, signature: Signature) -> Trust {
        Trust {
            encrypted,
            signature,
            subject_signed: true,
            ..Trust::default()
        }
    }

    #[test]
    fn the_trust_line_says_what_is_protected_and_warns_about_what_is_not() {
        assert_eq!(Trust::default().line(), None, "plain mail has no line");
        let alice = || "Alice".into();
        let verified = |encrypted| trust(encrypted, Signature::Verified(alice()));
        let nested = |part| Trust {
            protected_part: Some(part),
            ..Trust::default()
        };
        let cases = [
            (verified(true), "Encrypted · Signed by Alice", Tone::Ok, false),
            (
                trust(true, Signature::None),
                "Encrypted · Not signed",
                Tone::Unchecked,
                false,
            ),
            (
                trust(true, Signature::Bad),
                "Encrypted · Signature failed: it doesn't match the message",
                Tone::Failed,
                false,
            ),
            (
                trust(false, Signature::Rejected(alice())),
                "Signed by Alice with a key you rejected",
                Tone::Failed,
                false,
            ),
            (
                trust(false, Signature::Accepted(alice())),
                "Signed by Alice · Key not verified",
                Tone::Unchecked,
                true,
            ),
            (
                trust(false, Signature::Undecided(alice(), KeyOrigin::Autocrypt)),
                "Signed by Alice · Key not verified, offered by Autocrypt",
                Tone::Unchecked,
                true,
            ),
            (
                trust(false, Signature::UnknownKey("bob@example.org".into())),
                "Signed · No key for bob@example.org to check it",
                Tone::Unchecked,
                false,
            ),
            (
                trust(false, Signature::OtherSigner("eve@example.org".into())),
                "Signed by eve@example.org, not the sender",
                Tone::Unchecked,
                false,
            ),
            (
                trust(true, Signature::Unverified("Carol".into(), Doubt::Expired)),
                "Encrypted · Signed by Carol · Not verified: the certificate has expired",
                Tone::Unchecked,
                false,
            ),
            (
                Trust {
                    encrypted: true,
                    undecryptable: Some(Undecryptable::NoKey),
                    ..Trust::default()
                },
                "Encrypted · Can't decrypt: none of your keys opens it",
                Tone::Failed,
                false,
            ),
            (
                Trust {
                    subject_signed: false,
                    ..verified(false)
                },
                "Signed by Alice · Subject not signed",
                Tone::Unchecked,
                false,
            ),
            (
                Trust {
                    unprotected_attachments: true,
                    ..verified(false)
                },
                "Signed by Alice · Attachments not protected",
                Tone::Unchecked,
                false,
            ),
            (
                nested(ProtectedPart::Signed),
                "Contains a signed part, not checked",
                Tone::Unchecked,
                false,
            ),
            (
                nested(ProtectedPart::Encrypted),
                "Contains an encrypted part, not opened",
                Tone::Unchecked,
                false,
            ),
        ];
        for (trust, text, tone, review_key) in cases {
            let line = trust.line().expect("a trust line");
            assert_eq!(
                (line.text.as_ref(), line.tone, line.review_key),
                (text, tone, review_key)
            );
        }
    }
}
