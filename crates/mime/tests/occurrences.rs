//! When the events of a calendar are on. The feed, the rule forms, the series across a clock change, the unreadable
//! event, the end of the calendar and the many daily events are Overlook's (`ics_subscription.rs`, MIT), see
//! THIRD_PARTY_NOTICES.md.

use std::time::Instant;

use engine::{Address, Attendance};
use jiff::civil::date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp};
use mail_mime::{Alarm, Event, EventState, Guest, Moment, Occurrence, Occurrences, occurrences, parse};
use proptest::prelude::*;

const LIMIT: usize = 1000;

fn ts(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn at(text: &str) -> Moment {
    text.parse().unwrap()
}

/// A calendar with an event of each of `events`, which are its lines.
fn calendar(events: &[&str]) -> String {
    let events: String = events
        .iter()
        .map(|lines| {
            format!(
                "BEGIN:VEVENT\r\n{}\r\nEND:VEVENT\r\n",
                lines.replace('\n', "\r\n")
            )
        })
        .collect();
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n")
}

/// What is on from one day to another in Paris.
fn on(text: &str, from: &str, to: &str) -> Occurrences {
    let paris = TimeZone::get("Europe/Paris").unwrap();
    let midnight = |day: &str| {
        let day: jiff::civil::Date = day.parse().unwrap();
        day.at(0, 0, 0, 0)
            .to_zoned_datetime(paris.clone())
            .unwrap()
            .timestamp()
    };
    occurrences(text, midnight(from), midnight(to), &paris, LIMIT)
}

fn starts(found: &Occurrences) -> Vec<String> {
    found.list.iter().map(|on| on.starts.to_string()).collect()
}

/// The title of what is on and when it starts.
fn titled(found: &Occurrences) -> Vec<(&str, String)> {
    let title = |event: usize| found.events[event].title.as_deref().unwrap_or_default();
    found
        .list
        .iter()
        .map(|on| (title(on.event), on.starts.to_string()))
        .collect()
}

/// The days and times `listed` in rfc5545.tsv.
fn times(listed: &str) -> Vec<String> {
    let (mut month, mut day) = ("", String::new());
    let mut found = Vec::new();
    let mut words = listed.split(' ').peekable();
    while let Some(word) = words.next() {
        if word.len() == 7 {
            month = word;
        } else if word.contains(':') {
            found.push(format!("{day}T{word}"));
        } else {
            let (first, last) = word.split_once('-').unwrap_or((word, word));
            for number in first.parse::<u8>().unwrap()..=last.parse().unwrap() {
                day = format!("{month}-{number:02}");
                if !words.peek().is_some_and(|next| next.contains(':')) {
                    found.push(format!("{day}T09:00"));
                }
            }
        }
    }
    found
}

/// When what is `found` starts, as the clocks of `zone` and `form` tell it.
fn clocks(found: &Occurrences, zone: &str, form: &str) -> Vec<String> {
    let there = TimeZone::get(zone).unwrap();
    let start = |on: &Occurrence| match on.starts {
        Moment::At(at) => at.to_zoned_datetime(there.clone()).strftime(form).to_string(),
        _ => panic!("{zone} is known"),
    };
    found.list.iter().map(start).collect()
}

#[test]
fn the_examples_of_rfc_5545_give_the_listed_dates() {
    let examples = include_str!("recurrence/rfc5545.tsv");
    let mut read = 0;
    for example in examples.lines().filter(|line| !line.starts_with('#')) {
        let [first, lines, listed] = example.split('\t').collect::<Vec<_>>()[..] else {
            panic!("three columns: {example}");
        };
        let event = format!(
            "DTSTART;TZID=America/New_York:{first}T090000\n{}",
            lines.replace(' ', "\n")
        );
        let (expected, limit) = match listed.strip_suffix(" ...") {
            Some(begun) => (times(begun), times(begun).len()),
            None => (times(listed), LIMIT),
        };
        let window = (ts("1996-01-01T00:00:00Z"), ts("2010-01-01T00:00:00Z"));
        let found = occurrences(&calendar(&[&event]), window.0, window.1, &TimeZone::UTC, limit);
        let starts = clocks(&found, "America/New_York", "%Y-%m-%dT%H:%M");
        assert_eq!(starts, expected, "{first} {lines}");
        read += 1;
    }
    assert_eq!(read, 42);
}

#[test]
fn cases_made_with_dateutil_agree() {
    let cases = include_str!("recurrence/cases.tsv");
    let mut read = 0;
    for case in cases.lines().filter(|line| !line.starts_with('#')) {
        let [title, zone, start, rule, from, to, expected] = case.split('\t').collect::<Vec<_>>()[..] else {
            panic!("seven columns: {case}");
        };
        let text = calendar(&[&format!("DTSTART;TZID={zone}:{start}\nRRULE:{rule}")]);
        let found = occurrences(&text, ts(from), ts(to), &TimeZone::UTC, LIMIT);
        let starts = clocks(&found, zone, "%Y-%m-%dT%H:%M%:z").join(" ");
        assert_eq!(starts, expected, "{title}");
        read += 1;
    }
    assert!(read > 20, "{read} cases");
}

#[test]
fn excluded_dates_are_left_out_by_date_and_by_time() {
    let daily = |excluded: &str| {
        let text = calendar(&[&format!(
            "UID:a\nDTSTART;TZID=Europe/Paris:20270112T150000\nRRULE:FREQ=DAILY;COUNT=5\n{excluded}"
        )]);
        starts(&on(&text, "2027-01-01", "2027-02-01"))
    };
    let left = [
        "2027-01-12T14:00:00Z",
        "2027-01-14T14:00:00Z",
        "2027-01-16T14:00:00Z",
    ];
    for excluded in [
        "EXDATE;TZID=Europe/Paris:20270113T150000,20270115T150000",
        "EXDATE:20270113T140000Z\nEXDATE;TZID=America/New_York:20270115T090000",
        "EXDATE;VALUE=DATE:20270113,20270115",
        "EXDATE;VALUE=DATE:20270113\nEXDATE;TZID=Europe/Paris:20270115T150000",
    ] {
        assert_eq!(daily(excluded), left, "{excluded}");
    }
    assert_eq!(daily("EXDATE;TZID=Europe/Paris:20270113T160000").len(), 5);

    let days = "UID:a\nDTSTART;VALUE=DATE:20270112\nRRULE:FREQ=DAILY;COUNT=4\n\
         EXDATE;VALUE=DATE:20270113\nEXDATE:20270115T000000Z";
    let found = on(&calendar(&[days]), "2027-01-01", "2027-02-01");
    assert_eq!(starts(&found), ["2027-01-12", "2027-01-14"]);
}

#[test]
fn added_dates_join_the_series() {
    let text = calendar(&[
        "UID:a\nDTSTART;TZID=Europe/Paris:20270112T150000\nDTEND;TZID=Europe/Paris:20270112T160000\n\
         RRULE:FREQ=WEEKLY;COUNT=2\n\
         RDATE;TZID=Europe/Paris:20270114T090000,20270112T150000\n\
         RDATE;VALUE=PERIOD:20270115T080000Z/20270115T083000Z,20270116T080000Z/PT3H",
        "UID:b\nDTSTART;VALUE=DATE:20270113\nRDATE;VALUE=DATE:20270118",
    ]);
    let found = on(&text, "2027-01-01", "2027-02-01");
    let times: Vec<_> = found
        .list
        .iter()
        .map(|on| (on.starts.to_string(), on.ends.to_string()))
        .collect();
    let expected = [
        ("2027-01-12T14:00:00Z", "2027-01-12T15:00:00Z"),
        ("2027-01-13", "2027-01-14"),
        ("2027-01-14T08:00:00Z", "2027-01-14T09:00:00Z"),
        ("2027-01-15T08:00:00Z", "2027-01-15T08:30:00Z"),
        ("2027-01-16T08:00:00Z", "2027-01-16T11:00:00Z"),
        ("2027-01-18", "2027-01-19"),
        ("2027-01-19T14:00:00Z", "2027-01-19T15:00:00Z"),
    ];
    assert_eq!(times, expected.map(|(starts, ends)| (starts.into(), ends.into())));
    assert!(
        found
            .list
            .iter()
            .all(|on| on.planned.as_ref() == Some(&on.starts))
    );
}

#[test]
fn a_moved_and_a_cancelled_occurrence_say_so() {
    let text = calendar(&[
        "UID:series-dst\nSUMMARY:Morning standup\nDTSTART;TZID=America/Denver:20260307T090000\nDURATION:PT30M\n\
         RRULE:FREQ=DAILY;COUNT=4\nEXDATE;TZID=America/Denver:20260309T090000\n\
         RDATE;TZID=America/Denver:20260312T100000",
        "UID:series-dst\nSUMMARY:Morning standup (moved)\nRECURRENCE-ID;TZID=America/Denver:20260308T090000\n\
         DTSTART;TZID=America/Denver:20260308T110000\nDURATION:PT45M",
        "UID:series-dst\nRECURRENCE-ID:20260310T150000Z\nSTATUS:CANCELLED",
    ]);
    let found = on(&text, "2026-03-01", "2026-03-20");
    assert_eq!(
        titled(&found),
        [
            ("Morning standup", "2026-03-07T16:00:00Z".to_owned()),
            ("Morning standup (moved)", "2026-03-08T17:00:00Z".to_owned()),
            ("Morning standup", "2026-03-10T15:00:00Z".to_owned()),
            ("Morning standup", "2026-03-12T16:00:00Z".to_owned()),
        ]
    );
    let states: Vec<_> = found.list.iter().map(|on| found.events[on.event].state).collect();
    let confirmed = EventState::Confirmed;
    assert_eq!(states, [confirmed, confirmed, EventState::Cancelled, confirmed]);
    let moved = &found.list[1];
    assert_eq!(
        (moved.planned.clone(), moved.ends.clone()),
        (Some(at("2026-03-08T15:00:00Z")), at("2026-03-08T17:45:00Z"))
    );
    assert_eq!(found.list[2].ends, at("2026-03-10T15:30:00Z"));

    let days = calendar(&[
        "UID:a\nDTSTART;VALUE=DATE:20270112\nRRULE:FREQ=DAILY;COUNT=2",
        "UID:a\nSUMMARY:Moved\nRECURRENCE-ID:20270113T000000Z\nDTSTART;VALUE=DATE:20270120",
    ]);
    let found = on(&days, "2027-01-01", "2027-02-01");
    assert_eq!(
        titled(&found),
        [("", "2027-01-12".to_owned()), ("Moved", "2027-01-20".to_owned())]
    );
}

#[test]
fn this_and_future_changes_the_rest_of_the_series() {
    let series = "UID:a\nSUMMARY:Early\nDTSTART;TZID=Europe/Paris:20270322T090000\nDURATION:PT1H\n\
         RRULE:FREQ=WEEKLY;COUNT=5";
    let from = |lines: &str| {
        let later =
            format!("UID:a\nRECURRENCE-ID;RANGE=THISANDFUTURE;TZID=Europe/Paris:20270329T090000\n{lines}");
        let one =
            "UID:a\nSUMMARY:Once\nRECURRENCE-ID;TZID=Europe/Paris:20270412T090000\nDTSTART:20270412T120000Z";
        calendar(&[one, &later, series])
    };
    let expected = [
        ("Early", "2027-03-22T08:00:00Z"),
        ("Late", "2027-03-30T09:30:00Z"),
        ("Late", "2027-04-06T09:30:00Z"),
        ("Once", "2027-04-12T12:00:00Z"),
        ("Late", "2027-04-20T09:30:00Z"),
    ];
    for start in [
        "DTSTART;TZID=Europe/Paris:20270330T113000",
        "DTSTART:20270330T093000Z",
    ] {
        let text = from(&format!("SUMMARY:Late\n{start}\nDURATION:PT2H"));
        let found = on(&text, "2027-03-01", "2027-06-01");
        assert_eq!(
            titled(&found),
            expected.map(|(title, at)| (title, at.to_owned())),
            "{start}"
        );
        assert_eq!(found.list[4].ends, at("2027-04-20T11:30:00Z"));
        assert_eq!(found.list[4].planned, Some(at("2027-04-19T07:00:00Z")));

        // The window has neither the time that was changed nor the planned one.
        let found = on(&text, "2027-04-20", "2027-04-21");
        assert_eq!(
            titled(&found),
            [("Late", "2027-04-20T09:30:00Z".to_owned())],
            "{start}"
        );
    }
    let found = on(
        &from("SUMMARY:Off site\nDTSTART;VALUE=DATE:20270330"),
        "2027-04-13",
        "2027-06-01",
    );
    assert_eq!(titled(&found), [("Off site", "2027-04-20".to_owned())]);
}

#[test]
fn an_occurrence_moved_into_the_window_from_outside_is_in_it() {
    let text = |planned: &str, starts: &str| {
        let moved = format!("UID:a\nSUMMARY:Moved\nRECURRENCE-ID:{planned}\nDTSTART:{starts}");
        calendar(&["UID:a\nDTSTART:20270105T090000Z\nRRULE:FREQ=WEEKLY", &moved])
    };
    let week = |text: &str| titled_owned(&on(text, "2027-02-01", "2027-02-08"));
    let planned = (String::new(), "2027-02-02T09:00:00Z".to_owned());
    let moved = ("Moved".to_owned(), "2027-02-04T10:00:00Z".to_owned());
    for outside in ["20270112T090000Z", "20270601T090000Z"] {
        let expected = [planned.clone(), moved.clone()];
        assert_eq!(week(&text(outside, "20270204T100000Z")), expected, "{outside}");
    }
    assert!(week(&text("20270202T090000Z", "20270601T100000Z")).is_empty());
}

fn titled_owned(found: &Occurrences) -> Vec<(String, String)> {
    let titled = titled(found).into_iter();
    titled.map(|(title, at)| (title.to_owned(), at)).collect()
}

#[test]
fn zones_resolve_as_an_invitations_do() {
    let described = |id: &str| {
        format!(
            "BEGIN:VTIMEZONE\r\nTZID:{id}\r\n\
             BEGIN:STANDARD\r\nDTSTART:16010101T030000\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\n\
             BEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\r\nEND:DAYLIGHT\r\n\
             END:VTIMEZONE\r\n"
        )
    };
    let outlook = "W. Europe Standard Time";
    let apple = "/apple.com/20050126_1/Europe/Berlin";
    for (zone, id, first, second) in [
        (
            String::new(),
            "Mars Standard Time",
            "2027-03-22T09:00:00 Mars Standard Time",
            "2027-03-29T09:00:00 Mars Standard Time",
        ),
        (
            String::new(),
            outlook,
            "2027-03-22T09:00:00 W. Europe Standard Time",
            "2027-03-29T09:00:00 W. Europe Standard Time",
        ),
        (
            described(outlook),
            outlook,
            "2027-03-22T08:00:00Z",
            "2027-03-29T07:00:00Z",
        ),
        (
            described(apple),
            apple,
            "2027-03-22T08:00:00Z",
            "2027-03-29T07:00:00Z",
        ),
        (
            described("Asia/Tokyo"),
            "Asia/Tokyo",
            "2027-03-22T00:00:00Z",
            "2027-03-29T00:00:00Z",
        ),
    ] {
        let event = format!(
            "UID:a\nDTSTART;TZID=\"{id}\":20270322T090000\nDTEND;TZID=\"{id}\":20270322T100000\nRRULE:FREQ=WEEKLY;COUNT=2"
        );
        let text = calendar(&[&event]).replace("VERSION:2.0\r\n", &format!("METHOD:REQUEST\r\n{zone}"));
        let found = on(&text, "2027-03-01", "2027-06-01");
        assert_eq!(starts(&found), [first, second], "{id}");

        let mail = format!("Content-Type: text/calendar; method=REQUEST\r\n\r\n{text}");
        let invitation = parse(mail.as_bytes()).invitation.unwrap();
        let event = &found.events[0];
        assert_eq!(
            (invitation.starts, invitation.ends),
            (Some(event.starts.clone()), Some(event.ends.clone())),
            "{id}"
        );
        assert_eq!(event.zone.as_deref(), Some(id));
    }
}

#[test]
fn an_event_says_all_that_a_calendar_shows() {
    let feed = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Apple Inc.//macOS 15.0//EN\r\n\
        BEGIN:VEVENT\r\nUID:apple-1@icloud.example\r\nSUMMARY:Soccer practice\r\nLOCATION:Field\\; North\r\n\
        DESCRIPTION:Bring cleats\\nWater\r\n  bottle\r\n\
        DTSTART;TZID=America/Denver:20261014T160000\r\nDTEND;TZID=America/Denver:20261014T173000\r\n\
        ORGANIZER;CN=Ada:mailto:ada@example.org\r\nSTATUS:TENTATIVE\r\n\
        ATTENDEE;CN=Grace;PARTSTAT=ACCEPTED:mailto:grace@example.org\r\n\
        ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:alan@example.org\r\n\
        ATTENDEE;CUTYPE=ROOM;PARTSTAT=ACCEPTED:mailto:room@example.org\r\n\
        BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:Reminder\r\nEND:VALARM\r\n\
        BEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER;RELATED=END:P1D\r\nEND:VALARM\r\n\
        BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;VALUE=DATE-TIME:20261014T120000Z\r\nEND:VALARM\r\n\
        BEGIN:VALARM\r\nACTION:NONE\r\nTRIGGER;VALUE=DATE-TIME:19760401T005545Z\r\nEND:VALARM\r\n\
        END:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:apple-allday@icloud.example\r\nSUMMARY:Fall break\r\n\
        DTSTART;VALUE=DATE:20261015\r\nDTEND;VALUE=DATE:20261017\r\nEND:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:broken\r\nDTSTART:not-a-date\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let found = on(feed, "2026-10-01", "2026-11-01");
    let person = |name: Option<&str>, email: &str| Address {
        name: name.map(str::to_owned),
        email: email.into(),
    };
    let practice = Event {
        uid: "apple-1@icloud.example".into(),
        occurrence: None,
        starts: at("2026-10-14T22:00:00Z"),
        ends: at("2026-10-14T23:30:00Z"),
        zone: Some("America/Denver".into()),
        title: Some("Soccer practice".into()),
        place: Some("Field; North".into()),
        notes: Some("Bring cleats\nWater bottle".into()),
        organizer: Some(person(Some("Ada"), "ada@example.org")),
        guests: vec![
            Guest {
                address: person(Some("Grace"), "grace@example.org"),
                answer: Some(Attendance::Accepted),
            },
            Guest {
                address: person(None, "alan@example.org"),
                answer: None,
            },
        ],
        alarms: vec![
            Alarm::Start(SignedDuration::from_mins(-15)),
            Alarm::End(SignedDuration::from_hours(24)),
            Alarm::At(ts("2026-10-14T12:00:00Z")),
        ],
        state: EventState::Tentative,
    };
    let holidays = Event {
        uid: "apple-allday@icloud.example".into(),
        occurrence: None,
        starts: Moment::Day(date(2026, 10, 15)),
        ends: Moment::Day(date(2026, 10, 17)),
        zone: None,
        title: Some("Fall break".into()),
        place: None,
        notes: None,
        organizer: None,
        guests: Vec::new(),
        alarms: Vec::new(),
        state: EventState::Confirmed,
    };
    assert_eq!(found.events, [practice, holidays]);
    assert_eq!(starts(&found), ["2026-10-14T22:00:00Z", "2026-10-15"]);
    assert!(found.list.iter().all(|on| on.planned.is_none()));
}

#[test]
fn an_event_is_on_until_it_ends() {
    let text = calendar(&[
        "SUMMARY:Party\nDTSTART;TZID=Europe/Paris:20270131T220000\nDTEND;TZID=Europe/Paris:20270201T020000",
        "SUMMARY:Over\nDTSTART;TZID=Europe/Paris:20270131T220000\nDTEND;TZID=Europe/Paris:20270201T000000",
        "SUMMARY:Holidays\nDTSTART;VALUE=DATE:20270111\nDURATION:P2W\nRRULE:FREQ=MONTHLY;INTERVAL=6",
        "SUMMARY:Trip\nDTSTART;VALUE=DATE:20270125\nDTEND;VALUE=DATE:20270202\nRRULE:FREQ=YEARLY",
        "SUMMARY:Bell\nDTSTART;TZID=Europe/Paris:20270201T000000",
        "SUMMARY:Next\nDTSTART;TZID=Europe/Paris:20270202T000000",
    ]);
    let found = on(&text, "2027-02-01", "2027-02-02");
    let titles: Vec<_> = titled(&found).into_iter().map(|(title, _)| title).collect();
    assert_eq!(titles, ["Trip", "Party", "Bell"]);
}

#[test]
fn days_of_a_duration_keep_the_time_over_a_clock_change_and_hours_do_not() {
    let text = |lasts: &str| {
        calendar(&[&format!(
            "DTSTART;TZID=Europe/Paris:20270327T120000\nDURATION:{lasts}\nRRULE:FREQ=DAILY;COUNT=1"
        )])
    };
    for (lasts, ends) in [("P1D", "2027-03-28T10:00:00Z"), ("PT24H", "2027-03-28T11:00:00Z")] {
        let found = on(&text(lasts), "2027-03-01", "2027-04-01");
        assert_eq!(found.list[0].ends, at(ends), "{lasts}");
    }
}

#[test]
fn a_rule_ends_on_the_day_it_says() {
    for (start, until) in [
        ("DTSTART;TZID=Europe/Paris:20270112T150000", "20270114"),
        ("DTSTART;TZID=Europe/Paris:20270112T150000", "20270114T150000"),
        ("DTSTART:20270112T150000", "20270114T150000Z"),
        (
            "DTSTART;TZID=W. Europe Standard Time:20270112T150000",
            "20270114T140000Z",
        ),
        ("DTSTART;VALUE=DATE:20270112", "20270114"),
        ("DTSTART;VALUE=DATE:20270112", "20270114T230000Z"),
    ] {
        let text = calendar(&[&format!("{start}\nRRULE:FREQ=DAILY;UNTIL={until}")]);
        assert_eq!(
            on(&text, "2027-01-01", "2027-02-01").list.len(),
            3,
            "{start} {until}"
        );
    }
}

#[test]
fn the_same_text_follows_the_reader_to_another_zone() {
    let text = calendar(&["DTSTART;VALUE=DATE:20270112", "DTSTART:20270112T230000"]);
    let window = (ts("2027-01-12T15:00:00Z"), ts("2027-01-13T15:00:00Z"));
    let starts_in = |zone: &str| {
        let zone = TimeZone::get(zone).unwrap();
        starts(&occurrences(&text, window.0, window.1, &zone, LIMIT))
    };
    assert_eq!(starts_in("Asia/Tokyo"), Vec::<String>::new());
    assert_eq!(starts_in("UTC"), ["2027-01-12", "2027-01-12T23:00:00"]);
}

#[test]
fn an_event_without_an_end_that_can_be_read_is_kept() {
    let text = calendar(&[
        "UID:a\nDTSTART:20270112T090000Z\nDTEND:20270112T100000Z\nRRULE:FREQ=DAILY;COUNT=2",
        "UID:a\nRECURRENCE-ID:20270113T090000Z\nDTSTART:20270113T110000Z\nDTEND:",
        "UID:b\nDTSTART:20270114T090000Z\nDTEND:not-a-date",
        "UID:c\nDTSTART:20270115T090000Z\nDTEND:not-a-date\nDURATION:PT1H",
    ]);
    let found = on(&text, "2027-01-01", "2027-02-01");
    let times: Vec<_> = found
        .list
        .iter()
        .map(|on| (on.starts.clone(), on.ends.clone()))
        .collect();
    assert_eq!(
        times,
        [
            (at("2027-01-12T09:00:00Z"), at("2027-01-12T10:00:00Z")),
            (at("2027-01-13T11:00:00Z"), at("2027-01-13T11:00:00Z")),
            (at("2027-01-14T09:00:00Z"), at("2027-01-14T09:00:00Z")),
            (at("2027-01-15T09:00:00Z"), at("2027-01-15T10:00:00Z")),
        ]
    );
}

const EVERY_SECOND: &str = "UID:a\nDTSTART:19700101T000000Z\nRRULE:FREQ=SECONDLY";

#[test]
fn perf_an_every_second_rule_is_refused_within_10_ms() {
    let text = calendar(&[EVERY_SECOND]);
    let (from, to) = (ts("2026-12-01T00:00:00Z"), ts("2027-01-01T00:00:00Z"));
    let begun = Instant::now();
    let found = occurrences(&text, from, to, &TimeZone::UTC, LIMIT);
    let took = begun.elapsed();
    assert_eq!(found.refused, [0]);
    assert!(took.as_millis() < 10, "{took:?}");
}

/// The part of a rule with each number under `end`.
fn every(name: &str, end: u8) -> String {
    let numbers: Vec<_> = (0..end).map(|number| number.to_string()).collect();
    format!("{name}={}", numbers.join(","))
}

#[test]
fn a_rule_with_too_many_steps_is_refused() {
    let december = |rule: &str| {
        let text = calendar(&[
            &format!("UID:a\nDTSTART:19700101T000000Z\nRRULE:{rule}"),
            "UID:a\nRECURRENCE-ID:20261201T000000Z\nDTSTART:20261202T000000Z",
            "UID:b\nDTSTART:20261203T000000Z\nRRULE:FREQ=WEEKLY;COUNT=2",
        ]);
        on(&text, "2026-12-01", "2027-01-01")
    };
    // calcard-next puts the numbers of a part that is there twice together.
    let twice = [("BYHOUR", 24), ("BYMINUTE", 60), ("BYSECOND", 60)]
        .map(|(name, end)| format!("{};{name}=0", every(name, end)))
        .join(";");
    for rule in [
        &format!("FREQ=DAILY;{twice}"),
        &format!("FREQ=YEARLY;BYDAY=MO,TU,WE,TH,FR,SA,SU;{twice}"),
        "FREQ=DAILY;FREQ=DAILY",
        "FREQ=DAILY;UNTIL=20270101;until=20270102",
        "FREQ=SECONDLY",
        "FREQ=SECONDLY;COUNT=400000",
        "FREQ=MINUTELY;INTERVAL=5",
        "FREQ=YEARLY;BYDAY=MO,TU,WE,TH,FR,SA,SU;BYHOUR=1,2,3;BYMINUTE=1,2,3;BYSECOND=1,2,3",
        // Days that never come, looked for by the second.
        "FREQ=SECONDLY;UNTIL=19700102T000000Z;BYMONTH=2;BYMONTHDAY=30;BYHOUR=3;BYMINUTE=5;BYSECOND=7",
        // Rules that can't be read, some of which calcard-next takes for others.
        "FREQ=DAILY;INTERVAL=65537",
        "FREQ=DAILY;COUNT=0",
        "FREQ=DAILY;BYHOUR=257",
        "FREQ=WEEKLY;BYMONTHDAY=3",
        "FREQ=MONTHLY;BYDAY=XX",
        "FREQ=MONTHLY;BYDAY=MO,2TU",
        "FREQ=WEEKLY;BYDAY=1MO",
        "FREQ=YEARLY;RSCALE=CHINESE",
        "INTERVAL=2",
    ] {
        let found = december(rule);
        assert_eq!(found.refused, [0], "{rule}");
        let others = [
            "2026-12-02T00:00:00Z",
            "2026-12-03T00:00:00Z",
            "2026-12-10T00:00:00Z",
        ];
        assert_eq!(starts(&found), others, "{rule}");
    }
    for rule in [
        "FREQ=SECONDLY;COUNT=3",
        "FREQ=SECONDLY;UNTIL=19700101T000002Z",
        "FREQ=HOURLY;UNTIL=19900101T000000Z",
    ] {
        assert_eq!(december(rule).refused, [0; 0], "{rule}");
    }
}

#[test]
fn a_text_of_many_series_ends() {
    // Times that never come.
    for rule in [
        "FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30",
        "FREQ=SECONDLY;INTERVAL=2;BYSECOND=1",
        "FREQ=YEARLY;BYSETPOS=2",
        "FREQ=MONTHLY;BYSETPOS=2",
        "FREQ=WEEKLY;BYSETPOS=2",
        "FREQ=DAILY;BYSETPOS=2",
        "FREQ=HOURLY;BYSETPOS=2",
        "FREQ=HOURLY;INTERVAL=7;BYHOUR=9;BYDAY=MO",
    ] {
        let series = format!("DTSTART:20280102T090000Z\nRRULE:{rule}");
        let found = on(&calendar(&[series.as_str(); 40]), "2026-01-01", "2027-01-01");
        assert!(found.list.is_empty() && !found.refused.is_empty(), "{rule}");
    }

    let daily = "DTSTART:20260101T090000Z\nDURATION:PT15M\nRRULE:FREQ=DAILY;COUNT=200";
    let found = on(&calendar(&[daily; 300]), "2026-01-01", "2027-01-01");
    assert_eq!((found.list.len(), found.refused.len()), (LIMIT, 0));
    assert_eq!(found.list[LIMIT - 1].starts, at("2026-01-04T09:00:00Z"));
}

#[test]
fn a_calendar_of_many_ordinary_series_has_all_of_them() {
    for (rule, times) in [
        ("DTSTART;VALUE=DATE:19700412\nRRULE:FREQ=YEARLY", 1),
        (
            "DTSTART;VALUE=DATE:19700412\nRRULE:FREQ=YEARLY;BYMONTH=4;BYMONTHDAY=12",
            1,
        ),
        ("DTSTART:20150408T090000Z\nRRULE:FREQ=WEEKLY;BYDAY=WE", 4),
    ] {
        let series = format!("UID:4c2fe0a5-9cd8-4f0e\nSUMMARY:Every time\n{rule}");
        let found = on(&calendar(&[series.as_str(); 240]), "2027-04-01", "2027-05-01");
        assert_eq!(
            (found.list.len(), found.refused.len()),
            (240 * times, 0),
            "{rule}"
        );
    }
}

#[test]
fn a_big_time_zone_ends() {
    // Every day of 55 years from the last to the first, by turns one hour and two from UTC.
    let mut days: [Vec<_>; 2] = Default::default();
    for (index, day) in date(2025, 1, 1)
        .series(Span::new().days(-1))
        .take(20_000)
        .enumerate()
    {
        days[index % 2].push(day.strftime("%Y%m%dT000000").to_string());
    }
    let zone = format!(
        "BEGIN:VTIMEZONE\r\nTZID:Here\r\n\
         BEGIN:STANDARD\r\nTZOFFSETTO:+0100\r\nRDATE:{}\r\nEND:STANDARD\r\n\
         BEGIN:DAYLIGHT\r\nTZOFFSETTO:+0200\r\nRDATE:{}\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n",
        days[0].join(","),
        days[1].join(",")
    );
    let event = "DTSTART;TZID=Here:20240101T120000\nRRULE:FREQ=HOURLY;COUNT=8000";
    let read = |zone: &str, event: &str| {
        let text = calendar(&[event; 5]).replace("VERSION:2.0\r\n", zone);
        on(&text, "2024-01-01", "2025-01-01")
    };
    let found = read(&zone, event);
    assert_eq!((found.list.len(), found.refused.len()), (LIMIT, 0));
    let times = starts(&found);
    let mut hours = times.iter().step_by(5).map(String::as_str);
    assert_eq!(hours.next(), Some("2024-01-01T11:00:00Z"));
    // The next day begins an hour later there.
    assert_eq!(hours.nth(11), Some("2024-01-01T23:00:00Z"));

    // More yearly changes than a time zone has: what time it is there isn't known.
    let yearly = "BEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETTO:+0100\r\n\
         RRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=1\r\nEND:STANDARD\r\n";
    let zone = |changes: usize| {
        format!(
            "BEGIN:VTIMEZONE\r\nTZID:Here\r\n{}END:VTIMEZONE\r\n",
            yearly.repeat(changes)
        )
    };
    assert_eq!(starts(&read(&zone(20), event))[0], "2024-01-01T11:00:00Z");
    assert_eq!(starts(&read(&zone(5_000), event))[0], "2024-01-01T12:00:00 Here");
    let seconds = "DTSTART;TZID=Here:20240101T120000\nRRULE:FREQ=SECONDLY;COUNT=40000";
    assert_eq!(read(&zone(60), seconds).refused, [0, 1, 2, 3, 4]);
}

#[test]
fn thirty_february_ends() {
    for freq in ["DAILY", "MONTHLY", "YEARLY"] {
        let rule = format!("DTSTART:20260101T090000Z\nRRULE:FREQ={freq};BYMONTH=2;BYMONTHDAY=30");
        let found = on(&calendar(&[&rule]), "2026-01-01", "2030-01-01");
        assert_eq!((found.list, found.refused), (Vec::new(), Vec::new()), "{freq}");
    }
}

#[test]
fn the_end_of_the_calendar_ends_a_series() {
    let text = calendar(&["DTSTART:99991230T000000Z\nDURATION:PT1H\nRRULE:FREQ=DAILY;INTERVAL=5"]);
    let found = occurrences(
        &text,
        ts("9999-12-29T00:00:00Z"),
        Timestamp::MAX,
        &TimeZone::UTC,
        LIMIT,
    );
    assert_eq!(starts(&found), ["9999-12-30T00:00:00Z"]);
}

#[test]
fn a_daily_series_from_1900_gives_the_right_days() {
    let text = calendar(&["DTSTART;TZID=Europe/Paris:19000101T090000\nRRULE:FREQ=DAILY"]);
    let found = on(&text, "2027-03-26", "2027-03-30");
    assert_eq!(
        starts(&found),
        [
            "2027-03-26T08:00:00Z",
            "2027-03-27T08:00:00Z",
            "2027-03-28T07:00:00Z",
            "2027-03-29T07:00:00Z"
        ]
    );
    let days = calendar(&["DTSTART;VALUE=DATE:19000101\nRRULE:FREQ=DAILY;INTERVAL=7"]);
    assert_eq!(
        starts(&on(&days, "2027-03-26", "2027-04-07")),
        ["2027-03-29", "2027-04-05"]
    );
}

/// Lines and pieces of rules, so generated text reaches past the first of them.
const LINES: &[&str] = &[
    "BEGIN:VCALENDAR",
    "END:VCALENDAR",
    "BEGIN:VEVENT",
    "END:VEVENT",
    "BEGIN:VALARM",
    "END:VALARM",
    "BEGIN:VTIMEZONE",
    "END:VTIMEZONE",
    "BEGIN:STANDARD",
    "END:STANDARD",
    "TZID:Here",
    "TZOFFSETTO:+0100",
    "UID:a",
    "DTSTART:20260101T090000Z",
    "DTSTART;TZID=Here:20260101T023000",
    "DTSTART;VALUE=DATE:20240229",
    "DTSTART:99991231T235959",
    "DTSTART:-99990101T000000",
    "DTEND:20260101T100000Z",
    "DTEND;VALUE=DATE:20260104",
    "DURATION:P1DT2H",
    "DURATION:-P9999999D",
    "RECURRENCE-ID:20260108T090000Z",
    "RECURRENCE-ID;RANGE=THISANDFUTURE:20260115T090000Z",
    "EXDATE:20260102T090000Z",
    "EXDATE;VALUE=DATE:20260103",
    "RDATE;VALUE=PERIOD:20260104T090000Z/PT1H",
    "TRIGGER:-PT15M",
    "ACTION:DISPLAY",
    "STATUS:CANCELLED",
];
const PARTS: &[&str] = &[
    "INTERVAL=1",
    "INTERVAL=7",
    "INTERVAL=65535",
    "COUNT=3",
    "COUNT=4294967295",
    "UNTIL=20270101T000000Z",
    "UNTIL=20260201",
    "BYDAY=MO,TU",
    "BYDAY=-1SU",
    "BYDAY=5MO",
    "BYDAY=53WE",
    "BYMONTHDAY=30,-1",
    "BYYEARDAY=366,-366",
    "BYWEEKNO=53,-53",
    "BYMONTH=2",
    "BYSETPOS=-1,366",
    "BYSETPOS=2",
    "BYHOUR=0,23",
    "BYMINUTE=59",
    "BYSECOND=0,59",
    "WKST=SU",
];

fn rule() -> impl Strategy<Value = String> {
    let freq = prop::sample::select(
        &[
            "SECONDLY", "MINUTELY", "HOURLY", "DAILY", "WEEKLY", "MONTHLY", "YEARLY",
        ][..],
    );
    let full = [every("BYHOUR", 24), every("BYMINUTE", 60), every("BYSECOND", 60)];
    let parts: Vec<_> = PARTS.iter().map(|&part| part.to_owned()).chain(full).collect();
    let parts = prop::collection::vec(prop::sample::select(parts), 0..4);
    (freq, parts).prop_map(|(freq, parts)| format!("RRULE:FREQ={freq};{}", parts.join(";")))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn any_calendar_ends_without_a_panic(
        lines in prop::collection::vec(
            prop_oneof![4 => prop::sample::select(LINES).prop_map(str::to_owned), 2 => rule(), 1 => ".{0,40}"],
            0..40,
        ),
        limit in 0usize..50,
    ) {
        let text = format!("BEGIN:VEVENT\n{}\nEND:VEVENT", lines.join("\n"));
        let paris = TimeZone::get("Europe/Paris").unwrap();
        let (from, to) = (ts("2026-01-01T00:00:00Z"), ts("2026-03-01T00:00:00Z"));
        for (from, to) in [(from, to), (to, from), (Timestamp::MIN, from), (to, Timestamp::MAX)] {
            let found = occurrences(&text, from, to, &paris, limit);
            prop_assert!(found.list.len() <= limit);
            prop_assert!(found.list.iter().all(|on| on.event < found.events.len()));
        }
    }
}
