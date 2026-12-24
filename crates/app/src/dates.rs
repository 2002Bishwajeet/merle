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
