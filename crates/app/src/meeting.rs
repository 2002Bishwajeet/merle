//! The card over a message that invites to a meeting, changes or cancels one (docs/DESIGN.md, "Invitation"): what
//! it says (#825).

use std::time::SystemTime;

use engine::{Attendance, Envelope, Identities};
use gpui_kit::SharedString;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use mail_mime::{Invitation, Moment};
use mail_service::meeting;
use mail_store::Meeting;

use crate::format;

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
        let card = meeting::Card::new(invitation, envelope, identities, known);
        let starts = card.starts.as_ref();
        Card {
            title: card.title.into(),
            leaf: starts.map(|starts| leaf(starts, zone)),
            when: starts.map(|starts| when(starts, card.ends.as_ref(), now, zone).into()),
            repeats: card.repeats.map(Into::into),
            place: card.place.map(Into::into),
            people: card.people.map(Into::into),
            cancelled: card.cancelled,
            current: card.current,
            notes: card.notes.into_iter().map(Into::into).collect(),
            answer: card.answer,
            answers: card.answers.map(Into::into),
        }
    }
}

/// "Tuesday 12 January, 15:00 – 16:00", with the second day when it ends on another.
fn when(starts: &Moment, ends: Option<&Moment>, now: SystemTime, zone: &TimeZone) -> String {
    let day = |date: Date| format::day(date, now, zone);
    if let Moment::Day(first) = starts {
        return match meeting::last_day(*first, ends) {
            Some(last) => format!("{} – {}", day(*first), day(last)),
            None => format!("{}, all day", day(*first)),
        };
    }
    let from = clock(starts, zone);
    let to = ends
        .filter(|ends| !matches!(ends, Moment::Day(_)))
        .map(|ends| clock(ends, zone))
        .filter(|to| *to > from);
    let time = |at: DateTime| format::clock_time(at.time());
    let start = format!("{}, {}", day(from.date()), time(from));
    match to {
        Some(to) if to.date() == from.date() => format!("{start} – {}", time(to)),
        Some(to) => format!("{start} – {}, {}", day(to.date()), time(to)),
        None => start,
    }
}

fn leaf(starts: &Moment, zone: &TimeZone) -> (SharedString, SharedString) {
    let date = clock(starts, zone).date();
    (format::short_month(date), date.day().to_string().into())
}

/// What a clock in `zone` shows at `moment`.
fn clock(moment: &Moment, zone: &TimeZone) -> DateTime {
    match moment {
        Moment::Day(day) => day.to_datetime(jiff::civil::Time::midnight()),
        Moment::At(at) => at.to_zoned_datetime(zone.clone()).datetime(),
        Moment::Local { at, .. } => *at,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use engine::Identity;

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
