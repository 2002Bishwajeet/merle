use engine::{AccountId, Attendance};

use super::synced_with;
use crate::meeting::{NotAnswered, answer};

const GOOGLE: &[u8] = include_bytes!("../../../mime/tests/corpus/34-invitation-google.eml");

#[test]
fn an_answer_goes_to_the_organiser_and_is_remembered_while_it_is_on_its_way() {
    let (_directory, _profile, mut store, _server, message) = synced_with(GOOGLE);
    let identities = store.accounts().unwrap().remove(0).identities;
    let invitation = *mail_mime::parse(GOOGLE).invitation.unwrap();
    let account = (AccountId(1), &identities);
    let draft = answer(
        &mut store,
        account,
        (message, &invitation),
        false,
        Attendance::Tentative,
    )
    .unwrap();
    store.put_draft(&draft).unwrap();
    store.hand_over(draft.id, None).unwrap();
    assert_eq!(
        (
            draft.from.email.as_str(),
            draft.to[0].email.as_str(),
            draft.attachments[0].kept.is_some(),
            (draft.encrypt, draft.sign),
            store.meeting(message, &invitation).unwrap().answer,
        ),
        (
            "demo1@example.org",
            "marek@choir.example",
            true,
            (false, false),
            Some((Attendance::Tentative, invitation.sequence)),
        )
    );
}

#[test]
fn an_answer_that_cannot_be_sent_is_neither_sent_nor_remembered() {
    let (_directory, _profile, mut store, _server, message) = synced_with(GOOGLE);
    let identities = store.accounts().unwrap().remove(0).identities;
    let invitation = *mail_mime::parse(GOOGLE).invitation.unwrap();
    let uninvited = mail_mime::Invitation {
        guests: Vec::new(),
        ..invitation.clone()
    };
    let unorganised = mail_mime::Invitation {
        organizer: None,
        ..invitation.clone()
    };
    let account = (AccountId(1), &identities);
    let why =
        [(&uninvited, false), (&unorganised, false), (&invitation, true)].map(|(invitation, encrypted)| {
            let of = (message, invitation);
            let refused = answer(&mut store, account, of, encrypted, Attendance::Accepted);
            refused.unwrap_err()
        });
    assert!(
        matches!(
            why,
            [
                NotAnswered::NotAGuest,
                NotAnswered::NoOrganizer,
                NotAnswered::NoKey
            ]
        ),
        "{why:?}"
    );
    assert_eq!(store.meeting(message, &invitation).unwrap().answer, None);
}
