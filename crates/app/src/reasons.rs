//! The engine's and the store's errors and refusals in words, in the language in use. Their own `Display` is
//! English, for logs and agents.

use engine::oauth::Unfinished;
use engine::{Action, Error, KeyOrigin, Refusal, RuleRefused, StoreMode, TabRefused};
use gpui_kit::SharedString;
use mail_mime::Uneditable;
use mail_pgp::Unusable;
use mail_service::account::NotKept;
use mail_service::compose::{KeyFix, KeyLack, Note, Unsendable};
use mail_service::keyring::ImportedKey;
use mail_service::meeting::NotAnswered;
use mail_service::openpgp::{Found, Lookup, LookupFailed};
use mail_service::smime::ImportedCertificates;
use mail_service::trust::{Doubt, Undecryptable};
use mail_service::unsubscribe::NotUnsubscribed;
use mail_service::{NotSent, Stopped, Unprotected, homebase, keyring, smime};
use mail_store::{PasswordError, Place, Skipped, Unimportable};

use crate::format;
use crate::openpgp::origin_label;
use crate::photo::NoPhoto;
use crate::texts::{listed, paragraph};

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

/// That the message about `subject` wasn't sent, and why.
pub(crate) fn not_sent(subject: &str, why: &NotSent) -> SharedString {
    match subject {
        "" => text!("send.failed_unnamed", error = why.said()),
        _ => text!("send.failed", subject = subject, error = why.said()),
    }
}

/// That the message about `subject` may have been sent, and what to do.
pub(crate) fn maybe_sent(subject: &str) -> SharedString {
    match subject {
        "" => text!("send.unconfirmed_unnamed"),
        _ => text!("send.unconfirmed", subject = subject),
    }
}

impl Said for Undecryptable {
    fn said(&self) -> String {
        match self {
            Self::NoKey => text!("trust.reason.no_key"),
            Self::NoCertificate => text!("trust.reason.no_certificate"),
            Self::TooLarge => text!("trust.reason.too_large"),
            Self::Unsupported => text!("trust.reason.unsupported"),
            Self::Damaged => text!("trust.reason.damaged"),
        }
        .into()
    }
}

impl Said for Doubt {
    fn said(&self) -> String {
        match self {
            Self::Expired => text!("trust.reason.expired"),
            Self::SelfSigned => text!("trust.reason.self_signed"),
            Self::Untrusted => text!("trust.reason.untrusted"),
            Self::Revoked => text!("trust.reason.revoked"),
            Self::Uncheckable => text!("trust.reason.uncheckable"),
        }
        .into()
    }
}

