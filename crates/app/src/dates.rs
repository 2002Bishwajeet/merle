//! Dates as the message list and the reader show them.

use std::time::SystemTime;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// "18:00" today, "Dec 8" earlier this year, "Dec 8, 2025" before that.
pub(crate) fn short(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let (Some(date), Some(now)) = (local(date, zone), local(now, zone)) else {
        return String::new();
    };
    let format = if date.date() == now.date() {
        "%H:%M"
    } else if date.year() == now.year() {
        "%b %-d"
    } else {
        "%b %-d, %Y"
    };
    date.strftime(format).to_string()
}

/// When something in the past began, after "since": "18:00" today, "Wednesday" in the six days
/// before, then as [`short`].
pub(crate) fn began(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    match (local(date, zone), local(now, zone)) {
        (Some(day), Some(today)) if (1..=6).contains(&(today.date() - day.date()).get_days()) => {
            day.strftime("%A").to_string()
        }
        _ => short(date, now, zone),
    }
}

/// The same as when it happened: "at 18:00", "on Wednesday", "on Dec 8".
pub(crate) fn happened(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let preposition = if same_day(date, now, zone) { "at" } else { "on" };
    format!("{preposition} {}", began(date, now, zone))
}

/// [`happened`], with the day today too: "today at 18:00", "on Wednesday".
pub(crate) fn checked(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let today = if same_day(date, now, zone) { "today " } else { "" };
    format!("{today}{}", happened(date, now, zone))
}

fn same_day(date: SystemTime, now: SystemTime, zone: &TimeZone) -> bool {
    local(date, zone).map(|date| date.date()) == local(now, zone).map(|now| now.date())
}

/// "18:00", whatever the day.
pub(crate) fn time(date: SystemTime, zone: &TimeZone) -> String {
    local(date, zone).map_or_default(|date| date.strftime("%H:%M").to_string())
}

/// A day as the list heads it: "Today", "Yesterday", "Tuesday 8 December", and with the year
/// outside this one.
pub(crate) fn day(date: Date, now: SystemTime, zone: &TimeZone) -> String {
    let today = local(now, zone).map(|now| now.date());
    let format = match today {
        Some(today) if today == date => return "Today".to_owned(),
        Some(today) if today.yesterday().is_ok_and(|yesterday| yesterday == date) => {
            return "Yesterday".to_owned();
        }
        Some(today) if today.year() == date.year() => "%A %-d %B",
        _ => "%A %-d %B %Y",
    };
    date.strftime(format).to_string()
}

/// A day in a sentence: "3 December", and with the year outside this one.
pub(crate) fn date(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let (Some(date), Some(now)) = (local(date, zone), local(now, zone)) else {
        return String::new();
    };
    let format = if date.year() == now.year() {
        "%-d %B"
    } else {
        "%-d %B %Y"
    };
    date.strftime(format).to_string()
}

/// "3 December 2026", whatever the year.
pub(crate) fn full_date(date: SystemTime, zone: &TimeZone) -> String {
    local(date, zone).map_or_default(|date| date.strftime("%-d %B %Y").to_string())
}

/// When a message was sent, as the reader shows it: "Today, 18:00", "Tuesday 8 December, 18:00".
pub(crate) fn sent(date: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    local(date, zone).map_or_default(|local| {
        let (day, time) = (day(local.date(), now, zone), time(date, zone));
        format!("{day}, {time}")
    })
}

/// A time to come, as a snooze or a scheduled send shows it: "Today, 18:00", "Tomorrow, 08:00",
/// "Mon, 08:00" within the week, "Dec 24, 08:00" later this year, "Jan 4, 2027, 08:00" after.
pub(crate) fn when(at: SystemTime, now: SystemTime, zone: &TimeZone) -> String {
    let (Some(at), Some(now)) = (local(at, zone), local(now, zone)) else {
        return String::new();
    };
    let days = (at.date() - now.date()).get_days();
    let time = at.strftime("%H:%M");
    match days {
        0 => format!("Today, {time}"),
        1 => format!("Tomorrow, {time}"),
        2..=6 => at.strftime("%a, %H:%M").to_string(),
        _ if at.year() == now.year() => at.strftime("%b %-d, %H:%M").to_string(),
        _ => at.strftime("%b %-d, %Y, %H:%M").to_string(),
    }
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

    /// 10 December 2026, 18:00 UTC.
    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_796_925_600)
    }

    fn minutes_ago(minutes: u64) -> SystemTime {
        now() - Duration::from_secs(minutes * 60)
    }

    #[test]
    fn a_past_start_is_a_time_today_a_day_within_the_week_and_a_date_before_it() {
        let days = [0, 1, 6, 7, 400].map(|days| minutes_ago(days * 24 * 60 + 37));
        let zone = &TimeZone::UTC;
        assert_eq!(
            (
                days.map(|date| began(date, now(), zone)),
                days.map(|date| happened(date, now(), zone))
            ),
            (
                ["17:23", "Wednesday", "Friday", "Dec 3", "Nov 5, 2025"].map(str::to_owned),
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
    fn today_shows_the_time() {
        assert_eq!(short(minutes_ago(37), now(), &TimeZone::UTC), "17:23");
    }

    #[test]
    fn earlier_this_year_shows_month_and_day() {
        assert_eq!(short(minutes_ago(2 * 24 * 60), now(), &TimeZone::UTC), "Dec 8");
    }

    #[test]
    fn earlier_years_show_the_year() {
        assert_eq!(
            short(minutes_ago(400 * 24 * 60), now(), &TimeZone::UTC),
            "Nov 5, 2025"
        );
    }

    #[test]
    fn today_is_the_local_day() {
        let tokyo = TimeZone::fixed(Offset::constant(9));
        assert_eq!(short(minutes_ago(10 * 60), now(), &tokyo), "Dec 10");
    }

    fn hours_on(hours: u64) -> SystemTime {
        now() + Duration::from_secs(hours * 60 * 60)
    }

    #[test]
    fn a_time_later_today_says_today() {
        assert_eq!(when(hours_on(3), now(), &TimeZone::UTC), "Today, 21:00");
    }

    #[test]
    fn a_time_tomorrow_says_tomorrow() {
        assert_eq!(when(hours_on(14), now(), &TimeZone::UTC), "Tomorrow, 08:00");
    }

    #[test]
    fn a_time_within_the_week_names_the_day() {
        assert_eq!(when(hours_on(4 * 24), now(), &TimeZone::UTC), "Mon, 18:00");
    }

    #[test]
    fn a_time_further_on_has_the_date() {
        assert_eq!(when(hours_on(10 * 24), now(), &TimeZone::UTC), "Dec 20, 18:00");
    }

    #[test]
    fn a_time_next_year_has_the_year() {
        assert_eq!(
            when(hours_on(30 * 24), now(), &TimeZone::UTC),
            "Jan 9, 2027, 18:00"
        );
    }
}
