//! The engine's and the store's errors and refusals in words, in the language in use. Their own `Display` is
//! English, for logs and agents.

use engine::{Action, Error, Refusal, RuleRefused, StoreMode, TabRefused};
use gpui_kit::SharedString;
use mail_mime::Uneditable;
use mail_pgp::Unusable;
use mail_render::NotUnsubscribed;
use mail_service::{Stopped, Unprotected, homebase};
use mail_store::{PasswordError, Place, Skipped, Unimportable};

use crate::format;
use crate::mail::NotKept;
use crate::photo::NoPhoto;

/// An error the screens can show.
pub(crate) trait Said {
    fn said(&self) -> String;
}

/// `error` in the language in use.
pub(crate) fn said(error: impl Said) -> String {
    error.said()
}

/// Errors whose words are the system's or another program's.
macro_rules! said_as_they_are {
    ($($error:ty),* $(,)?) => {
        $(impl Said for $error {
            fn said(&self) -> String {
                self.to_string()
            }
        })*
    };
}

said_as_they_are!(
    std::io::Error,
    image::ImageError,
    async_channel::RecvError,
    tokio::task::JoinError,
    tempfile::PersistError,
);

/// Why the server refused `action`: "Couldn't move 3 messages to Archive: mailbox is over quota".
pub(crate) fn refused(action: &Action, error: &Error) -> SharedString {
    let why = match Refusal::of(error) {
        Refusal::NameTaken => text!("refusal.name_taken"),
        Refusal::NameNotAllowed => text!("refusal.name_not_allowed"),
        Refusal::OverQuota => text!("refusal.over_quota"),
        Refusal::NoPermission => text!("refusal.no_permission"),
        Refusal::InUse => text!("refusal.in_use"),
        Refusal::Unavailable => text!("refusal.unavailable"),
        Refusal::NoMailbox => text!("refusal.no_mailbox"),
        Refusal::Limit => text!("refusal.limit"),
        Refusal::Changed => text!("refusal.changed"),
        Refusal::NotFound => text!("refusal.not_found"),
        Refusal::Unexplained => text!("refusal.unexplained"),
    };
    match action {
        Action::Flag {
            messages,
            mode,
            flags,
        } => {
            let count = messages.uids.len();
            match (mode, flags.seen, flags.flagged) {
                (StoreMode::Add, true, false) => plural!("refused.read", count, why = why),
                (StoreMode::Remove, true, false) => plural!("refused.unread", count, why = why),
                (StoreMode::Add, false, true) => plural!("refused.star", count, why = why),
                (StoreMode::Remove, false, true) => plural!("refused.unstar", count, why = why),
                _ => plural!("refused.flags", count, why = why),
            }
        }
        Action::Move { messages, to } => plural!("refused.move", messages.uids.len(), to = to, why = why),
        Action::Copy { messages, to } => plural!("refused.copy", messages.uids.len(), to = to, why = why),
        Action::Uncopy {
            from, message_ids, ..
        } => plural!("refused.uncopy", message_ids.len(), from = from, why = why),
        Action::Unflag { messages, .. } => plural!("refused.flags_back", messages.uids.len(), why = why),
        Action::MoveBack { message_ids, to, .. } => {
            plural!("refused.move_back", message_ids.len(), to = to, why = why)
        }
        Action::Delete { messages } => plural!("refused.delete", messages.uids.len(), why = why),
        Action::Trash { messages } => plural!("refused.trash", messages.uids.len(), why = why),
        Action::Archive { messages } => plural!("refused.archive", messages.uids.len(), why = why),
        Action::Junk { messages, junk } => match junk {
            true => plural!("refused.junk", messages.uids.len(), why = why),
            false => plural!("refused.not_junk", messages.uids.len(), why = why),
        },
        Action::AppendDraft { .. } => text!("refused.draft", why = why),
        Action::CreateMailbox { name } => text!("refused.create_folder", name = name, why = why),
        Action::RenameMailbox { from, to } => {
            text!("refused.rename_folder", from = from, to = to, why = why)
        }
        Action::DeleteMailbox { name } => text!("refused.delete_folder", name = name, why = why),
    }
}

