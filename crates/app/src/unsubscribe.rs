//! Leaving a mailing list from the reader (RFC 2369, RFC 8058), once the user confirms.

use std::rc::Rc;

use engine::{Address, MailKey};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, AppContext as _, Entity, SharedString, Window};
use mail_mime::Unsubscribe;

use crate::compose;
use crate::mail::Mail;
use crate::reasons::said;

/// Asks whether to leave the list `sender`'s message at `key` came from `how` it offers, and
/// does it if so. `asked` runs once the list has been asked, which can't be taken back.
pub(crate) fn confirm(
    mail: Entity<Mail>,
    key: MailKey,
    sender: SharedString,
    how: Unsubscribe,
    asked: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (description, ok) = question(&how);
    let asked = Rc::new(asked);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (mail, how, asked) = (mail.clone(), how.clone(), asked.clone());
        alert
            .title(format!("Unsubscribe from {sender}?"))
            .description(description.clone())
            .ok_text(ok)
            .cancel_text("Cancel")
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                if unsubscribe(&mail, key, how.clone(), window, cx) {
                    asked(window, cx);
                }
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

/// Returns whether the list is being asked: not when the email failed, nor when the browser opened
/// the list's page.
fn unsubscribe(
    mail: &Entity<Mail>,
    key: MailKey,
    how: Unsubscribe,
    window: &mut Window,
    cx: &mut App,
) -> bool {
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
            true
        }
        Unsubscribe::Mail { to, subject, body } => {
            let sent = mail.update(cx, |mail, cx| send(mail, key, to.clone(), subject, body, cx));
            let handed_over = sent.is_ok();
            let notice = match sent {
                Ok(()) => format!("The unsubscribe email to {to} is on its way."),
                Err(error) => format!("The unsubscribe email wasn't sent: {error}"),
            };
            window.push_notification(notice, cx);
            handed_over
        }
        Unsubscribe::Browser(url) => {
            cx.open_url(&url);
            false
        }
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
        .map_or_default(|message| message.envelope);
    let mut draft = mail_mime::Draft::new(&account.account.identities.for_reply(&envelope));
    // The list named the address, so writing to it doesn't mean that the user knows it.
    if !mail.store().knows(&to).map_err(said)? {
        mail.remove_known_sender(&to).map_err(said)?;
    }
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
    use engine::trust::KnownBy;
    use engine::{Flags, Identity, MailboxRole, MessageSummary, Uid};
    use gpui_kit::TestAppContext;

    use super::*;

    #[gpui_kit::test]
    async fn the_unsubscribe_email_goes_from_the_address_the_list_wrote_to(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        let mut saved = store.accounts().unwrap().remove(0);
        saved.identities.add(Identity {
            name: Some("Ada at lists".into()),
            email: "ada.lists@example.org".into(),
            reply_to: None,
            signature: "Ada".into(),
        });
        store.save_account(&saved).unwrap();
        let (inbox, _) = store
            .mailboxes(account)
            .unwrap()
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .unwrap();
        let uid = Uid::new(100).unwrap();
        let digest = MessageSummary {
            uid,
            flags: Flags::default(),
            envelope: engine::Envelope {
                from: vec![Address {
                    name: None,
                    email: "digest@lists.example".into(),
                }],
                to: vec![Address {
                    name: None,
                    email: "Ada.Lists@example.org".into(),
                }],
                ..engine::Envelope::default()
            },
            modseq: None,
        };
        store.add_messages(inbox, &[digest]).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let key = MailKey {
            account,
            mailbox: inbox,
            uid,
        };
        let sent = mail.update(cx, |mail, cx| {
            send(
                mail,
                key,
                "a41b@mailer.example".into(),
                "unsubscribe".into(),
                "please remove me".into(),
                cx,
            )
        });
        let known = mail.update(cx, |mail, _| {
            let now = std::time::SystemTime::now();
            mail.store_mut()
                .know_sender("a41b@mailer.example", KnownBy::Sent, now)
        });
        assert!(!known.unwrap(), "asking to be left alone makes nobody known");
        let handed_over = cx.update(|cx| mail.read(cx).store().drafts_to_send(account).unwrap());
        let drafts: Vec<_> = handed_over
            .iter()
            .map(|draft| {
                let to: Vec<_> = draft.to.iter().map(|to| to.email.as_str()).collect();
                (
                    draft.from.email.as_str(),
                    to,
                    draft.subject.as_str(),
                    draft.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            (sent, drafts),
            (
                Ok(()),
                vec![(
                    "ada.lists@example.org",
                    vec!["a41b@mailer.example"],
                    "unsubscribe",
                    "please remove me"
                )]
            )
        );
    }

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
