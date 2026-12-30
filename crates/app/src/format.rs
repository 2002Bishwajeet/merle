//! Dates, times, numbers, sizes, counts, people and subjects as the screens show them: dates and
//! numbers in the language in use, with the system's 12 or 24 hour clock.

mod clock;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use engine::Address;
use gpui_kit::SharedString;
use gpui_kit::component::time_field::HourCycle;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

use crate::texts::{in_english, listed, numbered};

pub use clock::follow_system_clock;

/// Whether times are written as "6:00 PM", not "18:00".
static TWELVE_HOURS: AtomicBool = AtomicBool::new(false);

/// Has the tests read a 12 hour clock.
#[cfg(test)]
pub(crate) fn use_twelve_hours() {
    TWELVE_HOURS.store(true, Ordering::Relaxed);
}

/// The hours of a field to type a time in.
pub(crate) fn hour_cycle() -> HourCycle {
    match TWELVE_HOURS.load(Ordering::Relaxed) {
        true => HourCycle::H12,
        false => HourCycle::H23,
    }
}

/// `count` with its thousands apart, as in "5,040".
pub(crate) fn number(count: usize) -> String {
    let digits = count.to_string();
    let apart = text!("number.group");
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3 * apart.len());
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push_str(&apart);
        }
        grouped.push(digit);
    }
    grouped
}

/// `count` as the line over the list shows it: in English with its thousands together, as in "3339 unread".
pub(crate) fn list_count(count: usize) -> String {
    match in_english() {
        true => count.to_string(),
        false => number(count),
    }
}

// Adapted from Aviary's `src/ui/attachments.rs` (`format_size`, Apache-2.0), see
// THIRD_PARTY_NOTICES.md.
/// The size of a file: "1 byte", "2 KB", "20.0 MB".
pub(crate) fn format_size(bytes: u64) -> String {
    match bytes {
        0..1_000 => plural!("size.bytes", usize::try_from(bytes).unwrap_or(usize::MAX)).into(),
        1_000..1_000_000 => text!("size.kb", size = format!("{:.0}", bytes as f64 / 1e3)).into(),
        _ => {
            let megabytes = format!("{:.1}", bytes as f64 / 1e6).replace('.', &text!("number.decimal"));
            text!("size.mb", size = megabytes).into()
        }
    }
}

/// Who a message is from: their name, or else their address.
pub(crate) fn sender(from: Option<&Address>) -> String {
    from.map_or_else(
        || text!("message.no_sender").into(),
        |from| {
            from.name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| from.email.clone())
        },
    )
}

/// Everyone a message goes to, by name where they have one: "Ada Lovelace, bob@example.org".
pub(crate) fn recipients<'a>(to: impl IntoIterator<Item = &'a Address>) -> String {
    let names = to.into_iter().map(|address| sender(Some(address)).into());
    listed(names)
        .unwrap_or_else(|| text!("message.no_recipients"))
        .into()
}

/// Who a message went to, as the reader says under the sender: "to me", or "to Ada, me" with the
/// user's own address, `own`, as "me".
pub(crate) fn addressees(to: &[Address], cc: &[Address], own: &str) -> String {
    let names = to
        .iter()
        .chain(cc)
        .map(|address| match address.email.eq_ignore_ascii_case(own) {
            true => text!("message.me"),
            false => sender(Some(address)).into(),
        });
    match listed(names) {
        None => text!("message.to_nobody").into(),
        Some(names) => text!("message.to", names = names).into(),
    }
}

/// A subject, or that there is none.
pub(crate) fn subject(subject: Option<&str>) -> String {
    subject
        .filter(|subject| !subject.trim().is_empty())
        .map_or_else(|| text!("message.no_subject").into(), str::to_owned)
}

