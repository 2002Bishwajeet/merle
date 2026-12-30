//! The card over a message that invites to a meeting, changes or cancels one (docs/DESIGN.md, "Invitation"): what
//! it says, in the language in use (#825).

use std::time::SystemTime;

use engine::{Attendance, Envelope, Identities};
use gpui_kit::SharedString;
use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;
use mail_mime::{Every, Invitation, Moment, Repeats, Until};
use mail_service::meeting::{self, Answers, Given, Note, People, Refusal, last_day};
use mail_store::Meeting;

use crate::format;
use crate::texts::{in_a_row, listed, numbered, paragraph};

/// The answers offered, with what the ids of their buttons name them by.
pub(crate) const ANSWERS: [(Attendance, &str); 3] = [
    (Attendance::Accepted, "accept"),
    (Attendance::Tentative, "maybe"),
    (Attendance::Declined, "decline"),
];

pub(crate) fn answer_label(answer: Attendance) -> SharedString {
    match answer {
        Attendance::Accepted => text!("meeting.accept"),
        Attendance::Tentative => text!("meeting.maybe"),
        Attendance::Declined => text!("meeting.decline"),
    }
}

fn given(given: Given) -> SharedString {
    match (given.answer, given.changed) {
        (Attendance::Accepted, false) => text!("meeting.accepted"),
        (Attendance::Accepted, true) => text!("meeting.accepted_before"),
        (Attendance::Tentative, false) => text!("meeting.answered_maybe"),
        (Attendance::Tentative, true) => text!("meeting.answered_maybe_before"),
        (Attendance::Declined, false) => text!("meeting.declined"),
        (Attendance::Declined, true) => text!("meeting.declined_before"),
    }
}

/// "You accepted. A new answer goes to marek@choir.example".
fn answers(answers: &Answers) -> SharedString {
    let goes = match answers.anew() {
        true => text!("meeting.new_goes_to", address = answers.to),
        false => text!("meeting.goes_to", address = answers.to),
    };
    match answers.given {
        Some(answer) => paragraph(&[given(answer), goes]).into(),
        None => goes,
    }
}

fn note(note: &Note) -> SharedString {
    match note {
        Note::Cancelled => text!("meeting.cancelled"),
        Note::Changed => text!("meeting.changed"),
        Note::UnknownZone(zone) => text!("meeting.unknown_zone", zone = zone),
        Note::NotByOrganizer { sender, organizer } => {
            text!("meeting.not_by_organiser", sender = sender, organizer = organizer)
        }
        Note::Refused(Refusal::NoOrganizer) => text!("meeting.no_organiser"),
        Note::Refused(Refusal::YouOrganise) => text!("meeting.you_organise"),
        Note::Refused(Refusal::NotAGuest) => text!("meeting.not_a_guest"),
    }
}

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
            title: card.title.0.map_or_else(|| text!("meeting.no_title"), Into::into),
            leaf: starts.map(|starts| leaf(starts, zone)),
            when: starts.map(|starts| when(starts, card.ends.as_ref(), now, zone).into()),
            repeats: card.repeats.as_ref().map(repeats),
            place: card.place.map(Into::into),
            people: card.people.and_then(people),
            cancelled: card.cancelled,
            current: card.current,
            notes: card.notes.iter().map(note).collect(),
            answer: card.answer,
            answers: card.answers.as_ref().map(answers),
        }
    }
}

/// "Organised by Marek Dvořák, 3 guests".
fn people(people: People) -> Option<SharedString> {
    let organizer = people
        .organizer
        .map(|name| text!("meeting.organised_by", name = name));
    let guests = match people.guests {
        0 => None,
        count => Some(plural!("meeting.guests", count)),
    };
    listed(organizer.into_iter().chain(guests))
}

/// "Every 2 weeks on Monday and Wednesday, until 29 June 2027".
fn repeats(repeats: &Repeats) -> SharedString {
    let count = |count: u32| usize::try_from(count).unwrap_or(usize::MAX);
    let name = |day: Weekday| numbered("date.weekday", day.to_monday_one_offset());
    let every = match &repeats.every {
        Every::Somehow => text!("repeat.somehow"),
        &Every::Days(days) => plural!("repeat.days", count(days)),
        Every::WorkingDay => text!("repeat.working_day"),
        Every::Weeks(weeks, days) if days.is_empty() => plural!("repeat.weeks", count(*weeks)),
        Every::Weeks(weeks, days) => {
            let days: Vec<_> = days.iter().map(|&day| name(day)).collect();
            plural!("repeat.weeks_on", count(*weeks), days = in_a_row(&days))
        }
        &Every::Months(months, None) => plural!("repeat.months", count(months)),
        &Every::Months(months, Some((nth, day))) => {
            let weekday = name(day);
            let day = match nth {
                1 => text!("repeat.first", weekday = weekday),
                2 => text!("repeat.second", weekday = weekday),
                3 => text!("repeat.third", weekday = weekday),
                4 => text!("repeat.fourth", weekday = weekday),
                5 => text!("repeat.fifth", weekday = weekday),
                _ => text!("repeat.last", weekday = weekday),
            };
            plural!("repeat.months_on", count(months), day = day)
        }
        &Every::Years(years) => plural!("repeat.years", count(years)),
    };
    match repeats.until {
        None => every,
        Some(Until::Times(times)) => plural!("repeat.times", count(times), repeat = every),
        Some(Until::Day(day)) => {
            text!(
                "repeat.until",
                repeat = every,
                date = format::long_date(day, false)
            )
        }
    }
}

