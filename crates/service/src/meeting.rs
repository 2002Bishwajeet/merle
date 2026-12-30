//! An invitation to a meeting (RFC 5545), the same in every app: what its card says, and the answer that goes to
//! the organiser. What it has to say comes as types, which `Display` puts in English and the desktop in the language
//! in use.

use std::fmt;
use std::time::SystemTime;

use engine::{
    AccountId, Address, AttachedFile, Attendance, Envelope, Identities, Identity, LocalDraft, MessageId,
};
use jiff::civil::Date;
use mail_mime::{Invitation, Moment, Repeats, shown_address};
use mail_store::{Meeting, Store};

use crate::compose::local_draft;
use crate::openpgp::key_status;

/// What a meeting is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Title(pub Option<String>);

impl fmt::Display for Title {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_deref().unwrap_or("Meeting without a title"))
    }
}

/// Who organises a meeting, by name or else by address, and how many are invited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct People {
    pub organizer: Option<String>,
    pub guests: usize,
}

/// "Organised by Marek Dvořák, 3 guests".
impl fmt::Display for People {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(organizer) = &self.organizer {
            write!(f, "Organised by {organizer}")?;
            if self.guests > 0 {
                f.write_str(", ")?;
            }
        }
        match self.guests {
            0 => Ok(()),
            1 => f.write_str("1 guest"),
            guests => write!(f, "{guests} guests"),
        }
    }
}

/// Why the user can't answer an invitation as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NoOrganizer,
    YouOrganise,
    NotAGuest,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoOrganizer => "It names no organiser, so there's nobody to answer.",
            Self::YouOrganise => "You organise this meeting.",
            Self::NotAGuest => "None of your addresses is among the guests, so you can't answer it.",
        })
    }
}

/// One line under what the calendar says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    Cancelled,
    /// A newer message changed the meeting.
    Changed,
    /// The meeting's time is in a zone of this name, which nobody here knows.
    UnknownZone(String),
    /// The addresses of who sent the message and of the organiser, who is someone else.
    NotByOrganizer {
        sender: String,
        organizer: String,
    },
    Refused(Refusal),
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("This meeting is cancelled."),
            Self::Changed => {
                f.write_str("The meeting changed after this message. Answer the newest invitation to it.")
            }
            Self::UnknownZone(zone) => write!(
                f,
                "The time is as it was written: Merle doesn't know the time zone “{zone}”."
            ),
            Self::NotByOrganizer { sender, organizer } => {
                write!(f, "Sent by {sender}, not by the organiser, {organizer}.")
            }
            Self::Refused(refusal) => refusal.fmt(f),
        }
    }
}

/// An answer the user gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Given {
    pub answer: Attendance,
    /// The meeting changed since.
    pub changed: bool,
}

impl fmt::Display for Given {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.answer {
            Attendance::Accepted => "You accepted",
            Attendance::Tentative => "You answered maybe",
            Attendance::Declined => "You declined",
        })?;
        f.write_str(if self.changed { " before it changed." } else { "." })
    }
}

/// What is said beside the answers offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answers {
    pub given: Option<Given>,
    /// The organiser's address, which an answer goes to.
    pub to: String,
}

impl Answers {
    /// Whether another answer than the one that stands is offered.
    pub fn anew(&self) -> bool {
        self.given.is_some_and(|given| !given.changed)
    }
}

impl fmt::Display for Answers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(given) = &self.given {
            write!(f, "{given} ")?;
        }
        let answer = if self.anew() {
            "A new answer"
        } else {
            "Your answer"
        };
        write!(f, "{answer} goes to {}", self.to)
    }
}

