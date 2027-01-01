//! Looking online for the key of someone a message goes to.

use mail_service::openpgp::{self, Found, LookupFailed};
use mail_store::Store;

use crate::{MailError, MailStore};

#[uniffi::export]
impl MailStore {
    /// Asks the domain of `email`, then keys.openpgp.org, for its key; both see the address. One found is with
    /// [`Writing::recipients`](crate::Writing::recipients) then, unused until the user decides on it. Otherwise gives
    /// what to say about it. Blocks on the network.
    pub fn find_key(&self, email: &str) -> Result<Option<String>, MailError> {
        // On a connection of its own, as the network can take a while.
        let mut store = Store::open(&self.place.0, &self.place.1)?;
        match openpgp::find_key(&mut store, &client(), email) {
            Ok(lookup) => Ok(match lookup.found {
                Found::Nothing | Found::BesideDecided(_) => Some(lookup.to_string()),
                Found::Kept(_) | Found::BesideUndecided { .. } => None,
            }),
            Err(LookupFailed::Store(error)) => Err(error.into()),
            Err(LookupFailed::Unanswered { .. }) => Err(MailError::CannotDo {
                why: format!(
                    "Merle couldn't look for the key of {email}. Try again once this phone is online."
                ),
            }),
            Err(LookupFailed::Key(_)) => Err(MailError::CannotDo {
                why: format!("Merle found a key for {email}, but can't use it."),
            }),
        }
    }
}

#[cfg(not(feature = "sample"))]
pub(crate) fn client() -> mail_pgp::HttpsKeys {
    mail_pgp::HttpsKeys::default()
}

#[cfg(feature = "sample")]
pub(crate) fn client() -> crate::sample::SampleKeys {
    crate::sample::SampleKeys::default()
}
