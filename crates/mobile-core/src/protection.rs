//! What the phone apps say about how an email is protected: the trust line of `mail_service`, and the
//! sheet behind it.

use std::time::SystemTime;

use engine::{Acceptance, Address};
use mail_mime::ProtectedPart;
use mail_pgp::PublicKey;
use mail_service::openpgp::origin_name;
use mail_service::trust::{Signature, Tone, Trust};
use mail_store::Store;

use crate::shown;

/// How a line reads at a glance: its glyph and colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TrustTone {
    /// Protected and checked.
    Good,
    /// Protected, but something about it isn't checked.
    Unchecked,
    /// Failed or rejected, or the email can't be read.
    Failed,
}

impl From<Tone> for TrustTone {
    fn from(tone: Tone) -> Self {
        match tone {
            Tone::Ok => Self::Good,
            Tone::Plain | Tone::Unchecked => Self::Unchecked,
            Tone::Failed => Self::Failed,
        }
    }
}

/// How one email is protected. Plain mail has none, and shows no line.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Protection {
    /// The line under the sender: "Encrypted · Signed by ines@example.org".
    pub line: String,
    pub tone: TrustTone,
    /// The line offers Review key: the sender's key is kept but not checked.
    pub review_key: bool,
    /// What the line means, one thing at a time.
    pub facts: Vec<Fact>,
    /// The key kept for the sender's address, when the signature is by it.
    pub key: Option<SenderKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FactKind {
    Encryption,
    Signature,
    /// Something the protection leaves out.
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Fact {
    pub kind: FactKind,
    pub tone: TrustTone,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KeyState {
    Checked,
    NotChecked,
    Rejected,
}

/// The key kept for a sender, to compare with them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SenderKey {
    pub name: String,
    pub email: String,
    /// The whole fingerprint, which [`MailStore::decide_key`](crate::MailStore::decide_key) takes back.
    pub fingerprint: String,
    /// The fingerprint in groups of four, to read out loud.
    pub groups: Vec<String>,
    pub state: KeyState,
    /// When it was checked, if it was and the date was kept.
    pub checked_at: Option<SystemTime>,
}

/// How `trust` reads for mail from `from`, or `None` for plain mail.
pub(crate) fn protection(
    trust: &Trust,
    smime: bool,
    from: Option<&Address>,
    store: &Store,
) -> Option<Protection> {
    let line = trust.line()?;
    let name = from.map_or_else(|| "the sender".to_owned(), shown);
    let theirs = matches!(
        trust.signature,
        Signature::Verified(_) | Signature::Accepted(_) | Signature::Undecided(..) | Signature::Rejected(_)
    );
    Some(Protection {
        line: line.text,
        tone: line.tone.into(),
        review_key: line.review_key,
        facts: facts(trust, smime, &name),
        key: from
            .filter(|_| theirs && !smime)
            .and_then(|from| sender_key(from, store)),
    })
}

fn facts(trust: &Trust, smime: bool, name: &str) -> Vec<Fact> {
    let signature = signature(trust, name);
    // What failed is read first.
    let failed = signature
        .as_ref()
        .is_some_and(|fact| fact.tone == TrustTone::Failed);
    let mut facts: Vec<Fact> = encryption(trust, smime).into_iter().chain(signature).collect();
    if failed {
        facts.reverse();
    }
    facts.extend(gaps(trust));
    facts
}

fn encryption(trust: &Trust, smime: bool) -> Option<Fact> {
    let fact = |tone, title: String, detail: String| Fact {
        kind: FactKind::Encryption,
        tone,
        title,
        detail,
    };
    if let Some(reason) = &trust.undecryptable {
        return Some(fact(
            TrustTone::Failed,
            "This email can't be decrypted".into(),
            format!("It is encrypted, but {reason}."),
        ));
    }
    let to = if smime { "certificate" } else { "key" };
    trust.encrypted.then(|| {
        fact(
            TrustTone::Good,
            format!("Encrypted to your {to}"),
            format!(
                "Mail servers can't read the text. They can see who wrote to whom, and when. {}",
                match trust.quantum_safe {
                    Some(true) => "It is also protected against future quantum computers.",
                    _ => "It isn't protected against future quantum computers.",
                }
            ),
        )
    })
}

fn signature(trust: &Trust, name: &str) -> Option<Fact> {
    use TrustTone::{Failed, Good, Unchecked};
    let unchanged = match trust.subject_signed {
        true => "Nothing has changed since it was signed, subject included.",
        false => "The text hasn't changed since it was signed. The subject isn't covered, so it may have.",
    };
    let not_checked = format!(
        "{unchanged} You haven't checked that the key is {name}'s, so someone else may have signed it."
    );
    let (tone, title, detail) = match &trust.signature {
        Signature::None if trust.encrypted && trust.undecryptable.is_none() => (
            Unchecked,
            "Not signed".to_owned(),
            format!("Nothing shows that {name} wrote it. Anyone can encrypt an email to you."),
        ),
        Signature::None => return None,
        Signature::Verified(signer) => {
            let tone = if trust.subject_signed { Good } else { Unchecked };
            (tone, format!("Signed by {signer}"), unchanged.to_owned())
        }
        Signature::Accepted(signer) => (Unchecked, format!("Signed by {signer}"), not_checked),
        Signature::Undecided(signer, origin) => (
            Unchecked,
            format!("Signed by {signer}"),
            format!("{not_checked} The key came from {}.", origin_name(*origin)),
        ),
        Signature::Rejected(signer) => (
            Failed,
            "Signed with a key you rejected".to_owned(),
            format!(
                "You said this key isn't {signer}'s. Ask {name} on the phone or in person before you act on it."
            ),
        ),
        Signature::UnknownKey(address) => (
            Unchecked,
            "Signed, but not checked".to_owned(),
            format!("Merle has no key for {address} to check the signature with."),
        ),
        Signature::OtherSigner(address) => (
            Unchecked,
            "Signed by someone else".to_owned(),
            format!("The signature is by {address}, not by the address it was sent from."),
        ),
        Signature::Bad => (
            Failed,
            "The signature failed".to_owned(),
            format!(
                "It doesn't match the message, so the text may not be what {name} wrote. Ask {name} on the phone \
                 or in person before you act on it."
            ),
        ),
        Signature::Unverified(signer, reason) => (
            Unchecked,
            format!("Signed by {signer}, not verified"),
            format!("Merle can't be sure who signed it: {reason}."),
        ),
    };
    Some(Fact {
        kind: FactKind::Signature,
        tone,
        title,
        detail,
    })
}

fn gaps(trust: &Trust) -> impl Iterator<Item = Fact> {
    let files = trust.unprotected_attachments.then_some((
        "Attachments aren't protected",
        "They travelled beside the protected text, so someone could have read or changed them.",
    ));
    let part = trust.protected_part.map(|part| match part {
        ProtectedPart::Signed => (
            "Only a part is signed",
            "Merle doesn't check a signed part inside an email that isn't signed as a whole.",
        ),
        ProtectedPart::Encrypted => (
            "Only a part is encrypted",
            "Merle doesn't open an encrypted part inside an email that isn't encrypted as a whole.",
        ),
    });
    files.into_iter().chain(part).map(|(title, detail)| Fact {
        kind: FactKind::Gap,
        tone: TrustTone::Unchecked,
        title: title.to_owned(),
        detail: detail.to_owned(),
    })
}

/// `fingerprint` in fours, as people compare it.
pub(crate) fn groups(fingerprint: &str) -> Vec<String> {
    let letters: Vec<char> = fingerprint.chars().collect();
    letters.chunks(4).map(|group| group.iter().collect()).collect()
}

pub(crate) fn sender_key(from: &Address, store: &Store) -> Option<SenderKey> {
    let kept = store.public_key(&from.email).ok()??;
    let fingerprint = PublicKey::from_bytes(&kept.key).ok()?.fingerprint().0;
    Some(SenderKey {
        name: shown(from),
        email: from.email.clone(),
        groups: groups(&fingerprint),
        state: match kept.acceptance {
            Acceptance::Verified => KeyState::Checked,
            Acceptance::Rejected => KeyState::Rejected,
            Acceptance::Accepted | Acceptance::Undecided => KeyState::NotChecked,
        },
        checked_at: kept.checked_at,
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_encryption_says_whether_a_quantum_computer_could_open_it() {
        let detail = |quantum_safe| {
            let trust = Trust {
                encrypted: true,
                quantum_safe,
                ..Trust::default()
            };
            encryption(&trust, false).unwrap().detail
        };
        let safe = "It is also protected against future quantum computers.";
        assert!(detail(Some(true)).ends_with(safe), "{}", detail(Some(true)));
        let unsafe_ = "It isn't protected against future quantum computers.";
        assert!(detail(Some(false)).ends_with(unsafe_), "{}", detail(Some(false)));
    }
}
