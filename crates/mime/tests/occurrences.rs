//! When the events of a calendar are on. The feed, the rule forms, the series across a clock change, the unreadable
//! event, the end of the calendar and the many daily events are Overlook's (`ics_subscription.rs`, MIT), see
//! THIRD_PARTY_NOTICES.md.

use std::time::Instant;

use engine::{Address, Attendance};
use jiff::civil::date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use mail_mime::{Alarm, Event, EventState, Guest, Moment, Occurrences, occurrences, parse};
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
        .map(|lines| format!("BEGIN:VEVENT\r\n{}\r\nEND:VEVENT\r\n", lines.replace('\n', "\r\n")))
        .collect();
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n")
}

/// What is on from one day to another in Paris.
fn on(text: &str, from: &str, to: &str) -> Occurrences {
    let paris = TimeZone::get("Europe/Paris").unwrap();
    let midnight = |day: &str| {
        let day: jiff::civil::Date = day.parse().unwrap();
        day.at(0, 0, 0, 0).to_zoned_datetime(paris.clone()).unwrap().timestamp()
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

/// The days and times of `listed` as RFC 5545 lists them, a year and month before its days: `1997-09 2-4 9`. They are at
/// `time`, or at the times in `listed` on the one day before them.
fn listed(listed: &str, time: &str) -> Vec<String> {
    let mut month = "";
    let mut day = String::new();
    let mut found = Vec::new();
    for word in listed.split_whitespace() {
        if word.len() == 7 {
            month = word;
        } else if word.contains(':') {
            found.push(format!("{day}T{word}"));
        } else {
            let (first, last) = word.split_once('-').unwrap_or((word, word));
            for number in first.parse::<u8>().unwrap()..=last.parse().unwrap() {
                day = format!("{month}-{number:02}");
                if !time.is_empty() {
                    found.push(format!("{day}T{time}"));
                }
            }
        }
    }
    found
}

/// Each example's first time, its lines, and the times listed; `forever` when the list only begins it.
#[test]
fn the_examples_of_rfc_5545_give_the_listed_dates() {
    const NINE: &str = "09:00";
    let new_york = TimeZone::get("America/New_York").unwrap();
    let every_20_minutes = (9..=16)
        .flat_map(|hour| [0, 20, 40].map(|minute| format!("{hour:02}:{minute:02}")))
        .collect::<Vec<_>>()
        .join(" ");
    let every_20_minutes = format!("1997-09 2 {every_20_minutes} 3 {every_20_minutes}");
    let (ends, forever) = (false, true);
    for (first, lines, times, expected, goes_on) in [
        ("19970902", "RRULE:FREQ=DAILY;COUNT=10", NINE, "1997-09 2-11", ends),
        ("19970902", "RRULE:FREQ=DAILY;UNTIL=19971224T000000Z", NINE,
            "1997-09 2-30 1997-10 1-31 1997-11 1-30 1997-12 1-23", ends),
        ("19970902", "RRULE:FREQ=DAILY;INTERVAL=2", NINE,
            "1997-09 2 4 6 8 10 12 14 16 18 20 22 24 26 28 30 1997-10 2 4 6 8 10 12 14 16 18 20 22 24 26 28 30 \
             1997-11 1 3 5 7 9 11 13 15 17 19 21 23 25 27 29 1997-12 1 3", forever),
        ("19970902", "RRULE:FREQ=DAILY;INTERVAL=10;COUNT=5", NINE, "1997-09 2 12 22 1997-10 2 12", ends),
        ("19980101", "RRULE:FREQ=YEARLY;UNTIL=20000131T140000Z;BYMONTH=1;BYDAY=SU,MO,TU,WE,TH,FR,SA", NINE,
            "1998-01 1-31 1999-01 1-31 2000-01 1-31", ends),
        ("19980101", "RRULE:FREQ=DAILY;UNTIL=20000131T140000Z;BYMONTH=1", NINE,
            "1998-01 1-31 1999-01 1-31 2000-01 1-31", ends),
        ("19970902", "RRULE:FREQ=WEEKLY;COUNT=10", NINE, "1997-09 2 9 16 23 30 1997-10 7 14 21 28 1997-11 4", ends),
        ("19970902", "RRULE:FREQ=WEEKLY;UNTIL=19971224T000000Z", NINE,
            "1997-09 2 9 16 23 30 1997-10 7 14 21 28 1997-11 4 11 18 25 1997-12 2 9 16 23", ends),
        ("19970902", "RRULE:FREQ=WEEKLY;INTERVAL=2;WKST=SU", NINE,
            "1997-09 2 16 30 1997-10 14 28 1997-11 11 25 1997-12 9 23 1998-01 6 20 1998-02 3 17", forever),
        ("19970902", "RRULE:FREQ=WEEKLY;UNTIL=19971007T000000Z;WKST=SU;BYDAY=TU,TH", NINE,
            "1997-09 2 4 9 11 16 18 23 25 30 1997-10 2", ends),
        ("19970902", "RRULE:FREQ=WEEKLY;COUNT=10;WKST=SU;BYDAY=TU,TH", NINE,
            "1997-09 2 4 9 11 16 18 23 25 30 1997-10 2", ends),
        ("19970901", "RRULE:FREQ=WEEKLY;INTERVAL=2;UNTIL=19971224T000000Z;WKST=SU;BYDAY=MO,WE,FR", NINE,
            "1997-09 1 3 5 15 17 19 29 1997-10 1 3 13 15 17 27 29 31 1997-11 10 12 14 24 26 28 1997-12 8 10 12 22", ends),
        ("19970902", "RRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=8;WKST=SU;BYDAY=TU,TH", NINE,
            "1997-09 2 4 16 18 30 1997-10 2 14 16", ends),
        ("19970905", "RRULE:FREQ=MONTHLY;COUNT=10;BYDAY=1FR", NINE,
            "1997-09 5 1997-10 3 1997-11 7 1997-12 5 1998-01 2 1998-02 6 1998-03 6 1998-04 3 1998-05 1 1998-06 5", ends),
        ("19970905", "RRULE:FREQ=MONTHLY;UNTIL=19971224T000000Z;BYDAY=1FR", NINE,
            "1997-09 5 1997-10 3 1997-11 7 1997-12 5", ends),
        ("19970907", "RRULE:FREQ=MONTHLY;INTERVAL=2;COUNT=10;BYDAY=1SU,-1SU", NINE,
            "1997-09 7 28 1997-11 2 30 1998-01 4 25 1998-03 1 29 1998-05 3 31", ends),
        ("19970922", "RRULE:FREQ=MONTHLY;COUNT=6;BYDAY=-2MO", NINE,
            "1997-09 22 1997-10 20 1997-11 17 1997-12 22 1998-01 19 1998-02 16", ends),
        ("19970928", "RRULE:FREQ=MONTHLY;BYMONTHDAY=-3", NINE,
            "1997-09 28 1997-10 29 1997-11 28 1997-12 29 1998-01 29 1998-02 26", forever),
        ("19970902", "RRULE:FREQ=MONTHLY;COUNT=10;BYMONTHDAY=2,15", NINE,
            "1997-09 2 15 1997-10 2 15 1997-11 2 15 1997-12 2 15 1998-01 2 15", ends),
        ("19970930", "RRULE:FREQ=MONTHLY;COUNT=10;BYMONTHDAY=1,-1", NINE,
            "1997-09 30 1997-10 1 31 1997-11 1 30 1997-12 1 31 1998-01 1 31 1998-02 1", ends),
        ("19970910", "RRULE:FREQ=MONTHLY;INTERVAL=18;COUNT=10;BYMONTHDAY=10,11,12,13,14,15", NINE,
            "1997-09 10-15 1999-03 10-13", ends),
        ("19970902", "RRULE:FREQ=MONTHLY;INTERVAL=2;BYDAY=TU", NINE,
            "1997-09 2 9 16 23 30 1997-11 4 11 18 25 1998-01 6 13 20 27 1998-03 3 10 17 24 31", forever),
        ("19970610", "RRULE:FREQ=YEARLY;COUNT=10;BYMONTH=6,7", NINE,
            "1997-06 10 1997-07 10 1998-06 10 1998-07 10 1999-06 10 1999-07 10 2000-06 10 2000-07 10 2001-06 10 \
             2001-07 10", ends),
        ("19970310", "RRULE:FREQ=YEARLY;INTERVAL=2;COUNT=10;BYMONTH=1,2,3", NINE,
            "1997-03 10 1999-01 10 1999-02 10 1999-03 10 2001-01 10 2001-02 10 2001-03 10 2003-01 10 2003-02 10 \
             2003-03 10", ends),
        ("19970101", "RRULE:FREQ=YEARLY;INTERVAL=3;COUNT=10;BYYEARDAY=1,100,200", NINE,
            "1997-01 1 1997-04 10 1997-07 19 2000-01 1 2000-04 9 2000-07 18 2003-01 1 2003-04 10 2003-07 19 \
             2006-01 1", ends),
        ("19970519", "RRULE:FREQ=YEARLY;BYDAY=20MO", NINE, "1997-05 19 1998-05 18 1999-05 17", forever),
        ("19970512", "RRULE:FREQ=YEARLY;BYWEEKNO=20;BYDAY=MO", NINE, "1997-05 12 1998-05 11 1999-05 17", forever),
        ("19970313", "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=TH", NINE,
            "1997-03 13 20 27 1998-03 5 12 19 26 1999-03 4 11 18 25", forever),
        ("19970605", "RRULE:FREQ=YEARLY;BYDAY=TH;BYMONTH=6,7,8", NINE,
            "1997-06 5 12 19 26 1997-07 3 10 17 24 31 1997-08 7 14 21 28 1998-06 4 11 18 25 1998-07 2 9 16 23 30 \
             1998-08 6 13 20 27 1999-06 3 10 17 24 1999-07 1 8 15 22 29 1999-08 5 12 19 26", forever),
        ("19970902", "EXDATE;TZID=America/New_York:19970902T090000\nRRULE:FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13", NINE,
            "1998-02 13 1998-03 13 1998-11 13 1999-08 13 2000-10 13", forever),
        ("19970913", "RRULE:FREQ=MONTHLY;BYDAY=SA;BYMONTHDAY=7,8,9,10,11,12,13", NINE,
            "1997-09 13 1997-10 11 1997-11 8 1997-12 13 1998-01 10 1998-02 7 1998-03 7 1998-04 11 1998-05 9 \
             1998-06 13", forever),
        ("19961105", "RRULE:FREQ=YEARLY;INTERVAL=4;BYMONTH=11;BYDAY=TU;BYMONTHDAY=2,3,4,5,6,7,8", NINE,
            "1996-11 5 2000-11 7 2004-11 2", forever),
        ("19970904", "RRULE:FREQ=MONTHLY;COUNT=3;BYDAY=TU,WE,TH;BYSETPOS=3", NINE,
            "1997-09 4 1997-10 7 1997-11 6", ends),
        ("19970929", "RRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-2", NINE,
            "1997-09 29 1997-10 30 1997-11 27 1997-12 30 1998-01 29 1998-02 26 1998-03 30", forever),
        // The RFC says 17:00 UTC, which is 13:00 there and too early for what it lists (erratum).
        ("19970902", "RRULE:FREQ=HOURLY;INTERVAL=3;UNTIL=19970902T210000Z", "", "1997-09 2 09:00 12:00 15:00", ends),
        ("19970902", "RRULE:FREQ=MINUTELY;INTERVAL=15;COUNT=6", "",
            "1997-09 2 09:00 09:15 09:30 09:45 10:00 10:15", ends),
        ("19970902", "RRULE:FREQ=MINUTELY;INTERVAL=90;COUNT=4", "", "1997-09 2 09:00 10:30 12:00 13:30", ends),
        ("19970902", "RRULE:FREQ=DAILY;BYHOUR=9,10,11,12,13,14,15,16;BYMINUTE=0,20,40", "", &every_20_minutes, forever),
        ("19970902", "RRULE:FREQ=MINUTELY;INTERVAL=20;BYHOUR=9,10,11,12,13,14,15,16", "", &every_20_minutes, forever),
        ("19970805", "RRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=MO", NINE, "1997-08 5 10 19 24", ends),
        ("19970805", "RRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=4;BYDAY=TU,SU;WKST=SU", NINE, "1997-08 5 17 19 31", ends),
        ("20070115", "RRULE:FREQ=MONTHLY;BYMONTHDAY=15,30;COUNT=5", NINE, "2007-01 15 30 2007-02 15 2007-03 15 30", ends),
    ] {
        let text = calendar(&[&format!("UID:a\nDTSTART;TZID=America/New_York:{first}T090000\n{lines}")]);
        let expected = listed(expected, times);
        let limit = if goes_on { expected.len() } else { LIMIT };
        let to = if goes_on || lines.contains("COUNT") { "2010-01-01T00:00:00Z" } else { "2001-01-01T00:00:00Z" };
        let found = occurrences(&text, ts("1996-01-01T00:00:00Z"), ts(to), &TimeZone::UTC, limit);
        let there: Vec<String> = found
            .list
            .iter()
            .map(|on| match on.starts {
                Moment::At(at) => {
                    let there = at.to_zoned_datetime(new_york.clone());
                    there.strftime("%Y-%m-%dT%H:%M").to_string()
                }
                _ => panic!("New York is known"),
            })
            .collect();
        assert_eq!(there, expected, "{first} {lines}");
    }
}

#[test]
fn cases_made_with_dateutil_agree() {
    let cases = include_str!("recurrence/cases.tsv");
    let mut read = 0;
    for case in cases.lines().filter(|line| !line.starts_with('#')) {
        let [title, zone, start, rule, from, to, expected] = case.split('\t').collect::<Vec<_>>()[..] else {
            panic!("seven columns: {case}");
        };
        let there = TimeZone::get(zone).unwrap();
        let text = calendar(&[&format!("DTSTART;TZID={zone}:{start}\nRRULE:{rule}")]);
        let found = occurrences(&text, ts(from), ts(to), &TimeZone::UTC, LIMIT);
        let starts = found.list.iter().map(|on| match on.starts {
            Moment::At(at) => at.to_zoned_datetime(there.clone()).strftime("%Y-%m-%dT%H:%M%:z").to_string(),
            _ => panic!("{zone} is known"),
        });
        assert_eq!(starts.collect::<Vec<_>>().join(" "), expected, "{title}");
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
    let left = ["2027-01-12T14:00:00Z", "2027-01-14T14:00:00Z", "2027-01-16T14:00:00Z"];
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
    assert!(found.list.iter().all(|on| on.planned.as_ref() == Some(&on.starts)));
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
    assert_eq!(titled(&found), [("", "2027-01-12".to_owned()), ("Moved", "2027-01-20".to_owned())]);
}

#[test]
fn this_and_future_changes_the_rest_of_the_series() {
    let series = "UID:a\nSUMMARY:Early\nDTSTART;TZID=Europe/Paris:20270322T090000\nDURATION:PT1H\n\
         RRULE:FREQ=WEEKLY;COUNT=5";
    let from = |lines: &str| {
        let later = format!("UID:a\nRECURRENCE-ID;RANGE=THISANDFUTURE;TZID=Europe/Paris:20270329T090000\n{lines}");
        let one = "UID:a\nSUMMARY:Once\nRECURRENCE-ID;TZID=Europe/Paris:20270412T090000\nDTSTART:20270412T120000Z";
        calendar(&[one, &later, series])
    };
    let expected = [
        ("Early", "2027-03-22T08:00:00Z"),
        ("Late", "2027-03-30T09:30:00Z"),
        ("Late", "2027-04-06T09:30:00Z"),
        ("Once", "2027-04-12T12:00:00Z"),
        ("Late", "2027-04-20T09:30:00Z"),
    ];
    for start in ["DTSTART;TZID=Europe/Paris:20270330T113000", "DTSTART:20270330T093000Z"] {
        let text = from(&format!("SUMMARY:Late\n{start}\nDURATION:PT2H"));
        let found = on(&text, "2027-03-01", "2027-06-01");
        assert_eq!(titled(&found), expected.map(|(title, at)| (title, at.to_owned())), "{start}");
        assert_eq!(found.list[4].ends, at("2027-04-20T11:30:00Z"));
        assert_eq!(found.list[4].planned, Some(at("2027-04-19T07:00:00Z")));

        // The window has neither the time that was changed nor the planned one.
        let found = on(&text, "2027-04-20", "2027-04-21");
        assert_eq!(titled(&found), [("Late", "2027-04-20T09:30:00Z".to_owned())], "{start}");
    }
    let found = on(&from("SUMMARY:Off site\nDTSTART;VALUE=DATE:20270330"), "2027-04-13", "2027-06-01");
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
        (String::new(), "Mars Standard Time", "2027-03-22T09:00:00 Mars Standard Time", "2027-03-29T09:00:00 Mars Standard Time"),
        (String::new(), outlook, "2027-03-22T09:00:00 W. Europe Standard Time", "2027-03-29T09:00:00 W. Europe Standard Time"),
        (described(outlook), outlook, "2027-03-22T08:00:00Z", "2027-03-29T07:00:00Z"),
        (described(apple), apple, "2027-03-22T08:00:00Z", "2027-03-29T07:00:00Z"),
        (described("Asia/Tokyo"), "Asia/Tokyo", "2027-03-22T00:00:00Z", "2027-03-29T00:00:00Z"),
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
    let text = |lasts: &str| calendar(&[&format!("DTSTART;TZID=Europe/Paris:20270327T120000\nDURATION:{lasts}\nRRULE:FREQ=DAILY;COUNT=1")]);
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
        ("DTSTART;VALUE=DATE:20270112", "20270114"),
        ("DTSTART;VALUE=DATE:20270112", "20270114T230000Z"),
    ] {
        let text = calendar(&[&format!("{start}\nRRULE:FREQ=DAILY;UNTIL={until}")]);
        assert_eq!(on(&text, "2027-01-01", "2027-02-01").list.len(), 3, "{start} {until}");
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
    for rule in [
        "FREQ=SECONDLY",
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
        "FREQ=YEARLY;RSCALE=CHINESE",
        "INTERVAL=2",
    ] {
        let found = december(rule);
        assert_eq!(found.refused, [0], "{rule}");
        let others = ["2026-12-02T00:00:00Z", "2026-12-03T00:00:00Z", "2026-12-10T00:00:00Z"];
        assert_eq!(starts(&found), others, "{rule}");
    }
    for rule in ["FREQ=SECONDLY;COUNT=3", "FREQ=SECONDLY;UNTIL=19700101T000002Z", "FREQ=HOURLY;UNTIL=20261201T000000Z"] {
        assert_eq!(december(rule).refused, [0; 0], "{rule}");
    }
}

#[test]
fn a_text_of_many_series_ends() {
    let series = "DTSTART:20260101T090000Z\nRRULE:FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30";
    let found = on(&calendar(&[series; 100]), "2026-01-01", "2027-01-01");
    assert!(found.list.is_empty() && !found.refused.is_empty());

    let daily = "DTSTART:20260101T090000Z\nDURATION:PT15M\nRRULE:FREQ=DAILY;COUNT=200";
    let found = on(&calendar(&[daily; 300]), "2026-01-01", "2027-01-01");
    assert_eq!((found.list.len(), found.refused.len()), (LIMIT, 0));
    assert_eq!(found.list[LIMIT - 1].starts, at("2026-01-04T09:00:00Z"));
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
    let found = occurrences(&text, ts("9999-12-29T00:00:00Z"), Timestamp::MAX, &TimeZone::UTC, LIMIT);
    assert_eq!(starts(&found), ["9999-12-30T00:00:00Z"]);
}

#[test]
fn a_daily_series_from_1900_gives_the_right_days() {
    let text = calendar(&["DTSTART;TZID=Europe/Paris:19000101T090000\nRRULE:FREQ=DAILY"]);
    let found = on(&text, "2027-03-26", "2027-03-30");
    assert_eq!(
        starts(&found),
        ["2027-03-26T08:00:00Z", "2027-03-27T08:00:00Z", "2027-03-28T07:00:00Z", "2027-03-29T07:00:00Z"]
    );
    let days = calendar(&["DTSTART;VALUE=DATE:19000101\nRRULE:FREQ=DAILY;INTERVAL=7"]);
    assert_eq!(starts(&on(&days, "2027-03-26", "2027-04-07")), ["2027-03-29", "2027-04-05"]);
}

/// Lines and pieces of rules, so generated text reaches past the first of them.
const LINES: &[&str] = &[
    "BEGIN:VCALENDAR", "END:VCALENDAR", "BEGIN:VEVENT", "END:VEVENT", "BEGIN:VALARM", "END:VALARM", "BEGIN:VTIMEZONE",
    "END:VTIMEZONE", "BEGIN:STANDARD", "END:STANDARD", "TZID:Here", "TZOFFSETTO:+0100", "UID:a",
    "DTSTART:20260101T090000Z", "DTSTART;TZID=Here:20260101T023000", "DTSTART;VALUE=DATE:20240229",
    "DTSTART:99991231T235959", "DTSTART:-99990101T000000", "DTEND:20260101T100000Z", "DTEND;VALUE=DATE:20260104",
    "DURATION:P1DT2H", "DURATION:-P9999999D", "RECURRENCE-ID:20260108T090000Z",
    "RECURRENCE-ID;RANGE=THISANDFUTURE:20260115T090000Z", "EXDATE:20260102T090000Z", "EXDATE;VALUE=DATE:20260103",
    "RDATE;VALUE=PERIOD:20260104T090000Z/PT1H", "TRIGGER:-PT15M", "ACTION:DISPLAY", "STATUS:CANCELLED",
];
const PARTS: &[&str] = &[
    "INTERVAL=1", "INTERVAL=7", "INTERVAL=65535", "COUNT=3", "COUNT=4294967295", "UNTIL=20270101T000000Z", "UNTIL=20260201",
    "BYDAY=MO,TU", "BYDAY=-1SU", "BYDAY=5MO", "BYDAY=53WE", "BYMONTHDAY=30,-1", "BYYEARDAY=366,-366", "BYWEEKNO=53,-53",
    "BYMONTH=2", "BYSETPOS=-1,366", "BYHOUR=0,23", "BYMINUTE=59", "BYSECOND=0,59", "WKST=SU",
];

fn rule() -> impl Strategy<Value = String> {
    let freq = prop::sample::select(&["SECONDLY", "MINUTELY", "HOURLY", "DAILY", "WEEKLY", "MONTHLY", "YEARLY"][..]);
    let parts = prop::collection::vec(prop::sample::select(PARTS), 0..4);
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