impl Said for NotSent {
    fn said(&self) -> String {
        match self {
            Self::Server(error) => return error.said(),
            Self::NotTaken { host, port, tries } => {
                let tries = usize::try_from(*tries).unwrap_or(usize::MAX);
                plural!("send.not_taken", tries, host = host, port = port)
            }
            Self::NotApproved => text!("send.not_approved"),
            Self::FileUnread { name, detail } => text!("send.file_unread", name = name, detail = detail),
            Self::Unprotected(error) => return error.said(),
            Self::Store(error) => return error.said(),
        }
        .into()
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

impl Said for Unfinished {
    fn said(&self) -> String {
        let network = match self {
            Self::Declined => return text!("sign_in.declined").into(),
            Self::Cancelled => return text!("sign_in.cancelled").into(),
            Self::Refused(code) => return text!("sign_in.refused", code = code).into(),
            Self::Failed(error) => return error.said(),
            Self::TimedOut => text!("sign_in.timed_out"),
            Self::NoPort(detail) => text!("sign_in.no_port", detail = detail),
            Self::PortsTaken => text!("sign_in.ports_taken"),
            Self::ListenerFailed(detail) => text!("sign_in.listener_failed", detail = detail),
        };
        text!("error.network", detail = network).into()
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

impl Said for NotAnswered {
    fn said(&self) -> String {
        match self {
            Self::NotAGuest => text!("meeting.refused.not_a_guest"),
            Self::NoOrganizer => text!("meeting.refused.no_organiser"),
            Self::NoAnswer => text!("meeting.refused.no_answer"),
            Self::NoKey => text!("meeting.refused.no_key"),
            Self::Store(error) => return error.said(),
        }
        .into()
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
            Self::OtherKey(other, key) => text!("pgp.other_key", fingerprint = other, key = key),
            Self::KeyTooLarge(key) => text!("pgp.key_too_large", key = key),
            Self::OlderCopy => text!("keys.newer_kept"),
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

impl Said for smime::NotImported {
    fn said(&self) -> String {
        match self {
            Self::WrongPassword => text!("smime.wrong_password"),
            Self::Unusable(why) => text!("smime.not_imported", why = why.said()),
            Self::Certificate(error) => return error.said(),
            Self::Store(error) => return error.said(),
        }
        .into()
    }
}

impl Said for ImportedCertificates {
    fn said(&self) -> String {
        plural!(
            "smime.imported",
            self.count,
            addresses = self.addresses.join(", ")
        )
        .into()
    }
}

impl Said for keyring::Error {
    fn said(&self) -> String {
        match self {
            Self::ChangedSince => text!("contacts.changed_since"),
            Self::NoneKept(email) => text!("keys.none_kept", email = email),
            Self::NotAPublicKey => text!("keys.not_a_public_key"),
            Self::NamesNobody => text!("keys.names_nobody"),
            Self::NothingImported(others) => {
                text!("keys.nothing_imported", addresses = others.join(", "))
            }
            Self::Key(error) => return error.said(),
            Self::Store(error) => return error.said(),
        }
        .into()
    }
}

impl Said for ImportedKey {
    fn said(&self) -> String {
        let imported = self.addresses.join(", ");
        match self.others.is_empty() {
            true => text!("keys.imported", addresses = imported),
            false => text!(
                "keys.imported_some",
                addresses = imported,
                others = self.others.join(", ")
            ),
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

impl Said for Lookup {
    fn said(&self) -> String {
        let email = &self.email;
        match self.found {
            Found::Nothing => text!("keys.none_found", email = email),
            Found::Kept(from) => text!("keys.found", email = email, from = origin_label(from)),
            Found::BesideUndecided {
                from,
                had: KeyOrigin::Imported,
            } => text!(
                "keys.found_kept_imported",
                email = email,
                from = origin_label(from)
            ),
            Found::BesideUndecided { from, had } => text!(
                "keys.found_kept_online",
                email = email,
                from = origin_label(from),
                had = origin_label(had)
            ),
            Found::BesideDecided(from) => {
                text!("keys.found_decided", email = email, from = origin_label(from))
            }
        }
        .into()
    }
}

impl Said for LookupFailed {
    fn said(&self) -> String {
        match self {
            Self::Unanswered { email, error } => {
                text!("keys.lookup_failed", email = email, error = error.said()).into()
            }
            Self::Key(error) => error.said(),
            Self::Store(error) => error.said(),
        }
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

impl Said for Unsendable {
    fn said(&self) -> String {
        match self {
            Self::NoRecipient => text!("compose.no_recipient"),
            Self::NotAnAddress(address) => text!("compose.not_an_address", address = address),
        }
        .into()
    }
}

/// `addresses` as the language lists them in a line about keys.
fn addresses(addresses: &[String]) -> SharedString {
    listed(addresses.iter().map(Into::into)).unwrap_or_default()
}

impl Said for KeyLack {
    fn said(&self) -> String {
        match self {
            Self::Missing {
                addresses: missing,
                smime: true,
            } => text!("compose.key.missing_certificate", addresses = addresses(missing)),
            Self::Missing {
                addresses: missing, ..
            } => text!("compose.key.missing", addresses = addresses(missing)),
            Self::Unaccepted(unaccepted) => {
                text!("compose.key.unaccepted", addresses = addresses(unaccepted))
            }
            Self::Unusable(address, why) => match why {
                Unusable::Revoked => text!("compose.key.revoked", address = address),
                Unusable::Expired => text!("compose.key.expired", address = address),
                Unusable::NotForAddress => text!("compose.key.not_for_address", address = address),
                Unusable::NoEncryptionSubkey => text!("compose.key.no_encryption", address = address),
            },
        }
        .into()
    }
}

impl Said for KeyFix {
    fn said(&self) -> String {
        match self {
            Self::AskForSignedMail => text!("compose.key.ask_signed"),
            Self::ImportNew => text!("compose.key.import_new"),
            Self::Import => text!("compose.key.import"),
            Self::Check => text!("compose.key.check"),
        }
        .into()
    }
}

impl Said for Note {
    fn said(&self) -> String {
        match self {
            Self::Lapsed {
                address,
                encrypt,
                sign,
            } => {
                let fix = match (encrypt, sign) {
                    (true, true) => text!("compose.key.lapsed_both"),
                    (true, false) => text!("compose.key.lapsed_encrypt"),
                    (false, true) => text!("compose.key.lapsed_sign"),
                    (false, false) => text!("compose.key.lapsed_neither"),
                };
                paragraph(&[text!("compose.key.lapsed", address = address), fix])
            }
            Self::NoKeyOfYours(address) => text!("compose.key.none_for", address = address).into(),
            Self::CannotEncrypt(address) => text!("compose.key.cant_encrypt", address = address).into(),
            Self::CannotSign(address) => text!("compose.key.none_signs", address = address).into(),
            Self::Bcc => text!("compose.key.bcc").into(),
            Self::Lacking(lacking, fix) => {
                let lacking = lacking.iter().map(|lack| lack.said().into());
                let sentences: Vec<SharedString> = lacking.chain([fix.said().into()]).collect();
                paragraph(&sentences)
            }
            Self::NewKeyOffered(offered) => {
                text!("compose.key.new_offered", addresses = addresses(offered)).into()
            }
            Self::WontEncryptWithout {
                addresses: missing,
                smime: true,
            } => text!(
                "compose.key.wont_encrypt_no_certificate",
                addresses = addresses(missing)
            )
            .into(),
            Self::WontEncryptWithout {
                addresses: missing, ..
            } => text!("compose.key.wont_encrypt_no_key", addresses = addresses(missing)).into(),
            Self::WontEncrypt(lacking) => {
                let sentences: Vec<SharedString> = [text!("compose.key.wont_encrypt")]
                    .into_iter()
                    .chain(lacking.iter().map(|lack| lack.said().into()))
                    .collect();
                paragraph(&sentences)
            }
        }
    }
}

impl<T: Said> Said for &T {
    fn said(&self) -> String {
        (**self).said()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use engine::{Flags, Messages, Uid, UidValidity};
    use mail_service::Sending;

    use super::*;
    use crate::texts::tests::in_the_test_language;

    /// What becomes of a draft the SMTP server refuses.
    pub(crate) fn refused_by_the_server() -> Sending {
        Sending::Failed {
            subject: "Lunch".into(),
            why: Error::Rejected("550 no such user".into()).into(),
        }
    }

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
    fn what_a_key_lookup_came_to_is_told_in_the_language_in_use() {
        let from = KeyOrigin::Wkd;
        let found = [
            Found::Nothing,
            Found::Kept(from),
            Found::BesideUndecided {
                from,
                had: KeyOrigin::Imported,
            },
            Found::BesideUndecided {
                from,
                had: KeyOrigin::Autocrypt,
            },
            Found::BesideDecided(KeyOrigin::Keyserver),
        ]
        .map(|found| Lookup {
            email: "bob@example.org".into(),
            found,
        });
        let failed = LookupFailed::Unanswered {
            email: "bob@example.org".into(),
            error: mail_pgp::Error::Lookup("HTTP 500".into()),
        };
        for lookup in &found {
            assert_eq!(said(lookup), lookup.to_string());
        }
        assert_eq!(said(&failed), failed.to_string());
        in_the_test_language();
        for told in found.iter().map(said).chain([said(&failed)]) {
            assert!(told.starts_with('['), "{told}");
        }
    }

    #[test]
    fn what_an_import_of_keys_brought_is_told_in_the_language_in_use() {
        let addresses = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| format!("{name}@example.org")).collect()
        };
        let key = |others: &[&str]| ImportedKey {
            addresses: addresses(&["ann", "bob"]),
            others: addresses(others),
        };
        let certificates = |count| ImportedCertificates {
            count,
            addresses: addresses(&["ann"]),
        };
        let told = || {
            [
                said(key(&[])),
                said(key(&["boss", "eve"])),
                said(certificates(1)),
                said(certificates(2)),
            ]
        };
        assert_eq!(
            told(),
            [
                "Imported the key for ann@example.org, bob@example.org.",
                "Imported the key for ann@example.org, bob@example.org. Kept the other keys of \
                 boss@example.org, eve@example.org.",
                "Imported the certificate for ann@example.org.",
                "Imported the certificates for ann@example.org.",
            ]
        );
        in_the_test_language();
        for told in told() {
            assert!(told.starts_with('['), "{told}");
        }
    }

    #[test]
    fn mail_that_did_not_leave_is_told_in_the_language_in_use() {
        let refused = NotSent::Server(Error::Rejected("550 no such user".into()));
        let told = || {
            [
                not_sent("Notes", &refused),
                not_sent("", &NotSent::NotApproved),
                maybe_sent("Notes"),
                maybe_sent(""),
            ]
        };
        assert_eq!(
            told(),
            [
                "Couldn't send \u{201c}Notes\u{201d}: rejected: 550 no such user. It's in your drafts.",
                "Couldn't send the message: it isn't what was approved. It's in your drafts.",
                "\u{201c}Notes\u{201d} may have gone out: the server didn't confirm it. Check Sent before \
                 sending it again; it's in your drafts.",
                "The message may have gone out: the server didn't confirm it. Check Sent before sending it \
                 again; it's in your drafts.",
            ]
        );
        in_the_test_language();
        for told in told() {
            assert!(told.starts_with('[') && !told.contains("drafts"), "{told}");
        }
    }

    #[test]
    fn why_a_browser_sign_in_ended_is_told_in_the_language_in_use() {
        let reasons = [
            Unfinished::Declined,
            Unfinished::Cancelled,
            Unfinished::Refused("invalid_grant".into()),
            Unfinished::TimedOut,
            Unfinished::NoPort("os error 24".into()),
            Unfinished::PortsTaken,
            Unfinished::ListenerFailed("os error 24".into()),
        ];
        let told = || reasons.each_ref().map(said);
        assert_eq!(
            told(),
            [
                "the sign-in was declined in the browser",
                "the sign-in was cancelled",
                "the provider refused the sign-in (invalid_grant); sign in again",
                "network error: the browser didn't come back from the sign-in in time",
                "network error: no local port for the sign-in: os error 24",
                "network error: no local port for the sign-in: every port tried was taken",
                "network error: the sign-in listener failed: os error 24",
            ]
        );
        in_the_test_language();
        for told in told() {
            assert!(told.starts_with('[') && !told.contains("sign-in"), "{told}");
        }
    }

    #[test]
    fn what_stops_or_questions_a_draft_is_told_in_the_language_in_use() {
        let ann = || "ann@example.org".to_owned();
        let lacking = || {
            vec![
                KeyLack::Missing {
                    addresses: vec![ann(), "bob@example.org".into()],
                    smime: false,
                },
                KeyLack::Unaccepted(vec![ann()]),
                KeyLack::Unusable(ann(), Unusable::Expired),
            ]
        };
        let lapsed = |encrypt, sign| Note::Lapsed {
            address: ann(),
            encrypt,
            sign,
        };
        let without = |smime| Note::WontEncryptWithout {
            addresses: vec![ann()],
            smime,
        };
        let notes = [
            lapsed(false, false),
            lapsed(true, false),
            lapsed(false, true),
            lapsed(true, true),
            Note::NoKeyOfYours(ann()),
            Note::CannotEncrypt(ann()),
            Note::CannotSign(ann()),
            Note::Bcc,
            Note::Lacking(lacking(), KeyFix::AskForSignedMail),
            Note::Lacking(lacking(), KeyFix::ImportNew),
            Note::Lacking(lacking(), KeyFix::Import),
            Note::Lacking(lacking(), KeyFix::Check),
            Note::NewKeyOffered(vec![ann()]),
            without(false),
            without(true),
            Note::WontEncrypt(lacking()),
        ];
        let unsendable = [Unsendable::NoRecipient, Unsendable::NotAnAddress("ann".into())];
        let errors: Vec<(String, &dyn Said)> = notes
            .iter()
            .map(|note| (note.to_string(), note as &dyn Said))
            .chain(unsendable.iter().map(|why| (why.to_string(), why as &dyn Said)))
            .collect();
        for (english, error) in &errors {
            assert_eq!(&error.said(), english);
        }
        in_the_test_language();
        for (english, error) in &errors {
            let told = error.said();
            assert!(told.starts_with('[') && told != *english, "{told}");
        }
    }

    #[test]
    fn errors_are_told_in_the_language_in_use() {
        let detail = || "refused".to_owned();
        let not_taken = NotSent::NotTaken {
            host: "smtp.example.org".into(),
            port: 465,
            tries: 5,
        };
        let file_unread = NotSent::FileUnread {
            name: "menu.pdf".into(),
            detail: detail(),
        };
        let other_key = mail_pgp::Error::OtherKey("B0B2".into(), "B0B1".into());
        let key_too_large = mail_pgp::Error::KeyTooLarge("B0B1".into());
        let none_kept = keyring::Error::NoneKept("bob@example.org".into());
        let nothing_imported =
            keyring::Error::NothingImported(vec!["ann@example.org".into(), "bob@example.org".into()]);
        let unusable = smime::NotImported::Unusable(mail_smime::Error::NoPrivateKey);
        let errors: [(String, &dyn Said); 34] = [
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
            (NotAnswered::NotAGuest.to_string(), &NotAnswered::NotAGuest),
            (NotAnswered::NoOrganizer.to_string(), &NotAnswered::NoOrganizer),
            (NotAnswered::NoAnswer.to_string(), &NotAnswered::NoAnswer),
            (NotAnswered::NoKey.to_string(), &NotAnswered::NoKey),
            (Uneditable::Encrypted.to_string(), &Uneditable::Encrypted),
            (Uneditable::Attachments.to_string(), &Uneditable::Attachments),
            (Uneditable::Formatted.to_string(), &Uneditable::Formatted),
            (NotSent::NotApproved.to_string(), &NotSent::NotApproved),
            (not_taken.to_string(), &not_taken),
            (file_unread.to_string(), &file_unread),
            (NotKept::Removed.to_string(), &NotKept::Removed),
            (NotKept::LastIdentity.to_string(), &NotKept::LastIdentity),
            (mail_pgp::Error::TooLarge.to_string(), &mail_pgp::Error::TooLarge),
            (other_key.to_string(), &other_key),
            (key_too_large.to_string(), &key_too_large),
            (
                mail_pgp::Error::OlderCopy.to_string(),
                &mail_pgp::Error::OlderCopy,
            ),
            (
                mail_smime::Error::NoPrivateKey.to_string(),
                &mail_smime::Error::NoPrivateKey,
            ),
            (
                smime::NotImported::WrongPassword.to_string(),
                &smime::NotImported::WrongPassword,
            ),
            (unusable.to_string(), &unusable),
            (
                keyring::Error::ChangedSince.to_string(),
                &keyring::Error::ChangedSince,
            ),
            (none_kept.to_string(), &none_kept),
            (
                keyring::Error::NotAPublicKey.to_string(),
                &keyring::Error::NotAPublicKey,
            ),
            (
                keyring::Error::NamesNobody.to_string(),
                &keyring::Error::NamesNobody,
            ),
            (nothing_imported.to_string(), &nothing_imported),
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