/// "Tuesday 12 January, 15:00 – 16:00", with the second day when it ends on another.
fn when(starts: &Moment, ends: Option<&Moment>, now: SystemTime, zone: &TimeZone) -> String {
    let day = |date: Date| format::day(date, now, zone);
    let span = |from: &str, to: &str| text!("date.span", from = from, to = to).to_string();
    let day_time = |at: DateTime| {
        let time = format::clock_time(at.time());
        text!("date.day_time", day = day(at.date()), time = time).to_string()
    };
    if let Moment::Day(first) = starts {
        return match last_day(*first, ends) {
            Some(last) => span(&day(*first), &day(last)),
            None => text!("date.all_day", day = day(*first)).into(),
        };
    }
    let from = clock(starts, zone);
    let to = ends
        .filter(|ends| !matches!(ends, Moment::Day(_)))
        .map(|ends| clock(ends, zone))
        .filter(|to| *to > from);
    match to {
        Some(to) if to.date() == from.date() => span(&day_time(from), &format::clock_time(to.time())),
        Some(to) => span(&day_time(from), &day_time(to)),
        None => day_time(from),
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
    use crate::texts::tests::in_the_test_language;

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
    fn a_repeat_is_said_in_words() {
        use Weekday::{Friday, Monday, Saturday, Tuesday, Wednesday};

        let until = |year, month, day| Some(Until::Day(jiff::civil::date(year, month, day)));
        let said = |every, until| repeats(&Repeats { every, until });
        for (every, until, words) in [
            (Every::Days(1), None, "Every day"),
            (Every::Days(1), Some(Until::Times(5)), "Every day, 5 times"),
            (Every::Days(2), Some(Until::Times(1)), "Every 2 days, once"),
            (Every::Weeks(1, Vec::new()), None, "Every week"),
            (Every::WorkingDay, None, "Every weekday"),
            (
                Every::Weeks(3, vec![Monday, Wednesday, Saturday]),
                until(2027, 3, 3),
                "Every 3 weeks on Monday, Wednesday and Saturday, until 3 March 2027",
            ),
            (
                Every::Weeks(1, vec![Monday, Friday]),
                None,
                "Every week on Monday and Friday",
            ),
            (Every::Somehow, None, "Repeats"),
            (
                Every::Months(1, Some((2, Tuesday))),
                None,
                "Every month on the second Tuesday",
            ),
            (
                Every::Months(1, Some((-1, Friday))),
                None,
                "Every month on the last Friday",
            ),
            (Every::Months(6, None), None, "Every 6 months"),
            (Every::Years(1), None, "Every year"),
        ] {
            let repeat = Repeats { every, until };
            assert_eq!((&*repeats(&repeat), &*repeat.to_string()), (words, words));
        }
        in_the_test_language();
        let long = said(Every::Weeks(1, vec![Monday, Friday]), until(2027, 3, 3));
        assert!(long.starts_with('[') && !long.contains("Monday"), "{long}");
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
    fn what_a_card_says_is_told_in_the_language_in_use() {
        let notes = [
            Note::Cancelled,
            Note::Changed,
            Note::UnknownZone("Mars Standard Time".into()),
            Note::NotByOrganizer {
                sender: "eve@example.net".into(),
                organizer: "marek@choir.example".into(),
            },
            Note::Refused(Refusal::NoOrganizer),
            Note::Refused(Refusal::YouOrganise),
            Note::Refused(Refusal::NotAGuest),
        ];
        let given = [Attendance::Accepted, Attendance::Tentative, Attendance::Declined]
            .into_iter()
            .flat_map(|answer| [false, true].map(|changed| Some(Given { answer, changed })));
        let offered: Vec<_> = given
            .chain([None])
            .map(|given| Answers {
                given,
                to: "marek@choir.example".into(),
            })
            .collect();
        let invited = [(Some("Marek"), 3), (Some("Marek"), 0), (None, 1)].map(|(organizer, guests)| People {
            organizer: organizer.map(Into::into),
            guests,
        });
        let untitled = |invitation: &mut Invitation, _: &mut Envelope| invitation.title = None;
        let told = || -> Vec<(String, String)> {
            let notes = notes.iter().map(|said| (said.to_string(), note(said)));
            let offered = offered.iter().map(|said| (said.to_string(), answers(said)));
            let invited = invited
                .iter()
                .map(|said| (said.to_string(), people(said.clone()).unwrap_or_default()));
            let title = (
                meeting::Title(None).to_string(),
                google(&Meeting::default(), untitled).title,
            );
            let all = notes.chain(offered).chain(invited).chain([title]);
            all.map(|(english, told)| (english, told.into())).collect()
        };
        for (english, told) in told() {
            assert_eq!(told, english);
        }
        in_the_test_language();
        for (english, told) in told() {
            assert!(told.starts_with('[') && told != english, "{told}");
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
