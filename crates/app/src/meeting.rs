//! The card over a message that invites to a meeting, changes or cancels one (docs/DESIGN.md, "Invitation"): what
//! it says, and the answer it sends (#825).

use std::time::{Duration, SystemTime};

use engine::{AccountId, Address, Attendance, Envelope, Identities, Identity, MessageId};
use gpui_kit::{Context, SharedString};
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use mail_mime::{Invitation, Moment, shown_address};
use mail_store::Meeting;

use crate::mail::Mail;
use crate::{compose, dates};

/// The answers offered, with their buttons' labels and how one given reads.
pub(crate) const ANSWERS: [(Attendance, &str, &str); 3] = [
    (Attendance::Accepted, "Accept", "You accepted"),
    (Attendance::Tentative, "Maybe", "You answered maybe"),
    (Attendance::Declined, "Decline", "You declined"),
];

/// What the card says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub title: SharedString,
    /// The month and the day it starts, as a calendar's leaf shows them.
    pub leaf: Option<(SharedString, SharedString)>,
    pub when: Option<SharedString>,
    pub repeats: Option<SharedString>,
    pub place: Option<SharedString>,
    pub people: Option<SharedString>,
    pub cancelled: bool,
    /// No newer message changed or cancelled the meeting: the calendar here says how it stands.
    pub current: bool,
    pub notes: Vec<SharedString>,
    /// The answer given to the invitation as it stands.
    pub answer: Option<Attendance>,
    /// What is said beside the answers, whom one goes to first of all; `None` when none is offered.
    pub answers: Option<SharedString>,
}