/// "18:00" or "6:00 PM".
pub(crate) fn clock_time(time: Time) -> String {
    let minute = format!("{:02}", time.minute());
    if !TWELVE_HOURS.load(Ordering::Relaxed) {
        let hour = format!("{:02}", time.hour());
        return text!("time.24", hour = hour, minute = minute).into();
    }
    let hour = match time.hour() % 12 {
        0 => 12,
        hour => hour,
    };
    match time.hour() < 12 {
        true => text!("time.am", hour = hour, minute = minute),
        false => text!("time.pm", hour = hour, minute = minute),
    }
    .into()
}

/// "Dec".
pub(crate) fn short_month(date: Date) -> SharedString {
    numbered("date.month_short", date.month())
}

/// "Dec 8", and with the year unless `this_year`.
fn short_date(date: Date, this_year: bool) -> String {
    let (day, month) = (date.day(), short_month(date));
    match this_year {
        true => text!("date.short", day = day, month = month),
        false => text!("date.short_year", day = day, month = month, year = date.year()),
    }
    .into()
}

/// "8 December", and with the year unless `this_year`.
pub(crate) fn long_date(date: Date, this_year: bool) -> String {
    let (day, month) = (date.day(), numbered("date.month", date.month()));
    match this_year {
        true => text!("date.long", day = day, month = month),
        false => text!("date.long_year", day = day, month = month, year = date.year()),
    }
    .into()
}

fn weekday(key: &str, date: Date) -> String {
    numbered(key, date.weekday().to_monday_one_offset()).into()
}

/// "18:00" today, "Dec 8" earlier this year, "Dec 8, 2025" before that.
pub(crate) fn short(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let (Some(date), Some(now)) = (local(date, zone), local(now, zone)) else {
        return String::new();
    };
    if date.date() == now.date() {
        return clock_time(date.time());
    }
    short_date(date.date(), date.year() == now.year())
}

/// When something in the past happened.
enum Past {
    Today(String),
    /// One of the six days before.
    Weekday(Date),
    Before(String),
}

fn past(date: SystemTime, now: SystemTime, zone: &TimeZone) -> Option<Past> {
    let (day, today) = (local(date, zone)?.date(), local(now, zone)?.date());
    Some(match (today - day).get_days() {
        0 => Past::Today(time(date, zone)),
        1..=6 => Past::Weekday(day),
        _ => Past::Before(short(date, now, zone)),
    })
}

/// Since when something lasts: "since 18:00" today, "since Wednesday" in the six days before,
/// "since Dec 8" before those.
pub(crate) fn since(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    past(date, now, zone).map_or_default(|past| match past {
        Past::Today(time) => text!("date.since_time", time = time).into(),
        Past::Weekday(day) => weekday("date.since_weekday", day),
        Past::Before(date) => text!("date.since_date", date = date).into(),
    })
}

/// When something happened: "at 18:00" today, "on Wednesday" in the six days before, "on Dec 8" before those.
pub(crate) fn happened(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    past(date, now, zone).map_or_default(|past| match past {
        Past::Today(time) => text!("date.at_time", time = time).into(),
        Past::Weekday(day) => weekday("date.on_weekday", day),
        Past::Before(date) => text!("date.on_date", date = date).into(),
    })
}

/// [`happened`], with the day today too: "today at 18:00", "on Wednesday".
pub(crate) fn checked(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    match past(date, now, zone) {
        Some(Past::Today(time)) => text!("date.today_at", time = time).into(),
        _ => happened(date, now, zone),
    }
}

/// "18:00", whatever the day.
pub(crate) fn time(date: SystemTime, zone: &TimeZone) -> String {
    local(date, zone).map_or_default(|date| clock_time(date.time()))
}

/// A day as the list heads it: "Today", "Yesterday", "Tuesday 8 December", and with the year
/// outside this one.
pub(crate) fn day(date: Date, now: SystemTime, zone: &TimeZone) -> String {
    day_seen(date, local(now, zone).map(|now| now.date()))
}

/// [`day`] as a list that is read `today` heads it.
pub(crate) fn day_seen(date: Date, today: Option<Date>) -> String {
    match today {
        Some(today) if today == date => return text!("date.today").into(),
        Some(today) if today.yesterday().is_ok_and(|yesterday| yesterday == date) => {
            return text!("date.yesterday").into();
        }
        _ => {}
    }
    heading(date, today.is_some_and(|today| today.year() == date.year()))
}

