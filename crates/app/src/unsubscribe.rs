//! Leaving a mailing list from the reader (RFC 2369, RFC 8058), once the user confirms.

use engine::{Address, MailKey};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, AppContext as _, Entity, SharedString, Window};
use mail_mime::Unsubscribe;

use crate::compose;
use crate::mail::Mail;

/// Asks whether to leave the list `sender`'s message at `key` came from `how` it offers, and
/// does it if so.
pub(crate) fn confirm(
    mail: Entity<Mail>,
    key: MailKey,
    sender: SharedString,
    how: Unsubscribe,
    window: &mut Window,
    cx: &mut App,
) {
    let (description, ok) = question(&how);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (mail, how) = (mail.clone(), how.clone());
        alert
            .title(format!("Unsubscribe from {sender}?"))
            .description(description.clone())
            .ok_text(ok)
            .cancel_text("Cancel")
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                unsubscribe(&mail, key, how.clone(), window, cx);
                true
            })
    });
}

/// What the confirmation says happens, and its button.
fn question(how: &Unsubscribe) -> (String, &'static str) {
    match how {
        Unsubscribe::OneClick(_) => (
            format!("{} is asked to take you off the list.", how.target()),
            "Unsubscribe",
        ),
        Unsubscribe::Mail { to, .. } => (
            format!("An email asking to unsubscribe is sent to {to} from your address."),
            "Send email",
        ),
        Unsubscribe::Browser(_) => (
            format!(
                "The list's page on {} opens in your browser, where you finish unsubscribing.",
                how.target()
            ),
            "Open page",
        ),
    }
}

fn unsubscribe(mail: &Entity<Mail>, key: MailKey, how: Unsubscribe, window: &mut Window, cx: &mut App) {
    let target = how.target().to_owned();
    match how {
        Unsubscribe::OneClick(url) => {
            let posting = cx.background_spawn(async move { mail_render::unsubscribe_one_click(&url) });
            window
                .spawn(cx, async move |cx| {
                    let notice = match posting.await {
                        Ok(()) => format!("Unsubscribed. {target} took you off the list."),
                        Err(error) => format!("Unsubscribing didn't work: {error}. Try again later."),
                    };
                    cx.update(|window, cx| window.push_notification(notice, cx)).ok();
                })
                .detach();
        }
        Unsubscribe::Mail { to, subject, body } => {
            let notice = match mail.update(cx, |mail, cx| send(mail, key, to.clone(), subject, body, cx)) {
                Ok(()) => format!("The unsubscribe email to {to} is on its way."),
                Err(error) => format!("The unsubscribe email wasn't sent: {error}"),
            };
            window.push_notification(notice, cx);
        }
        Unsubscribe::Browser(url) => cx.open_url(&url),
    }
}

/// Sends the unsubscribe email from the address the list wrote to.
fn send(
    mail: &mut Mail,
    key: MailKey,
    to: String,
    subject: String,
    body: String,
    cx: &mut gpui_kit::Context<Mail>,
) -> Result<(), String> {
    let account = mail
        .accounts()
        .iter()
        .find(|state| state.account.id == key.account)
        .ok_or("the account is gone")?;
    let envelope = mail
        .store()
        .message_at(key.mailbox, key.uid)
        .map_err(|error| error.to_string())?
        .map(|message| message.envelope)
        .unwrap_or_default();
    let mut draft = mail_mime::Draft::new(&account.account.identities.for_reply(&envelope));
    draft.to = vec![Address {
        name: None,
        email: to,
    }];
    draft.subject = subject;
    draft.text = body;
    let draft = compose::local_draft(mail.new_draft_id(), key.account, None, draft);
    mail.send(draft, cx).map(drop)
}

#[cfg(test)]
mod tests {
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
        .map(|how| question(&how));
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
}