impl Card {
    /// The card of `invitation`, which came with `envelope` to the account with `identities`, given what is `known`
    /// of its meeting.
    pub fn new(
        invitation: &Invitation,
        envelope: &Envelope,
        identities: &Identities,
        known: &Meeting,
        now: SystemTime,
        zone: &TimeZone,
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
            notes.push(
                format!("The time is as it was written: Merle doesn't know the time zone “{zone}”.").into(),
            );
        }
        if let Some((sender, organizer)) = other_sender {
            let (sender, organizer) = (address_of(sender), address_of(organizer));
            notes.push(format!("Sent by {sender}, not by the organiser, {organizer}.").into());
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
                .to_owned()
                .into(),
            leaf: starts.as_ref().map(|starts| leaf(starts, zone)),
            when: starts
                .as_ref()
                .map(|starts| when(starts, ends.as_ref(), now, zone).into()),
            repeats: invitation.repeats.clone().filter(|_| current).map(Into::into),
            place: place.clone().map(Into::into),
            people: people(invitation).map(Into::into),
            cancelled,
            current,
            notes,
            answer: known
                .answer
                .filter(|(_, sequence)| answers.is_some() && *sequence >= invitation.sequence)
                .map(|(answer, _)| answer),
            answers: answers.map(Into::into),
        }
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

/// "Tuesday 12 January, 15:00 – 16:00", with the second day when it ends on another.
fn when(starts: &Moment, ends: Option<&Moment>, now: SystemTime, zone: &TimeZone) -> String {
    let day = |date: Date| dates::day(date, now, zone);
    if let Moment::Day(first) = starts {
        let last = match ends {
            Some(Moment::Day(after)) => after.yesterday().ok().filter(|last| last > first),
            _ => None,
        };
        return match last {
            Some(last) => format!("{} – {}", day(*first), day(last)),
            None => format!("{}, all day", day(*first)),
        };
    }
    let from = clock(starts, zone);
    let to = ends
        .filter(|ends| !matches!(ends, Moment::Day(_)))
        .map(|ends| clock(ends, zone))
        .filter(|to| *to > from);
    let time = |at: DateTime| at.strftime("%H:%M");
    let start = format!("{}, {}", day(from.date()), time(from));
    match to {
        Some(to) if to.date() == from.date() => format!("{start} – {}", time(to)),
        Some(to) => format!("{start} – {}, {}", day(to.date()), time(to)),
        None => start,
    }
}

fn leaf(starts: &Moment, zone: &TimeZone) -> (SharedString, SharedString) {
    let date = clock(starts, zone);
    let part = |format: &str| date.strftime(format).to_string().into();
    (part("%b"), part("%-d"))
}

/// What a clock in `zone` shows at `moment`.
fn clock(moment: &Moment, zone: &TimeZone) -> DateTime {
    match moment {
        Moment::Day(day) => day.to_datetime(jiff::civil::Time::midnight()),
        Moment::At(at) => at.to_zoned_datetime(zone.clone()).datetime(),
        Moment::Local { at, .. } => *at,
    }
}

/// Sends the user's `answer` to the `invitation` message `id` of `account` holds, from the address it came to and
/// `encrypted` if it was. Gives the draft that says it, and how long it waits to be taken back.
pub(crate) fn answer(
    mail: &mut Mail,
    account: AccountId,
    id: MessageId,
    invitation: &Invitation,
    encrypted: bool,
    answer: Attendance,
    cx: &mut Context<Mail>,
) -> Result<(u64, Duration), String> {
    let identities = mail.identities(account).ok_or("the account is gone")?;
    let guest = guest(invitation, identities).ok_or("you aren't among the guests")?;
    let original = mail
        .store()
        .message(id)
        .map_err(|error| error.to_string())?
        .map_or_default(|message| message.envelope);
    let now = SystemTime::now();
    let mut reply = mail_mime::Draft::attendance(invitation, &original, encrypted, guest, answer, now)
        .ok_or("the invitation names no organiser")?;
    let calendar = reply.attachments.pop().ok_or("there is no answer to send")?;
    let mut draft = compose::local_draft(mail.new_draft_id(), account, None, reply);
    if encrypted {
        let keys = mail.key_status(&draft.from.email, &draft.to);
        if !keys.encrypts || !keys.missing.is_empty() {
            return Err(
                "the invitation was encrypted, and there's no key to encrypt the answer to it".into(),
            );
        }
        (draft.encrypt, draft.sign) = (true, keys.own);
    }
    let draft_id = draft.id;
    let hold = mail.send_attendance(draft, &calendar, (id, invitation), answer, cx)?;
    Ok((draft_id, hold))
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use mail_store::MeetingChange;

    use super::*;

    const GOOGLE: &[u8] = include_bytes!("../../mime/tests/corpus/34-invitation-google.eml");
    const OUTLOOK: &[u8] = include_bytes!("../../mime/tests/corpus/35-invitation-outlook.eml");

    fn identities(email: &str) -> Identities {
        Identities::new(Identity {
            name: Some("Ada Lovelace".into()),
            email: email.into(),
            reply_to: None,
            signature: String::new(),
        })
    }

    /// The card of the invitation in `raw`, changed by `change`, for the user at `email` in Paris on 28 December 2026.
    fn card(
        raw: &[u8],
        email: &str,
        known: &Meeting,
        change: impl Fn(&mut Invitation, &mut Envelope),
    ) -> Card {
        let message = mail_mime::parse(raw);
        let (mut invitation, mut envelope) = (*message.invitation.unwrap(), message.envelope);
        change(&mut invitation, &mut envelope);
        let now = UNIX_EPOCH + Duration::from_secs(1_798_466_400);
        let paris = TimeZone::get("Europe/Paris").unwrap();
        Card::new(&invitation, &envelope, &identities(email), known, now, &paris)
    }

    fn google(known: &Meeting, change: impl Fn(&mut Invitation, &mut Envelope)) -> Card {
        card(GOOGLE, "Demo1@example.org", known, change)
    }

    fn moment(text: &str) -> Option<Moment> {
        text.parse().ok()
    }

    #[test]
    fn a_card_says_when_in_the_users_zone_where_and_who() {
        assert_eq!(
            google(&Meeting::default(), |_, _| ()),
            Card {
                title: "Rehearsal for the spring concert".into(),
                leaf: Some(("Jan".into(), "12".into())),
                when: Some("Tuesday 12 January 2027, 15:00 – 16:00".into()),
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
        let outlook = card(OUTLOOK, "demo1@example.org", &Meeting::default(), |_, _| ());
        assert_eq!(
            (outlook.when.as_deref(), outlook.repeats.as_deref()),
            (
                Some("Monday 29 March 2027, 14:00 – 14:45"),
                Some("Every 2 weeks on Monday and Wednesday, until 29 June 2027")
            )
        );
    }

    #[test]
    fn a_time_spans_the_days_it_does() {
        for (starts, ends, expected) in [
            ("2026-12-28", Some("2026-12-29"), "Today, all day"),
            (
                "2026-12-30",
                Some("2027-01-02"),
                "Wednesday 30 December – Friday 1 January 2027",
            ),
            ("2026-12-30", None, "Wednesday 30 December, all day"),
            ("2026-12-30T13:00:00Z", None, "Wednesday 30 December, 14:00"),
            (
                "2026-12-30T13:00:00Z",
                Some("2026-12-30T12:00:00Z"),
                "Wednesday 30 December, 14:00",
            ),
            (
                "2026-12-30T22:00:00Z",
                Some("2026-12-30T23:30:00Z"),
                "Wednesday 30 December, 23:00 – Thursday 31 December, 00:30",
            ),
        ] {
            let card = google(&Meeting::default(), |invitation, _| {
                invitation.starts = moment(starts);
                invitation.ends = ends.and_then(moment);
            });
            assert_eq!(card.when.as_deref(), Some(expected));
        }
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
                updated.when.as_deref(),
                updated.place.as_deref(),
                updated.notes,
                updated.answers,
                updated.answer,
                updated.current
            ),
            (
                Some("Wednesday 13 January 2027, 09:00 – 10:00"),
                Some("Studio 5"),
                vec!["The meeting changed after this message. Answer the newest invitation to it.".into()],
                None,
                None,
                false
            )
        );
        let was = Some("Tuesday 12 January 2027, 15:00 – 16:00");
        let at = Some("Studio 2, 14 Rue de la Lune, Paris");
        for cancelled in [
            google(&known(true), |_, _| ()),
            google(&Meeting::default(), |invitation, _| invitation.cancelled = true),
        ] {
            assert_eq!(
                (
                    cancelled.when.as_deref(),
                    cancelled.place.as_deref(),
                    cancelled.notes,
                    cancelled.answers,
                    cancelled.cancelled
                ),
                (was, at, vec!["This meeting is cancelled.".into()], None, true)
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
                Vec::<SharedString>::new()
            ]
        );
    }

    #[test]
    fn only_a_guest_can_answer() {
        let nobody = |invitation: &mut Invitation, _: &mut Envelope| invitation.organizer = None;
        for (card, why) in [
            (
                card(GOOGLE, "ada@elsewhere.example", &Meeting::default(), |_, _| ()),
                "None of your addresses is among the guests, so you can't answer it.",
            ),
            (
                card(GOOGLE, "marek@choir.example", &Meeting::default(), |_, _| ()),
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

    #[test]
    fn a_time_in_an_unknown_zone_is_said_to_be_as_written() {
        let card = google(&Meeting::default(), |invitation, _| {
            invitation.starts = moment("2027-01-12T14:00:00 Mars Standard Time");
            invitation.ends = moment("2027-01-12T15:30:00 Mars Standard Time");
        });
        assert_eq!(
            (card.when.as_deref(), card.notes),
            (
                Some("Tuesday 12 January 2027, 14:00 – 15:30"),
                vec![
                    "The time is as it was written: Merle doesn't know the time zone “Mars Standard Time”."
                        .into()
                ]
            )
        );
    }
}