/// What the card of an invitation says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: Title,
    pub starts: Option<Moment>,
    pub ends: Option<Moment>,
    pub repeats: Option<Repeats>,
    pub place: Option<String>,
    pub people: Option<People>,
    pub cancelled: bool,
    /// No newer message changed or cancelled the meeting: the calendar here says how it stands.
    pub current: bool,
    pub notes: Vec<Note>,
    /// The answer given to the invitation as it stands.
    pub answer: Option<Attendance>,
    /// `None` when no answer is offered.
    pub answers: Option<Answers>,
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
            notes.push(Note::Cancelled);
        } else if changed.is_some() {
            notes.push(Note::Changed);
        }
        if let Some(Moment::Local { zone: Some(zone), .. }) = starts {
            notes.push(Note::UnknownZone(zone.clone()));
        }
        if let Some((sender, organizer)) = other_sender {
            notes.push(Note::NotByOrganizer {
                sender: address_of(sender),
                organizer: address_of(organizer),
            });
        }
        let current = changed.is_none();
        let open = !cancelled && current;
        notes.extend(refusal.filter(|_| open).map(Note::Refused));
        let given = known.answer.map(|(answer, sequence)| Given {
            answer,
            changed: sequence < invitation.sequence,
        });
        let answers = organizer
            .filter(|_| open && refusal.is_none())
            .map(|organizer| Answers {
                given,
                to: address_of(organizer),
            });
        Card {
            title: Title(invitation.title.clone()),
            starts: starts.clone(),
            ends: ends.clone(),
            repeats: invitation.repeats.clone().filter(|_| current),
            place: place.clone(),
            people: people(invitation),
            cancelled,
            current,
            notes,
            answer: given
                .filter(|given| answers.is_some() && !given.changed)
                .map(|given| given.answer),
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

fn refusal(invitation: &Invitation, identities: &Identities) -> Option<Refusal> {
    match &invitation.organizer {
        None => Some(Refusal::NoOrganizer),
        Some(organizer) if identities.with_email(&organizer.email).is_some() => Some(Refusal::YouOrganise),
        Some(_) if guest(invitation, identities).is_none() => Some(Refusal::NotAGuest),
        Some(_) => None,
    }
}

fn people(invitation: &Invitation) -> Option<People> {
    let organizer = invitation.organizer.as_ref();
    let people = People {
        organizer: organizer.map(|person| person.name.clone().unwrap_or_else(|| address_of(person))),
        guests: invitation.guests.len(),
    };
    (people.organizer.is_some() || people.guests > 0).then_some(people)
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
    NotAGuest,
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
    let guest = guest(invitation, identities).ok_or(NotAnswered::NotAGuest)?;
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

    fn words(notes: &[Note]) -> Vec<String> {
        notes.iter().map(Note::to_string).collect()
    }

    #[test]
    fn a_card_says_what_the_calendar_does() {
        let card = google(&Meeting::default(), |_, _| ());
        assert_eq!(
            card,
            Card {
                title: Title(Some("Rehearsal for the spring concert".into())),
                starts: moment("2027-01-12T14:00:00Z"),
                ends: moment("2027-01-12T15:00:00Z"),
                repeats: None,
                place: Some("Studio 2, 14 Rue de la Lune, Paris".into()),
                people: Some(People {
                    organizer: Some("Marek Dvořák".into()),
                    guests: 3,
                }),
                cancelled: false,
                current: true,
                notes: Vec::new(),
                answer: None,
                answers: Some(Answers {
                    given: None,
                    to: "marek@choir.example".into(),
                }),
            }
        );
        assert_eq!(
            (card.title.to_string(), Title(None).to_string()),
            (
                "Rehearsal for the spring concert".to_owned(),
                "Meeting without a title".to_owned()
            )
        );
    }

    #[test]
    fn a_card_says_who_organises_and_how_many_are_invited() {
        let said = |organizer: Option<&str>, guests: usize| {
            let card = google(&Meeting::default(), |invitation, _| {
                invitation.organizer = organizer.map(|name| Address {
                    name: Some(name.to_owned()).filter(|name| !name.is_empty()),
                    email: "marek@choir.example".into(),
                });
                invitation.guests.truncate(guests);
            });
            card.people.map(|people| people.to_string())
        };
        assert_eq!(
            [
                said(Some("Marek Dvořák"), 3),
                said(Some(""), 1),
                said(Some("Marek Dvořák"), 0),
                said(None, 2),
                said(None, 0),
            ],
            [
                Some("Organised by Marek Dvořák, 3 guests".to_owned()),
                Some("Organised by marek@choir.example, 1 guest".to_owned()),
                Some("Organised by Marek Dvořák".to_owned()),
                Some("2 guests".to_owned()),
                None,
            ]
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
            (card.answers.unwrap().to_string(), card.answer)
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
                updated.ends,
                updated.place.as_deref(),
                words(&updated.notes),
                updated.answers,
                updated.answer,
                updated.current
            ),
            (
                moment("2027-01-13T08:00:00Z"),
                moment("2027-01-13T09:00:00Z"),
                Some("Studio 5"),
                vec!["The meeting changed after this message. Answer the newest invitation to it.".into()],
                None,
                None,
                false
            )
        );
        let was = (moment("2027-01-12T14:00:00Z"), moment("2027-01-12T15:00:00Z"));
        let at = Some("Studio 2, 14 Rue de la Lune, Paris");
        for cancelled in [
            google(&known(true), |_, _| ()),
            google(&Meeting::default(), |invitation, _| invitation.cancelled = true),
        ] {
            assert_eq!(
                (
                    (cancelled.starts, cancelled.ends),
                    cancelled.place.as_deref(),
                    words(&cancelled.notes),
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
            assert!(
                card.answers
                    .is_some_and(|answers| answers.to == "marek@choir.example")
            );
            words(&card.notes)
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
    fn a_time_in_an_unknown_zone_is_said_to_be_as_written() {
        let card = google(&Meeting::default(), |invitation, _| {
            invitation.starts = moment("2027-01-12T14:00:00 Mars Standard Time");
        });
        assert_eq!(
            words(&card.notes),
            ["The time is as it was written: Merle doesn't know the time zone “Mars Standard Time”."]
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
            assert_eq!((card.answers, words(&card.notes)), (None, vec![why.into()]));
        }
    }
}