/// "Tuesday 8 December", and with the year unless `this_year`.
pub(crate) fn heading(date: Date, this_year: bool) -> String {
    let (weekday, month) = (
        weekday("date.weekday", date),
        numbered("date.month", date.month()),
    );
    match this_year {
        true => text!("date.heading", weekday = weekday, day = date.day(), month = month),
        false => text!(
            "date.heading_year",
            weekday = weekday,
            day = date.day(),
            month = month,
            year = date.year()
        ),
    }
    .into()
}

/// A day in a sentence: "3 December", and with the year outside this one.
pub(crate) fn date(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let (Some(date), Some(now)) = (local(date, zone), local(now, zone)) else {
        return String::new();
    };
    long_date(date.date(), date.year() == now.year())
}

/// "3 December 2026", whatever the year.
pub(crate) fn full_date(date: SystemTime, zone: &TimeZone) -> String {
    local(date, zone).map_or_default(|date| long_date(date.date(), false))
}

/// When a message was sent, as the reader shows it: "Today, 18:00", "Tuesday 8 December, 18:00".
pub(crate) fn sent(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    local(date, zone).map_or_default(|local| {
        let day = day(local.date(), now, zone);
        text!("date.day_time", day = day, time = clock_time(local.time())).into()
    })
}

/// When a message was sent, as it is printed: "Tuesday 8 December 2026, 18:00", whatever today is.
pub(crate) fn sent_in_full(date: SystemTime, zone: &TimeZone) -> String {
    local(date, zone).map_or_default(|local| {
        let day = heading(local.date(), false);
        text!("date.day_time", day = day, time = clock_time(local.time())).into()
    })
}

/// A time to come, as a snooze or a scheduled send shows it: "Today, 18:00", "Tomorrow, 08:00",
/// "Mon, 08:00" within the week, "Dec 24, 08:00" later this year, "Jan 4, 2027, 08:00" after.
pub(crate) fn when(at: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let (Some(at), Some(now)) = (local(at, zone), local(now, zone)) else {
        return String::new();
    };
    let day = match (at.date() - now.date()).get_days() {
        0 => text!("date.today").into(),
        1 => text!("date.tomorrow").into(),
        2..=6 => weekday("date.weekday_short", at.date()),
        _ => short_date(at.date(), at.year() == now.year()),
    };
    text!("date.day_time", day = day, time = clock_time(at.time())).into()
}