impl Said for Error {
    fn said(&self) -> String {
        match self {
            Self::Network(detail) => text!("error.network", detail = detail),
            Self::Certificate(detail) => text!("error.certificate", detail = detail),
            Self::Auth(detail) => text!("error.sign_in", detail = detail),
            Self::Busy { reason, .. } => text!("error.busy", detail = reason),
            Self::TooManyConnections(detail) => text!("error.too_many_connections", detail = detail),
            Self::Protocol(detail) => text!("error.protocol", detail = detail),
            Self::NotFound(detail) => text!("error.not_found", detail = detail),
            Self::Gone => text!("error.gone"),
            Self::Deferred(detail) => text!("error.deferred", detail = detail),
            Self::Rejected(detail) => text!("error.rejected", detail = detail),
            Self::Uncertain(detail) => text!("error.uncertain", detail = detail),
            Self::UidValidityChanged { mailbox } => text!("error.renumbered", mailbox = mailbox),
            Self::TooLarge => text!("error.too_large"),
            Self::Store(detail) => text!("error.store", detail = detail),
        }
        .into()
    }
}

impl Said for NoPhoto {
    fn said(&self) -> String {
        match self {
            Self::NotAPicture => text!("photo.not_a_picture"),
            Self::TooLarge(side) => text!("photo.image_too_large", pixels = side),
            Self::Damaged => text!("photo.damaged"),
            Self::Unread(error) => return error.said(),
        }
        .into()
    }
}

impl Said for TabRefused {
    fn said(&self) -> String {
        match self {
            Self::NoName => text!("tab.no_name"),
            Self::NameUsed(name) => text!("tab.name_used", name = name),
            Self::TooManyRules => plural!("tab.too_many_rules", engine::MAX_TAB_RULES),
            Self::BadRule(rule) => text!("tab.bad_rule", rule = rule),
            Self::PrimaryIsFirst => text!("tab.primary_is_first"),
            Self::BuiltIn => text!("tab.built_in"),
            Self::Deleted => text!("tab.deleted"),
        }
        .into()
    }
}

impl Said for RuleRefused {
    fn said(&self) -> String {
        match self {
            Self::NoName => text!("rules.refused.no_name"),
            Self::NoConditions => text!("rules.refused.no_conditions"),
            Self::EmptyCondition => text!("rules.refused.empty_condition"),
            Self::BadHeader(header) => text!("rules.refused.bad_header", header = header),
            Self::NoActions => text!("rules.refused.no_actions"),
            Self::NoFolder => text!("rules.refused.no_folder"),
            Self::BadTag(tag) => text!("rules.refused.bad_tag", tag = tag),
            Self::TwoPlaces => text!("rules.refused.two_places"),
            Self::Deleted => text!("rules.refused.deleted"),
        }
        .into()
    }
}

impl Said for PasswordError {
    fn said(&self) -> String {
        match self {
            Self::Unavailable(detail) => text!("keyring.unavailable", detail = detail),
            Self::Read(detail) => text!("keyring.read", detail = detail),
            Self::Save(detail) => text!("keyring.save", detail = detail),
            Self::Remove(detail) => text!("keyring.remove", detail = detail),
            Self::Sealed => text!("keyring.sealed"),
        }
        .into()
    }
}

/// The line of a message that couldn't be imported: "Inbox, message 5: damaged, it has no mail header".
impl Said for Skipped {
    fn said(&self) -> String {
        let place = match &self.place {
            Place::File(name) => name.into(),
            &Place::Numbered(number) => {
                text!("import.place.numbered", number = format::number(number))
            }
            &Place::From(number) => text!("import.place.from", number = format::number(number)),
        };
        let reason = match self.reason {
            Unimportable::NoMail => text!("import.reason.no_mail"),
            Unimportable::TooLarge => text!("import.reason.too_large"),
            Unimportable::Unreadable => text!("import.reason.unreadable"),
        };
        text!(
            "import.skipped_line",
            folder = self.folder,
            place = place,
            reason = reason
        )
        .into()
    }
}

impl Said for mail_store::Error {
    fn said(&self) -> String {
        match self {
            Self::WrongKey => text!("store.wrong_key"),
            Self::Key(detail) => text!("store.key", detail = detail),
            Self::Database(detail) => text!("store.database", detail = detail),
            Self::NoSuchMessage(message) => text!("store.no_message", message = message),
            Self::NoSuchMailbox(name) => text!("store.no_mailbox", name = name),
            Self::MailboxExists(name) => text!("store.mailbox_exists", name = name),
            Self::StaleUidValidity(name) => text!("store.renumbered", name = name),
            Self::Irreversible => text!("store.irreversible"),
            Self::InUse { holder, pid } => text!("store.in_use", holder = holder, pid = pid),
            Self::Tab(refused) => return refused.said(),
            Self::Rule(refused) => return refused.said(),
            Self::Password(error) => return error.said(),
            Self::NoSuchSecret(account) => text!("store.no_password", account = account),
            Self::NoProfileDirectory => text!("store.no_directory"),
            // Only the server and its commands meet the rest.
            _ => return self.to_string(),
        }
        .into()
    }
}

