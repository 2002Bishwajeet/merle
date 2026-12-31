//! Leaving the mailing list an email came from, once the user agreed to how it is done.

use engine::MessageId;
use mail_mime::Unsubscribe;
use mail_service::unsubscribe::{email, one_click, question};

use crate::compose::readable;
use crate::filing::cannot;
use crate::{MailError, MailStore, account_of};

/// What leaving the list does, to say before it is done.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UnsubscribeOffer {
    pub way: UnsubscribeWay,
    /// "news.example is asked to take you off the list."
    pub question: String,
    /// "Unsubscribe"
    pub button: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum UnsubscribeWay {
    /// [`MailStore::unsubscribe`] calls this address, which takes the user off the list.
    Call { address: String },
    /// [`MailStore::unsubscribe`] sends an email there.
    Mail { to: String },
    /// The app opens this page in the browser, where the user goes on.
    Page { address: String },
}

/// What leaving the list by `how` does. A page that isn't on https isn't offered.
pub(crate) fn offer(how: &Unsubscribe) -> Option<UnsubscribeOffer> {
    if let Unsubscribe::Browser(address) = how
        && !address
            .get(..8)
            .is_some_and(|start| start.eq_ignore_ascii_case("https://"))
    {
        return None;
    }
    let (question, button) = question(how);
    Some(UnsubscribeOffer {
        way: match how {
            Unsubscribe::OneClick(address) => UnsubscribeWay::Call {
                address: address.clone(),
            },
            Unsubscribe::Mail { to, .. } => UnsubscribeWay::Mail { to: to.clone() },
            Unsubscribe::Browser(address) => UnsubscribeWay::Page {
                address: address.clone(),
            },
        },
        question,
        button: button.to_owned(),
    })
}

#[uniffi::export]
impl MailStore {
    /// Leaves the list `message` came from the way its offer says, and gives what to tell the user. It can't be
    /// taken back. An email goes out as the running sync does once it is woken; a page is the app's to open.
    pub fn unsubscribe(&self, message: u64) -> Result<String, MailError> {
        let message = MessageId(message);
        let mut store = self.lock();
        let offered = readable(&mut store, message)?.message.unsubscribe;
        let how = offered.ok_or_else(|| cannot("This email doesn't say how to unsubscribe."))?;
        match &how {
            Unsubscribe::OneClick(url) => {
                drop(store);
                one_click(url).map_err(|error| {
                    cannot(&format!("Unsubscribing didn't work: {error}. Try again later."))
                })?;
                Ok(format!("Unsubscribed. {} took you off the list.", how.target()))
            }
            Unsubscribe::Mail { to, subject, body } => {
                let stored = store.message(message)?.ok_or(MailError::Gone)?;
                let account = account_of(&store, stored.mailbox)?;
                let id = store.next_draft_id();
                let from = (account.id, &account.identities);
                let (subject, body) = (subject.clone(), body.clone());
                store.put_draft(&email(id, from, &stored.envelope, to.clone(), subject, body))?;
                store.hand_over(id, None)?;
                Ok(format!("The unsubscribe email to {to} is on its way."))
            }
            Unsubscribe::Browser(_) => Err(cannot("Open the list's page to unsubscribe.")),
        }
    }
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use super::*;
    use crate::testing::{Received, received};

    fn newsletter(headers: &str) -> Received {
        received(&format!(
            "From: News <news@list.example>\r\nTo: bea@example.org\r\nSubject: July\r\n{headers}\r\nHello.\r\n"
        ))
    }

    const ONE_CLICK: &str = "List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n";

    #[test]
    fn an_email_says_how_its_list_is_left_before_it_is() {
        let offered = |headers: &str| newsletter(headers).opened().unsubscribe;
        let way = |headers: &str| offered(headers).map(|offer| offer.way);
        let address = "https://list.example/u?id=1".to_owned();
        assert_eq!(
            offered(&format!("List-Unsubscribe: <{address}>\r\n{ONE_CLICK}")),
            Some(UnsubscribeOffer {
                way: UnsubscribeWay::Call {
                    address: address.clone()
                },
                question: "list.example is asked to take you off the list.".to_owned(),
                button: "Unsubscribe".to_owned(),
            })
        );
        assert_eq!(
            way("List-Unsubscribe: <mailto:leave@list.example>\r\n"),
            Some(UnsubscribeWay::Mail {
                to: "leave@list.example".to_owned()
            })
        );
        let page = Some(UnsubscribeWay::Page { address });
        assert_eq!(way("List-Unsubscribe: <https://list.example/u?id=1>\r\n"), page);
        assert!(way("List-Unsubscribe: <HTTPS://list.example/u>\r\n").is_some());
        // Without TLS, nothing is called or opened on the user's behalf.
        for more in ["", ONE_CLICK] {
            assert_eq!(
                way(&format!("List-Unsubscribe: <http://list.example/u>\r\n{more}")),
                None
            );
        }
        assert_eq!(way(""), None);
    }

    #[test]
    fn an_email_that_asks_to_leave_goes_through_the_outbox() {
        let mail = newsletter("List-Unsubscribe: <mailto:leave@list.example?subject=Off%20please>\r\n");
        let told = mail.store.unsubscribe(mail.message).unwrap();
        assert_eq!(told, "The unsubscribe email to leave@list.example is on its way.");
        let store = mail.store.lock();
        let account = store.accounts().unwrap()[0].id;
        let drafts = store.drafts_to_send(account).unwrap();
        let sent: Vec<_> = drafts
            .iter()
            .map(|draft| (&*draft.from.email, &*draft.to[0].email, &*draft.subject))
            .collect();
        assert_eq!(sent, [("bea@example.org", "leave@list.example", "Off please")]);
    }

    #[test]
    fn nothing_on_the_users_own_network_is_called() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let mail = newsletter(&format!("List-Unsubscribe: <https://{address}/u>\r\n{ONE_CLICK}"));
        let refused = mail.store.unsubscribe(mail.message);
        assert!(matches!(refused, Err(MailError::CannotDo { .. })), "{refused:?}");
        assert!(listener.accept().is_err(), "it was called");
    }

    #[test]
    fn a_page_is_the_apps_to_open_and_other_mail_offers_nothing() {
        for headers in ["List-Unsubscribe: <https://list.example/u>\r\n", ""] {
            let mail = newsletter(headers);
            let refused = mail.store.unsubscribe(mail.message);
            assert!(matches!(refused, Err(MailError::CannotDo { .. })));
            let account = mail.store.lock().accounts().unwrap()[0].id;
            assert!(mail.store.lock().drafts_to_send(account).unwrap().is_empty());
        }
    }
}
