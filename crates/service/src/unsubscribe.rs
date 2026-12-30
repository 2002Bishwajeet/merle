//! Leaving a mailing list (RFC 2369, RFC 8058), the same in every app: what is asked first, and how it is done.

use std::fmt;
use std::time::Duration;

use engine::{AccountId, Address, Envelope, Identities, LocalDraft};
use mail_mime::{Draft, Unsubscribe};

use crate::compose::local_draft;

/// What the confirmation says happens when a list is left the way it offers.
pub struct Question<'a>(pub &'a Unsubscribe);

impl fmt::Display for Question<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let target = self.0.target();
        match self.0 {
            Unsubscribe::OneClick(_) => write!(f, "{target} is asked to take you off the list."),
            Unsubscribe::Mail { .. } => write!(
                f,
                "An email asking to unsubscribe is sent to {target} from your address."
            ),
            Unsubscribe::Browser(_) => write!(
                f,
                "The list's page on {target} opens in your browser, where you finish unsubscribing."
            ),
        }
    }
}

impl Question<'_> {
    /// The label of the button that agrees to it, in English.
    pub fn button(&self) -> &'static str {
        match self.0 {
            Unsubscribe::OneClick(_) => "Unsubscribe",
            Unsubscribe::Mail { .. } => "Send email",
            Unsubscribe::Browser(_) => "Open page",
        }
    }
}

/// Why [`one_click`] didn't.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotUnsubscribed {
    #[error("the list's server answered {0}")]
    Refused(u16),
    #[error("the list's server could not be found")]
    HostNotFound,
    #[error("{0}")]
    Failed(String),
}

/// Leaves a mailing list the RFC 8058 way: POSTs `List-Unsubscribe=One-Click` to `url`, on a
/// public address, with no cookies or credentials, and follows no redirect. Blocking.
pub fn one_click(url: &str) -> Result<(), NotUnsubscribed> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .max_redirects(0);
    engine::public::agent(config, cfg!(test))
        .post(url)
        .send_form([("List-Unsubscribe", "One-Click")])
        .map(drop)
        .map_err(|error| match error {
            ureq::Error::StatusCode(status) => NotUnsubscribed::Refused(status),
            ureq::Error::HostNotFound => NotUnsubscribed::HostNotFound,
            error => NotUnsubscribed::Failed(error.to_string()),
        })
}

/// The email `id` that asks `to` to take the user off the list, from the address the list wrote `received` to.
pub fn email(
    id: u64,
    (account, identities): (AccountId, &Identities),
    received: &Envelope,
    to: String,
    subject: String,
    body: String,
) -> LocalDraft {
    let draft = Draft {
        to: vec![Address {
            name: None,
            email: to,
        }],
        subject,
        text: body,
        ..Draft::new(&identities.for_reply(received))
    };
    local_draft(id, account, None, draft)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::mpsc;

    use engine::Identity;

    use super::*;

    #[test]
    fn the_question_names_who_is_asked_and_how() {
        let asked = [
            Unsubscribe::OneClick("https://lists.example/u".into()),
            Unsubscribe::Mail {
                to: "leave@lists.example".into(),
                subject: "unsubscribe".into(),
                body: "unsubscribe".into(),
            },
            Unsubscribe::Browser("https://lists.example/u".into()),
        ]
        .map(|how| {
            let question = Question(&how);
            (question.to_string(), question.button())
        });
        assert_eq!(
            asked,
            [
                (
                    "lists.example is asked to take you off the list.".to_owned(),
                    "Unsubscribe"
                ),
                (
                    "An email asking to unsubscribe is sent to leave@lists.example from your address."
                        .to_owned(),
                    "Send email"
                ),
                (
                    "The list's page on lists.example opens in your browser, where you finish unsubscribing."
                        .to_owned(),
                    "Open page"
                ),
            ]
        );
    }

    /// Answers one request with `status` and hands over what was asked, head and body.
    fn one_request_server(status: &'static str) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/u?id=1", listener.local_addr().unwrap());
        let (sent, asked) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut request, mut length, mut line) = (String::new(), 0, String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                request.push_str(&line);
                line.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(&String::from_utf8_lossy(&body));
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            sent.send(request).unwrap();
        });
        (url, asked)
    }

    #[test]
    fn one_click_unsubscribe_posts_the_rfc_8058_form() {
        let (url, asked) = one_request_server("200 OK");
        let result = one_click(&url);
        let request = asked.recv().unwrap();
        assert_eq!(
            (
                result,
                request.starts_with("POST /u?id=1 "),
                request.ends_with("\r\nList-Unsubscribe=One-Click")
            ),
            (Ok(()), true, true),
            "{request}"
        );
    }

    #[test]
    fn one_click_unsubscribe_reports_a_refusal() {
        let (url, _asked) = one_request_server("404 Not Found");
        assert_eq!(one_click(&url), Err(NotUnsubscribed::Refused(404)));
    }

    #[test]
    fn the_email_goes_from_the_address_the_list_wrote_to() {
        let identity = |email: &str| Identity {
            name: None,
            email: email.into(),
            reply_to: None,
            signature: "Ada".into(),
        };
        let mut identities = Identities::new(identity("ada@example.org"));
        identities.add(identity("ada.lists@example.org"));
        let received = Envelope {
            to: vec![Address {
                name: None,
                email: "Ada.Lists@example.org".into(),
            }],
            ..Envelope::default()
        };
        let draft = email(
            7,
            (AccountId(1), &identities),
            &received,
            "leave@lists.example".into(),
            "unsubscribe".into(),
            "please remove me".into(),
        );
        assert_eq!(
            (
                draft.id,
                draft.from.email.as_str(),
                draft.to[0].email.as_str(),
                draft.subject.as_str(),
                draft.text.as_str()
            ),
            (
                7,
                "ada.lists@example.org",
                "leave@lists.example",
                "unsubscribe",
                "please remove me"
            )
        );
    }
}
