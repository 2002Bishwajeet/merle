//! The times offered to snooze a thread until, or to send a message at (#23).

use std::time::SystemTime;

use jiff::civil::{Date, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{RoundMode, Timestamp, ToSpan as _, Unit, ZonedDateTime, ZonedDateTimeRound};

/// The time "Tomorrow", "Next week" and a picked day start at.
pub const MORNING: Time = Time::constant(8, 0, 0, 0);

/// The presets offered at `now` in `zone`, soonest first: later today, three hours on rounded up
/// to the hour, while that is still today; tomorrow morning; and next week, the Monday after
/// tomorrow, in the morning.
pub fn presets(now: SystemTime, zone: &TimeZone) -> Vec<(&'static str, SystemTime)> {
    let Some(now) = local(now, zone) else {
        return Vec::new();
    };
    let on_the_hour = ZonedDateTimeRound::new()
        .smallest(Unit::Hour)
        .mode(RoundMode::Ceil);
    let later_today = now
        .checked_add(3.hours())
        .and_then(|later| later.round(on_the_hour))
        .ok()
        .filter(|later| later.date() == now.date());
    let tomorrow = now.date().tomorrow().ok();
    let next_week = tomorrow.and_then(|tomorrow| tomorrow.nth_weekday(1, Weekday::Monday).ok());
    let morning = |date: Date| date.to_datetime(MORNING).to_zoned_datetime(zone.clone()).ok();
    [
        ("Later today", later_today),
        ("Tomorrow", tomorrow.and_then(morning)),
        ("Next week", next_week.and_then(morning)),
    ]
    .into_iter()
    .filter_map(|(label, at)| Some((label, SystemTime::try_from(at?).ok()?)))
    .collect()
}

fn local(time: SystemTime, zone: &TimeZone) -> Option<ZonedDateTime> {
    Some(Timestamp::try_from(time).ok()?.to_zoned_datetime(zone.clone()))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use jiff::tz::Offset;

    use super::*;

    /// Thursday 10 December 2026 at `hour`:`minute` UTC.
    fn thursday(hour: u64, minute: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_796_860_800 + hour * 3600 + minute * 60)
    }

    fn shown(now: SystemTime, zone: &TimeZone) -> Vec<(&'static str, String)> {
        presets(now, zone)
            .into_iter()
            .filter_map(|(label, at)| {
                let at = local(at, zone)?;
                Some((label, at.datetime().to_string()))
            })
            .collect()
    }

    #[test]
    fn in_the_morning_every_preset_is_offered() {
        assert_eq!(
            shown(thursday(10, 20), &TimeZone::UTC),
            [
                ("Later today", "2026-12-10T14:00:00".into()),
                ("Tomorrow", "2026-12-11T08:00:00".into()),
                ("Next week", "2026-12-14T08:00:00".into()),
            ]
        );
    }

    #[test]
    fn late_in_the_evening_later_today_is_not_offered() {
        let labels: Vec<_> = shown(thursday(21, 30), &TimeZone::UTC)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(labels, ["Tomorrow", "Next week"]);
    }

    #[test]
    fn on_sunday_next_week_is_the_monday_after_tomorrow() {
        let sunday = thursday(10, 0) + Duration::from_secs(3 * 24 * 3600);
        assert_eq!(
            shown(sunday, &TimeZone::UTC)[2],
            ("Next week", "2026-12-21T08:00:00".into())
        );
    }

    #[test]
    fn mornings_are_in_the_local_time_zone() {
        let india = TimeZone::fixed(Offset::from_seconds(5 * 3600 + 1800).unwrap());
        assert_eq!(
            shown(thursday(17, 0), &india)[0],
            ("Tomorrow", "2026-12-11T08:00:00".into())
        );
    }
}
