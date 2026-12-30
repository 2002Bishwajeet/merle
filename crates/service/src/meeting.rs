//! An invitation to a meeting (RFC 5545), the same in every app: what its card says, and the answer that goes to
//! the organiser.

use std::time::SystemTime;

use engine::{
    AccountId, Address, AttachedFile, Attendance, Envelope, Identities, Identity, LocalDraft, MessageId,
};
use jiff::civil::Date;
use mail_mime::{Invitation, Moment, shown_address};
use mail_store::{Meeting, Store};

use crate::compose::local_draft;
use crate::openpgp::key_status;

/// The answers offered, with their buttons' labels and how one given reads.
pub const ANSWERS: [(Attendance, &str, &str); 3] = [
    (Attendance::Accepted, "Accept", "You accepted"),
    (Attendance::Tentative, "Maybe", "You answered maybe"),
    (Attendance::Declined, "Decline", "You declined"),
];

/// What the card of an invitation says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub starts: Option<Moment>,
    pub ends: Option<Moment>,
    pub repeats: Option<String>,
    pub place: Option<String>,
    pub people: Option<String>,
    pub cancelled: bool,
    /// No newer message changed or cancelled the meeting: the calendar here says how it stands.
    pub current: bool,
    pub notes: Vec<String>,
    /// The answer given to the invitation as it stands.
    pub answer: Option<Attendance>,
    /// What is said beside the answers, whom one goes to first of all; `None` when none is offered.
    pub answers: Option<String>,
}

impl Card {
    /// The card of `invitation`, which came with `envelope` to the account with `identities`, given what is `known`
    /// of its meeting.
    pub fn new(
        invitation: &Invitation,
        envelope: &Envelope,
        identities: &Identities,
        known: &Meeting,
    ) -> Card {
        let changed = known.changed.as_ref();
        let cancelled = invitation.cancelled || changed.is_some_and(|change| change.cancelled);
        let (starts, ends, place) = match changed {
            Some(change) if !change.cancelled => (&change.starts, &change.ends, &change.place),
            _ => (&invitation.starts, &invitation.ends, &invitation.place),
        };
        let organizer = invitation.organizer.as_ref();
        let sender = envelope.from.first();
        let other_sender = sender
            .zip(organizer)
            .filter(|(sender, organizer)| !sender.email.eq_ignore_ascii_case(&organizer.email));
        let refusal = refusal(invitation, identities);

        let mut notes = Vec::new();
        if cancelled {
            notes.push("This meeting is cancelled.".into());
        } else if changed.is_some() {
            notes.push("The meeting changed after this message. Answer the newest invitation to it.".into());
        }
        if let Some(Moment::Local { zone: Some(zone), .. }) = starts {
            notes.push(format!(
                "The time is as it was written: Merle doesn't know the time zone “{zone}”."
            ));
        }
        if let Some((sender, organizer)) = other_sender {
            let (sender, organizer) = (address_of(sender), address_of(organizer));
            notes.push(format!("Sent by {sender}, not by the organiser, {organizer}."));
        }
        let current = changed.is_none();
        let open = !cancelled && current;
        if let Some(refusal) = refusal.filter(|_| open) {
            notes.push(refusal.into());
        }
        let answers = organizer.filter(|_| open && refusal.is_none()).map(|organizer| {
            let to = address_of(organizer);
            let given = known.answer.and_then(|(given, sequence)| {
                let (_, _, said) = ANSWERS.into_iter().find(|(answer, ..)| *answer == given)?;
                Some((said, sequence < invitation.sequence))
            });
            match given {
                Some((said, false)) => format!("{said}. A new answer goes to {to}"),
                Some((said, true)) => format!("{said} before it changed. Your answer goes to {to}"),
                None => format!("Your answer goes to {to}"),
            }
        });
        Card {
            title: invitation
                .title
                .as_deref()
                .unwrap_or("Meeting without a title")
                .to_owned(),
            starts: starts.clone(),
            ends: ends.clone(),
            repeats: invitation.repeats.clone().filter(|_| current),
            place: place.clone(),
            people: people(invitation),
            cancelled,
            current,
            notes,
            answer: known
                .answer
                .filter(|(_, sequence)| answers.is_some() && *sequence >= invitation.sequence)
                .map(|(answer, _)| answer),
            answers,
        }
    }
}

/// The last day of a meeting of whole days from `first`, when that is another: a calendar's end is the day after.
pub fn last_day(first: Date, ends: Option<&Moment>) -> Option<Date> {
    match ends {
        Some(Moment::Day(after)) => after.yesterday().ok().filter(|last| *last > first),
        _ => None,
    }
}

