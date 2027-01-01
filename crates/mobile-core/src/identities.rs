//! The addresses an account sends from, each with its name and signature.

use engine::{Account, AccountId, Identities, Identity};
use mail_service::account::{self, NotKept};

use crate::sync::account_in;
use crate::{MailError, MailStore};

/// An address an account sends from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SendingIdentity {
    pub email: String,
    /// Empty when it sends as its address alone.
    pub name: String,
    /// Plain text under every message sent from it; empty for none.
    pub signature: String,
    /// New messages start with it. An answer goes out from the address the email was sent to.
    pub is_default: bool,
}

pub(crate) fn listed(identities: &Identities) -> Vec<SendingIdentity> {
    let default = identities.default_identity().email;
    let identity = |identity: Identity| SendingIdentity {
        is_default: identity.email == default,
        email: identity.email,
        name: identity.name.unwrap_or_default(),
        signature: identity.signature,
    };
    identities.all().into_iter().map(identity).collect()
}

#[uniffi::export]
impl MailStore {
    pub fn identities(&self, account: u64) -> Result<Vec<SendingIdentity>, MailError> {
        Ok(listed(&self.account(AccountId(account))?.identities))
    }

    /// Keeps an identity in place of the one with the address `replacing`, or as one more.
    pub fn save_identity(
        &self,
        account: u64,
        replacing: Option<String>,
        name: &str,
        email: &str,
        signature: &str,
    ) -> Result<(), MailError> {
        self.change_identities(account, |account| {
            let find = |email: &str| account.identities.with_email(email);
            let before = replacing.as_deref().and_then(find);
            if before.is_none()
                && let Some(gone) = replacing
            {
                return Err(NotKept::NoLongerSends(gone));
            }
            let identity = Identity {
                name: Some(name.trim().to_owned()).filter(|name| !name.is_empty()),
                email: email.trim().to_owned(),
                reply_to: before.and_then(|identity| identity.reply_to.clone()),
                signature: signature.trim_end().to_owned(),
            };
            account::save_identity(account, replacing.as_deref(), identity)
        })
    }

    pub fn set_default_identity(&self, account: u64, email: &str) -> Result<(), MailError> {
        self.change_identities(account, |account| account::set_default_identity(account, email))
    }

    /// Deletes an identity's name and signature; mail sent from it stays. An account's last one can't go.
    pub fn remove_identity(&self, account: u64, email: &str) -> Result<(), MailError> {
        self.change_identities(account, |account| account::remove_identity(account, email))
    }
}

impl MailStore {
    fn change_identities(
        &self,
        account: u64,
        change: impl FnOnce(&mut Account) -> Result<(), NotKept>,
    ) -> Result<(), MailError> {
        let mut store = self.lock();
        let mut account = account_in(&store, AccountId(account))?;
        change(&mut account)?;
        Ok(store.save_account(&account)?)
    }
}

impl From<NotKept> for MailError {
    fn from(why: NotKept) -> Self {
        match why {
            NotKept::Store(error) => error.into(),
            why => Self::CannotDo { why: why.to_string() },
        }
    }
}