impl Said for NotUnsubscribed {
    fn said(&self) -> String {
        match self {
            Self::Refused(status) => text!("unsubscribe.refused", code = status).into(),
            Self::HostNotFound => text!("unsubscribe.host_not_found").into(),
            Self::Failed(detail) => detail.clone(),
        }
    }
}

impl Said for Uneditable {
    fn said(&self) -> String {
        match self {
            Self::Encrypted => text!("drafts.encrypted"),
            Self::Attachments => text!("drafts.attachments"),
            Self::Formatted => text!("drafts.formatted"),
        }
        .into()
    }
}

impl Said for NotKept {
    fn said(&self) -> String {
        match self {
            Self::Removed => text!("accounts.removed"),
            Self::NoAddress => text!("identities.enter_address"),
            Self::AlreadySends(email) => text!("identities.already", email = email),
            Self::NoLongerSends(email) => text!("identities.gone", email = email),
            Self::LastIdentity => text!("identities.one_needed"),
            Self::Store(error) => return error.said(),
        }
        .into()
    }
}

impl Said for mail_pgp::Error {
    fn said(&self) -> String {
        match self {
            Self::Pgp(detail) => text!("pgp.failed", detail = detail),
            Self::TooLarge => text!("pgp.too_large", bytes = mail_pgp::MAX_PLAINTEXT),
            Self::NoDecryptionKey => text!("pgp.no_decryption_key"),
            Self::NoSecretKey(owner) => text!("pgp.no_secret_key", owner = owner),
            Self::NoPublicKey(owner) => text!("pgp.no_public_key", owner = owner),
            Self::UnusableKey(owner, why) => match why {
                Unusable::Revoked => text!("pgp.revoked", owner = owner),
                Unusable::Expired => text!("pgp.expired", owner = owner),
                Unusable::NotForAddress => text!("pgp.not_for_address", owner = owner),
                Unusable::NoEncryptionSubkey => text!("pgp.cannot_encrypt", owner = owner),
            },
            Self::CannotSignItself(key, detail) => {
                text!("pgp.cannot_sign_itself", key = key, detail = detail)
            }
            Self::BadExpiry => text!("pgp.bad_expiry"),
            Self::NoEncryptionSubkey(key) => text!("pgp.no_encryption_subkey", key = key),
            Self::Store(detail) => text!("pgp.store", detail = detail),
            Self::Lookup(detail) => text!("pgp.lookup", detail = detail),
        }
        .into()
    }
}

impl Said for homebase::Error {
    fn said(&self) -> String {
        match self {
            Self::NotAnIdentity => text!("homebase.not_an_identity"),
            Self::SignIn(_) => text!("homebase.not_back"),
            Self::Declined => text!("homebase.declined"),
            Self::Network(_) => text!("homebase.unreachable"),
            Self::Refused { status, .. } => text!("homebase.refused", status = status),
            Self::SignInAgain => text!("homebase.sign_in_again"),
            Self::EmailNotSetUp => text!("homebase.email_not_set_up"),
            Self::Protocol(_) => text!("homebase.unreadable"),
            Self::PasswordRevoked { .. } => text!("homebase.password_revoked"),
            Self::PasswordNotRevoked { .. } => text!("homebase.password_not_revoked"),
        }
        .into()
    }
}

impl Said for mail_smime::Error {
    fn said(&self) -> String {
        match self {
            Self::Malformed(detail) => text!("smime.malformed", detail = detail),
            Self::Unsupported(what) => text!("smime.unsupported", what = what),
            Self::NoDecryptionKey => text!("smime.no_decryption_key"),
            Self::NoCertificate(owner) => text!("smime.no_certificate", owner = owner),
            Self::Pkcs12(detail) => text!("smime.pkcs12", detail = detail),
            Self::NoPrivateKey => text!("smime.no_private_key"),
            Self::NoCertificateForKey => text!("smime.no_certificate_for_key"),
        }
        .into()
    }
}

impl Said for Unprotected {
    fn said(&self) -> String {
        match self {
            Self::NoPublicKey(owner) => text!("unprotected.no_public_key", owner = owner),
            Self::NoSecretKey(owner) => text!("unprotected.no_secret_key", owner = owner),
            Self::NoEncryptionSubkey => text!("unprotected.no_encryption_subkey"),
            Self::NoCertificate(owner) => text!("unprotected.no_certificate", owner = owner),
            Self::OpenPgp(error) => return error.said(),
            Self::Smime(error) => return error.said(),
        }
        .into()
    }
}