/// The identity of the user's the invitation is to.
fn guest<'i>(invitation: &Invitation, identities: &'i Identities) -> Option<&'i Identity> {
    let mut guests = invitation.guests.iter();
    guests.find_map(|guest| identities.with_email(&guest.email))
}

/// Why the user can't answer `invitation` as it stands.
fn refusal(invitation: &Invitation, identities: &Identities) -> Option<&'static str> {
    match &invitation.organizer {
        None => Some("It names no organiser, so there's nobody to answer."),
        Some(organizer) if identities.with_email(&organizer.email).is_some() => {
            Some("You organise this meeting.")
        }
        Some(_) if guest(invitation, identities).is_none() => {
            Some("None of your addresses is among the guests, so you can't answer it.")
        }
        Some(_) => None,
    }
}

/// "Organised by Marek Dvořák, 3 guests".
fn people(invitation: &Invitation) -> Option<String> {
    let organizer = invitation.organizer.as_ref().map(|organizer| {
        let name = organizer.name.clone().unwrap_or_else(|| address_of(organizer));
        format!("Organised by {name}")
    });
    let guests = match invitation.guests.len() {
        0 => None,
        1 => Some("1 guest".to_owned()),
        count => Some(format!("{count} guests")),
    };
    let people: Vec<_> = organizer.into_iter().chain(guests).collect();
    (!people.is_empty()).then(|| people.join(", "))
}

fn address_of(person: &Address) -> String {
    shown_address(&Address {
        name: None,
        email: person.email.clone(),
    })
}

/// Why no answer can be sent, worded to follow "Your answer wasn't sent:".
#[derive(Debug, thiserror::Error)]
pub enum NotAnswered {
    #[error("you aren't among the guests")]
    NotInvited,
    #[error("the invitation names no organiser")]
    NoOrganizer,
    #[error("there is no answer to send")]
    NoAnswer,
    #[error("the invitation was encrypted, and there's no key to encrypt the answer to it")]
    NoKey,
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

/// The mail that says the user's `answer` to the `invitation` message `id` of `account` holds, from the address it
/// came to and `encrypted` if it was. The answer is remembered for as long as the mail is on its way or was sent.
pub fn answer(
    store: &mut Store,
    (account, identities): (AccountId, &Identities),
    (id, invitation): (MessageId, &Invitation),
    encrypted: bool,
    answer: Attendance,
) -> Result<LocalDraft, NotAnswered> {
    let guest = guest(invitation, identities).ok_or(NotAnswered::NotInvited)?;
    let original = store.message(id)?.map_or_default(|message| message.envelope);
    let now = SystemTime::now();
    let mut reply = mail_mime::Draft::attendance(invitation, &original, encrypted, guest, answer, now)
        .ok_or(NotAnswered::NoOrganizer)?;
    let calendar = reply.attachments.pop().ok_or(NotAnswered::NoAnswer)?;
    let mut draft = local_draft(store.next_draft_id(), account, None, reply);
    if encrypted {
        let keys = key_status(store, &draft.from.email, &draft.to);
        if !keys.encrypts || !keys.missing.is_empty() {
            return Err(NotAnswered::NoKey);
        }
        (draft.encrypt, draft.sign) = (true, keys.own);
    }
    let kept = store.keep_file(&calendar.content_type, calendar.data.as_slice())?;
    draft.attachments = vec![AttachedFile {
        path: String::new(),
        size: calendar.data.len() as u64,
        name: calendar.name,
        kept: Some(kept),
    }];
    store.answer_meeting(id, invitation, answer, draft.id)?;
    Ok(draft)
}

#[cfg(test)]
mod tests {
    use mail_store::MeetingChange;

    use super::*;

    const GOOGLE: &[u8] = include_bytes!("../../mime/tests/corpus/34-invitation-google.eml");

    /// The card of an invitation from Google, changed by `change`, for the user at `email`.
    fn card(email: &str, known: &Meeting, change: impl Fn(&mut Invitation, &mut Envelope)) -> Card {
        let message = mail_mime::parse(GOOGLE);
        let (mut invitation, mut envelope) = (*message.invitation.unwrap(), message.envelope);
        change(&mut invitation, &mut envelope);
        let identities = Identities::new(Identity {
            name: Some("Ada Lovelace".into()),
            email: email.into(),
            reply_to: None,
            signature: String::new(),
        });
        Card::new(&invitation, &envelope, &identities, known)
    }

