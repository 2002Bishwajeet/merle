//! The card over a message that invites to a meeting, changes or cancels one (docs/DESIGN.md, "Invitation"): what
//! it says, and the answer it sends (#825).

use std::time::{Duration, SystemTime};

use engine::{AccountId, Address, Attendance, Envelope, Identities, Identity, MessageId};
use gpui_kit::{Context, SharedString};
use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;
use mail_mime::{Every, Invitation, Moment, Repeats, Until, shown_address};
use mail_store::Meeting;

use crate::mail::Mail;
use crate::reasons::said;
use crate::texts::{in_a_row, listed, numbered, paragraph};
use crate::{compose, format};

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

/// How `answer` reads once it is given, and when the meeting `changed` since.
fn given(answer: Attendance, changed: bool) -> SharedString {
    match (answer, changed) {
        (Attendance::Accepted, false) => text!("meeting.accepted"),
        (Attendance::Accepted, true) => text!("meeting.accepted_before"),
        (Attendance::Tentative, false) => text!("meeting.answered_maybe"),
        (Attendance::Tentative, true) => text!("meeting.answered_maybe_before"),
        (Attendance::Declined, false) => text!("meeting.declined"),
        (Attendance::Declined, true) => text!("meeting.declined_before"),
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
            notes.push(text!("meeting.cancelled"));
        } else if changed.is_some() {
            notes.push(text!("meeting.changed"));
        }
        if let Some(Moment::Local { zone: Some(zone), .. }) = starts {
            notes.push(text!("meeting.unknown_zone", zone = zone));
        }
        if let Some((sender, organizer)) = other_sender {
            let (sender, organizer) = (address_of(sender), address_of(organizer));
            notes.push(text!(
                "meeting.not_by_organiser",
                sender = sender,
                organizer = organizer
            ));
        }
        let current = changed.is_none();
        let open = !cancelled && current;
        if let Some(refusal) = refusal.as_ref().filter(|_| open) {
            notes.push(refusal.clone());
        }
        let answers = organizer.filter(|_| open && refusal.is_none()).map(|organizer| {
            let to = address_of(organizer);
            let given = known
                .answer
                .map(|(answer, sequence)| (answer, sequence < invitation.sequence));
            let goes = match given {
                Some((_, false)) => text!("meeting.new_goes_to", address = to),
                _ => text!("meeting.goes_to", address = to),
            };
            match given {
                Some((answer, changed)) => paragraph(&[self::given(answer, changed), goes]).into(),
                None => goes,
            }
        });
        Card {
            title: invitation
                .title
                .clone()
                .map_or_else(|| text!("meeting.no_title"), Into::into),
            leaf: starts.as_ref().map(|starts| leaf(starts, zone)),
            when: starts
                .as_ref()
                .map(|starts| when(starts, ends.as_ref(), now, zone).into()),
            repeats: invitation.repeats.as_ref().filter(|_| current).map(repeats),
            place: place.clone().map(Into::into),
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

/// The identity of the user's the invitation is to.
fn guest<'i>(invitation: &Invitation, identities: &'i Identities) -> Option<&'i Identity> {
    let mut guests = invitation.guests.iter();
    guests.find_map(|guest| identities.with_email(&guest.email))
}

/// Why the user can't answer `invitation` as it stands.
fn refusal(invitation: &Invitation, identities: &Identities) -> Option<SharedString> {
    match &invitation.organizer {
        None => Some(text!("meeting.no_organiser")),
        Some(organizer) if identities.with_email(&organizer.email).is_some() => {
            Some(text!("meeting.you_organise"))
        }
        Some(_) if guest(invitation, identities).is_none() => Some(text!("meeting.not_a_guest")),
        Some(_) => None,
    }
}

/// "Organised by Marek Dvořák, 3 guests".
fn people(invitation: &Invitation) -> Option<SharedString> {
    let organizer = invitation.organizer.as_ref().map(|organizer| {
        let name = organizer.name.clone().unwrap_or_else(|| address_of(organizer));
        text!("meeting.organised_by", name = name)
    });
    let guests = match invitation.guests.len() {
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

fn address_of(person: &Address) -> String {
    shown_address(&Address {
        name: None,
        email: person.email.clone(),
    })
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
        let last = match ends {
            Some(Moment::Day(after)) => after.yesterday().ok().filter(|last| last > first),
            _ => None,
        };
        return match last {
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
    let identities = mail
        .identities(account)
        .ok_or(text!("meeting.refused.account_gone"))?;
    let guest = guest(invitation, identities).ok_or(text!("meeting.refused.not_a_guest"))?;
    let original = mail
        .store()
        .message(id)
        .map_err(said)?
        .map_or_default(|message| message.envelope);
    let now = SystemTime::now();
    let mut reply = mail_mime::Draft::attendance(invitation, &original, encrypted, guest, answer, now)
        .ok_or(text!("meeting.refused.no_organiser"))?;
    let calendar = reply
        .attachments
        .pop()
        .ok_or(text!("meeting.refused.no_answer"))?;
    let mut draft = compose::local_draft(mail.new_draft_id(), account, None, reply);
    if encrypted {
        let keys = mail.key_status(&draft.from.email, &draft.to);
        if !keys.encrypts || !keys.missing.is_empty() {
            return Err(text!("meeting.refused.no_key").into());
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
            assert_eq!(said(every, until), words);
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