impl Said for Stopped {
    fn said(&self) -> String {
        match self {
            Self::Sync(error) => error.said(),
            Self::Store(error) => error.said(),
            Self::Keyring(error) => error.said(),
            Self::NoSignIn(provider) => text!("sign_in.not_in_this_build", provider = provider.name()).into(),
        }
    }
}

impl<T: Said> Said for &T {
    fn said(&self) -> String {
        (**self).said()
    }
}

#[cfg(test)]
mod tests {
    use engine::{Flags, Messages, Uid, UidValidity};

    use super::*;
    use crate::texts::tests::in_the_test_language;

    fn inbox(uids: &[u32]) -> Messages {
        Messages {
            mailbox: "INBOX".into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: uids.iter().map(|&uid| Uid::new(uid).unwrap()).collect(),
        }
    }

    #[test]
    fn a_refused_change_is_told_in_the_language_in_use() {
        let archive = Action::Move {
            messages: inbox(&[1, 2, 3]),
            to: "Archive".into(),
        };
        let read = Action::Flag {
            messages: inbox(&[1]),
            mode: StoreMode::Add,
            flags: Flags {
                seen: true,
                ..Flags::default()
            },
        };
        let junk = Action::Junk {
            messages: inbox(&[1]),
            junk: true,
        };
        let save = Action::AppendDraft {
            draft: 1,
            message: Vec::new(),
            replaces: Vec::new(),
        };
        let over_quota = Error::Deferred("[OVERQUOTA] IMAP MOVE failed: NO mailbox full".into());
        let read_only = Error::Protocol("[NOPERM] IMAP STORE failed: NO read-only".into());
        let nope = Error::Protocol("IMAP APPEND failed: NO nope".into());
        let told = || {
            [
                refused(&archive, &over_quota),
                refused(&read, &read_only),
                refused(&junk, &over_quota),
                refused(&save, &nope),
            ]
        };
        assert_eq!(
            told(),
            [
                "Couldn't move 3 messages to Archive: mailbox is over quota",
                "Couldn't mark 1 message as read: no permission",
                "Couldn't mark 1 message as junk: mailbox is over quota",
                "Couldn't save the draft: the server refused",
            ]
        );
        in_the_test_language();
        assert_eq!(
            told()[0],
            "[Çööûûļðñ'ţ möövéé 3 mééššååĝééš ţöö Archive: [mååîîļbööx îîš öövééŕ qûûööţåå]]"
        );
    }

    #[test]
    fn errors_are_told_in_the_language_in_use() {
        let detail = || "refused".to_owned();
        let errors: [(String, &dyn Said); 17] = [
            (Error::Network(detail()).to_string(), &Error::Network(detail())),
            (Error::Gone.to_string(), &Error::Gone),
            (TabRefused::NoName.to_string(), &TabRefused::NoName),
            (TabRefused::TooManyRules.to_string(), &TabRefused::TooManyRules),
            (RuleRefused::NoFolder.to_string(), &RuleRefused::NoFolder),
            (PasswordError::Sealed.to_string(), &PasswordError::Sealed),
            (
                mail_store::Error::Irreversible.to_string(),
                &mail_store::Error::Irreversible,
            ),
            (
                NotUnsubscribed::Refused(500).to_string(),
                &NotUnsubscribed::Refused(500),
            ),
            (
                NotUnsubscribed::HostNotFound.to_string(),
                &NotUnsubscribed::HostNotFound,
            ),
            (Uneditable::Encrypted.to_string(), &Uneditable::Encrypted),
            (Uneditable::Attachments.to_string(), &Uneditable::Attachments),
            (Uneditable::Formatted.to_string(), &Uneditable::Formatted),
            (NotKept::Removed.to_string(), &NotKept::Removed),
            (NotKept::LastIdentity.to_string(), &NotKept::LastIdentity),
            (mail_pgp::Error::TooLarge.to_string(), &mail_pgp::Error::TooLarge),
            (
                mail_smime::Error::NoPrivateKey.to_string(),
                &mail_smime::Error::NoPrivateKey,
            ),
            (
                Unprotected::NoEncryptionSubkey.to_string(),
                &Unprotected::NoEncryptionSubkey,
            ),
        ];
        for (english, error) in &errors {
            assert_eq!(&error.said(), english);
        }
        in_the_test_language();
        for (english, error) in &errors {
            let told = error.said();
            assert!(told.starts_with('[') && told != *english, "{told}");
        }
        assert_eq!(
            mail_store::Error::Tab(TabRefused::NameUsed("Work".into())).said(),
            "[Ţhééŕéé îîš åå ţååb çååļļééð Work ååļŕééååðý.]"
        );
    }
}