    fn google(known: &Meeting, change: impl Fn(&mut Invitation, &mut Envelope)) -> Card {
        card("Demo1@example.org", known, change)
    }

    fn moment(text: &str) -> Option<Moment> {
        text.parse().ok()
    }

    #[test]
    fn a_card_says_what_the_calendar_does() {
        assert_eq!(
            google(&Meeting::default(), |_, _| ()),
            Card {
                title: "Rehearsal for the spring concert".into(),
                starts: moment("2027-01-12T14:00:00Z"),
                ends: moment("2027-01-12T15:00:00Z"),
                repeats: None,
                place: Some("Studio 2, 14 Rue de la Lune, Paris".into()),
                people: Some("Organised by Marek Dvořák, 3 guests".into()),
                cancelled: false,
                current: true,
                notes: Vec::new(),
                answer: None,
                answers: Some("Your answer goes to marek@choir.example".into()),
            }
        );
    }

    #[test]
    fn a_card_says_who_the_answer_goes_to() {
        let answered = |sequence| Meeting {
            answer: Some((Attendance::Tentative, sequence)),
            ..Meeting::default()
        };
        let updated = |known: &Meeting| {
            let card = google(known, |invitation, _| invitation.sequence = 2);
            (card.answers.unwrap(), card.answer)
        };
        assert_eq!(
            [Meeting::default(), answered(2), answered(1)].map(|known| updated(&known)),
            [
                ("Your answer goes to marek@choir.example".to_owned(), None),
                (
                    "You answered maybe. A new answer goes to marek@choir.example".to_owned(),
                    Some(Attendance::Tentative)
                ),
                (
                    "You answered maybe before it changed. Your answer goes to marek@choir.example"
                        .to_owned(),
                    None
                ),
            ]
        );
    }

    #[test]
    fn an_update_shows_the_current_time_and_a_cancellation_says_so_without_buttons() {
        let known = |cancelled| Meeting {
            changed: Some(MeetingChange {
                cancelled,
                starts: moment("2027-01-13T08:00:00Z"),
                ends: moment("2027-01-13T09:00:00Z"),
                place: Some("Studio 5".into()),
            }),
            answer: Some((Attendance::Accepted, 0)),
        };
        let updated = google(&known(false), |_, _| ());
        assert_eq!(
            (
                updated.starts,
                updated.place.as_deref(),
                updated.notes,
                updated.answers,
                updated.answer,
                updated.current
            ),
            (
                moment("2027-01-13T08:00:00Z"),
                Some("Studio 5"),
                vec!["The meeting changed after this message. Answer the newest invitation to it.".into()],
                None,
                None,
                false
            )
        );
        let was = moment("2027-01-12T14:00:00Z");
        let at = Some("Studio 2, 14 Rue de la Lune, Paris");
        for cancelled in [
            google(&known(true), |_, _| ()),
            google(&Meeting::default(), |invitation, _| invitation.cancelled = true),
        ] {
            assert_eq!(
                (
                    cancelled.starts,
                    cancelled.place.as_deref(),
                    cancelled.notes,
                    cancelled.answers,
                    cancelled.cancelled
                ),
                (
                    was.clone(),
                    at,
                    vec!["This meeting is cancelled.".into()],
                    None,
                    true
                )
            );
        }
    }

    #[test]
    fn a_card_says_when_someone_else_sent_it() {
        let note = |from: &str| {
            let card = google(&Meeting::default(), |_, envelope| {
                envelope.from[0].email = from.to_owned();
            });
            assert!(card.answers.is_some_and(|to| to.contains("marek@choir.example")));
            card.notes
        };
        assert_eq!(
            [note("eve@example.net"), note("Marek@choir.example")],
            [
                vec!["Sent by eve@example.net, not by the organiser, marek@choir.example.".into()],
                Vec::<String>::new()
            ]
        );
    }

    #[test]
    fn only_a_guest_can_answer() {
        let nobody = |invitation: &mut Invitation, _: &mut Envelope| invitation.organizer = None;
        for (card, why) in [
            (
                card("ada@elsewhere.example", &Meeting::default(), |_, _| ()),
                "None of your addresses is among the guests, so you can't answer it.",
            ),
            (
                card("marek@choir.example", &Meeting::default(), |_, _| ()),
                "You organise this meeting.",
            ),
            (
                google(&Meeting::default(), nobody),
                "It names no organiser, so there's nobody to answer.",
            ),
        ] {
            assert_eq!((card.answers, card.notes), (None, vec![why.into()]));
        }
    }
}