pub(crate) fn local(time: SystemTime, zone: &TimeZone) -> Option<ZonedDateTime> {
    let timestamp = Timestamp::try_from(time).ok()?;
    Some(timestamp.to_zoned_datetime(zone.clone()))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use jiff::tz::Offset;

    use super::*;
    use crate::texts::tests::{in_russian, in_the_test_language};

    /// 10 December 2026, 18:00 UTC.
    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_796_925_600)
    }

    fn minutes_ago(minutes: u64) -> SystemTime {
        now() - Duration::from_secs(minutes * 60)
    }

    fn ada(name: Option<&str>) -> Address {
        Address {
            name: name.map(Into::into),
            email: "ada@example.org".into(),
        }
    }

    #[test]
    fn a_past_start_is_a_time_today_a_day_within_the_week_and_a_date_before_it() {
        let days = [0, 1, 6, 7, 400].map(|days| minutes_ago(days * 24 * 60 + 37));
        let zone = &TimeZone::UTC;
        assert_eq!(
            (
                days.map(|date| since(date, now(), zone)),
                days.map(|date| happened(date, now(), zone))
            ),
            (
                [
                    "since 17:23",
                    "since Wednesday",
                    "since Friday",
                    "since Dec 3",
                    "since Nov 5, 2025"
                ]
                .map(str::to_owned),
                [
                    "at 17:23",
                    "on Wednesday",
                    "on Friday",
                    "on Dec 3",
                    "on Nov 5, 2025"
                ]
                .map(str::to_owned)
            )
        );
    }

    #[test]
    fn a_check_says_today_or_the_day() {
        let checks = [0, 1, 7].map(|days| checked(minutes_ago(days * 24 * 60 + 37), now(), &TimeZone::UTC));
        assert_eq!(checks, ["today at 17:23", "on Wednesday", "on Dec 3"]);
    }

    #[test]
    fn a_day_is_named_near_today_and_dated_before() {
        let day_of = |days: u64| {
            let date = local(minutes_ago(days * 24 * 60), &TimeZone::UTC).unwrap().date();
            day(date, now(), &TimeZone::UTC)
        };
        assert_eq!(
            [0, 1, 2, 400].map(day_of),
            [
                "Today",
                "Yesterday",
                "Tuesday 8 December",
                "Wednesday 5 November 2025"
            ]
        );
    }

    #[test]
    fn a_date_has_its_year_only_outside_this_one() {
        let zone = &TimeZone::UTC;
        assert_eq!(
            [7, 400].map(|days| {
                let day = minutes_ago(days * 24 * 60);
                (date(day, now(), zone), full_date(day, zone))
            }),
            [
                ("3 December".to_owned(), "3 December 2026".to_owned()),
                ("5 November 2025".to_owned(), "5 November 2025".to_owned())
            ]
        );
    }

    #[test]
    fn a_short_date_is_the_time_of_the_local_today_and_has_the_year_of_earlier_ones() {
        let tokyo = TimeZone::fixed(Offset::constant(9));
        for (minutes, zone, expected) in [
            (37, &TimeZone::UTC, "17:23"),
            (10 * 60, &tokyo, "Dec 10"),
            (2 * 24 * 60, &TimeZone::UTC, "Dec 8"),
            (400 * 24 * 60, &TimeZone::UTC, "Nov 5, 2025"),
        ] {
            assert_eq!(short(minutes_ago(minutes), now(), zone), expected);
        }
    }

    #[test]
    fn a_time_to_come_names_the_day_within_a_week_and_the_date_after_it() {
        for (hours, expected) in [
            (3, "Today, 21:00"),
            (14, "Tomorrow, 08:00"),
            (4 * 24, "Mon, 18:00"),
            (10 * 24, "Dec 20, 18:00"),
            (30 * 24, "Jan 9, 2027, 18:00"),
        ] {
            let time = now() + Duration::from_secs(hours * 60 * 60);
            assert_eq!(when(time, now(), &TimeZone::UTC), expected);
        }
    }

    /// The dates of 10 December 2026, 18:00 UTC, and before and after it.
    fn dates() -> [String; 10] {
        let zone = &TimeZone::UTC;
        let days_ago = |days: u64| minutes_ago(days * 24 * 60);
        let day_ago = |days| day(local(days_ago(days), zone).unwrap().date(), now(), zone);
        [
            short(days_ago(2), now(), zone),
            short(days_ago(400), now(), zone),
            happened(days_ago(1), now(), zone),
            day_ago(0),
            day_ago(2),
            day_ago(400),
            date(days_ago(7), now(), zone),
            full_date(days_ago(7), zone),
            sent(days_ago(1), now(), zone),
            when(now() + Duration::from_secs(4 * 24 * 60 * 60), now(), zone),
        ]
    }

    #[test]
    fn dates_and_times_follow_the_language() {
        in_russian();
        assert_eq!(
            dates(),
            [
                "8 дек.",
                "5 нояб. 2025 г.",
                "в среду",
                "Сегодня",
                "Вторник, 8 декабря",
                "Среда, 5 ноября 2025 г.",
                "3 декабря",
                "3 декабря 2026 г.",
                "Вчера, 18:00",
                "Пн, 18:00",
            ]
            .map(|date| {
                // A day stays on the line of its month, and "г." on that of its year.
                let mut shown = String::new();
                let words: Vec<&str> = date.split(' ').collect();
                for (index, word) in words.iter().enumerate() {
                    if index > 0 {
                        let kept = words[index - 1].parse::<u8>().is_ok() || *word == "г.";
                        shown.push(if kept { '\u{a0}' } else { ' ' });
                    }
                    shown.push_str(word);
                }
                shown
            })
        );
        in_the_test_language();
        assert_eq!(dates()[3..5], ["[Ţööðååý]", "[[Ţûûééšðååý] 8 [Ðééçéémbééŕ]]"]);
    }

    #[test]
    fn times_follow_the_systems_12_or_24_hours() {
        let shown = || [0, 6, 17, 20].map(|hours| time(minutes_ago(hours * 60 + 30), &TimeZone::UTC));
        let night = || time(minutes_ago(17 * 60 + 55), &TimeZone::UTC);
        assert_eq!(
            (shown(), hour_cycle()),
            (
                ["17:30", "11:30", "00:30", "21:30"].map(str::to_owned),
                HourCycle::H23
            )
        );
        use_twelve_hours();
        assert_eq!(
            (shown(), night(), hour_cycle()),
            (
                ["5:30 PM", "11:30 AM", "12:30 AM", "9:30 PM"].map(str::to_owned),
                "12:05 AM".to_owned(),
                HourCycle::H12
            )
        );
    }

    #[test]
    fn the_line_over_the_list_groups_its_count_but_in_english() {
        let shown = || plural!("list.unread", 3_339, count = list_count(3_339)).to_string();
        assert_eq!(shown(), "3339 unread");
        in_the_test_language();
        assert_eq!(shown(), "[3,339 ûûñŕééååð]");
    }

    #[test]
    fn numbers_and_sizes_follow_the_language() {
        let shown = || {
            let sizes = [1, 999, 1_500, 20_000_001].map(format_size);
            ([0, 999, 5_040, 1_234_567].map(number), sizes)
        };
        assert_eq!(
            shown(),
            (
                ["0", "999", "5,040", "1,234,567"].map(str::to_owned),
                ["1 byte", "999 bytes", "2 KB", "20.0 MB"].map(str::to_owned)
            )
        );
        in_russian();
        assert_eq!(
            shown(),
            (
                ["0", "999", "5\u{a0}040", "1\u{a0}234\u{a0}567"].map(str::to_owned),
                ["1 byte", "999 bytes", "2\u{a0}КБ", "20,0\u{a0}МБ"].map(str::to_owned)
            )
        );
    }

    #[test]
    fn a_sender_is_their_name_or_else_their_address() {
        assert_eq!(
            [
                sender(Some(&ada(Some("Ada Lovelace")))),
                sender(Some(&ada(None))),
                sender(Some(&ada(Some("  ")))),
            ],
            ["Ada Lovelace", "ada@example.org", "ada@example.org"]
        );
    }

    #[test]
    fn recipients_are_listed_by_name_or_else_address() {
        let bob = Address {
            name: None,
            email: "bob@example.org".into(),
        };
        assert_eq!(
            (recipients(&[ada(Some("Ada Lovelace")), bob]), recipients(&[])),
            ("Ada Lovelace, bob@example.org".into(), "(no recipients)".into())
        );
    }

    #[test]
    fn recipients_say_to_me_for_the_users_own_address() {
        let me = Address {
            name: Some("Me Myself".into()),
            email: "Me@Example.org".into(),
        };
        assert_eq!(
            [
                addressees(std::slice::from_ref(&me), &[], "me@example.org"),
                addressees(&[ada(Some("Ada"))], &[me], "me@example.org"),
                addressees(&[], &[], "me@example.org"),
            ],
            ["to me", "to Ada, me", "to nobody"]
        );
    }

    #[test]
    fn missing_senders_and_blank_subjects_say_so() {
        assert_eq!(
            (sender(None), subject(None), subject(Some(" \t"))),
            ("(no sender)".into(), "(no subject)".into(), "(no subject)".into())
        );
    }
}
