//! When to snooze a thread until, or send a message at (#23): a few presets to pick from with the
//! keyboard, or a day on a calendar and a time.

use std::rc::Rc;
use std::time::SystemTime;

use gpui_kit::component::calendar::{Calendar, CalendarState, Date, Matcher};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::time_field::{TimeField, TimeFieldState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{App, AppContext as _, ParentElement as _, SharedString, Styled as _, Window, div};
use jiff::civil::{Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{RoundMode, ToSpan as _, Unit, ZonedDateTimeRound};

use crate::format;
use crate::theme::{StyledText as _, TextRole};

/// The time "Tomorrow", "Next week" and a picked day start at.
const MORNING: Time = Time::constant(8, 0, 0, 0);

type OnPick = Rc<dyn Fn(SystemTime, &mut Window, &mut App)>;

/// The presets offered at `now` in `zone`, soonest first: later today, three hours on rounded up
/// to the hour, while that is still today; tomorrow morning; and next week, the Monday after
/// tomorrow, in the morning.
pub(crate) fn presets(now: SystemTime, zone: &TimeZone) -> Vec<(SharedString, SystemTime)> {
    let Some(now) = format::local(now, zone) else {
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
    let morning = |date: jiff::civil::Date| date.to_datetime(MORNING).to_zoned_datetime(zone.clone()).ok();
    [
        (text!("later.today"), later_today),
        (text!("later.tomorrow"), tomorrow.and_then(morning)),
        (text!("later.next_week"), next_week.and_then(morning)),
    ]
    .into_iter()
    .filter_map(|(label, at)| Some((label, SystemTime::try_from(at?).ok()?)))
    .collect()
}

/// Opens the presets over the window, filtered as you type, with a last entry that picks a day
/// and time instead. `placeholder` asks the question ("Snooze until…"), and `ok` names the button
/// that confirms a picked day ("Snooze"). `on_pick` runs with the time chosen.
pub(crate) fn pick(
    placeholder: SharedString,
    ok: SharedString,
    on_pick: impl Fn(SystemTime, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let zone = TimeZone::system();
    let now = SystemTime::now();
    let presets = Rc::new(presets(now, &zone));
    let on_pick: OnPick = Rc::new(on_pick);
    let state = cx.new(|cx| CommandState::new(window, cx));
    let command = state.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let items: Vec<_> = presets
            .iter()
            .map(|(label, at)| item(label.clone(), format::when(*at, now, &zone)))
            .chain([item(text!("later.pick"), String::new())])
            .collect();
        let (presets, on_pick) = (presets.clone(), on_pick.clone());
        let (question, ok) = (placeholder.clone(), ok.clone());
        dialog.close_button(false).child(
            Command::new(&command)
                .items(items)
                .placeholder(placeholder.clone())
                .on_confirm(move |index, window, cx| {
                    window.close_dialog(cx);
                    let (question, ok, on_pick) = (question.clone(), ok.clone(), on_pick.clone());
                    match presets.get(index.row) {
                        Some(&(_, at)) => window.defer(cx, move |window, cx| on_pick(at, window, cx)),
                        None => window.defer(cx, move |window, cx| {
                            pick_day(question, ok, on_pick, window, cx);
                        }),
                    }
                }),
        )
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}

fn item(label: SharedString, when: String) -> CommandItem {
    let when = SharedString::from(when);
    CommandItem::new().label(label.clone()).child(move |_, cx| {
        h_flex().w_full().justify_between().child(label.clone()).child(
            div()
                .text_role(TextRole::Chrome)
                .text_color(cx.theme().muted_foreground)
                .child(when.clone()),
        )
    })
}

/// A day on a calendar, from today on, and a time, tomorrow morning to start with.
fn pick_day(title: SharedString, ok: SharedString, on_pick: OnPick, window: &mut Window, cx: &mut App) {
    let zone = TimeZone::system();
    let Some(today) = format::local(SystemTime::now(), &zone).map(|now| now.date()) else {
        return;
    };
    let calendar = cx.new(|cx| {
        let mut calendar =
            CalendarState::new(window, cx).disabled_matcher(Matcher::interval(Some(today), None));
        if let Ok(tomorrow) = today.tomorrow() {
            calendar.set_date(Date::Single(Some(tomorrow)), window, cx);
        }
        calendar
    });
    let time = cx.new(|cx| {
        let mut time = TimeFieldState::new(window, cx).hour_cycle(format::hour_cycle());
        time.set_time(MORNING, window, cx);
        time
    });
    let (day, at) = (calendar, time);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let space = cx.theme().spacing_tokens();
        let (calendar, time, on_pick, zone) = (day.clone(), at.clone(), on_pick.clone(), zone.clone());
        alert
            .title(title.replace('\u{2026}', ""))
            .description(
                v_flex().gap(space.md).child(Calendar::new(&day)).child(
                    h_flex()
                        .gap(space.sm)
                        .child(div().text_role(TextRole::Chrome).child(text!("later.time")))
                        .child(TimeField::new(&at)),
                ),
            )
            .ok_text(ok.clone())
            .cancel_text(text!("dialog.cancel"))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let day = calendar.read(cx).date().start();
                let picked = day
                    .and_then(|day| {
                        day.to_datetime(time.read(cx).time())
                            .to_zoned_datetime(zone.clone())
                            .ok()
                    })
                    .and_then(|at| SystemTime::try_from(at).ok());
                match picked {
                    Some(at) if at > SystemTime::now() => {
                        let on_pick = on_pick.clone();
                        window.defer(cx, move |window, cx| on_pick(at, window, cx));
                        true
                    }
                    Some(_) => {
                        window.push_notification(text!("later.passed"), cx);
                        false
                    }
                    None => {
                        window.push_notification(text!("later.no_day"), cx);
                        false
                    }
                }
            })
    });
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

    fn shown(now: SystemTime, zone: &TimeZone) -> Vec<(SharedString, String)> {
        presets(now, zone)
            .into_iter()
            .filter_map(|(label, at)| {
                let at = format::local(at, zone)?;
                Some((label, at.datetime().to_string()))
            })
            .collect()
    }

    #[test]
    fn in_the_morning_every_preset_is_offered() {
        assert_eq!(
            shown(thursday(10, 20), &TimeZone::UTC),
            [
                ("Later today".into(), "2026-12-10T14:00:00".into()),
                ("Tomorrow".into(), "2026-12-11T08:00:00".into()),
                ("Next week".into(), "2026-12-14T08:00:00".into()),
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
            ("Next week".into(), "2026-12-21T08:00:00".into())
        );
    }

    #[test]
    fn mornings_are_in_the_local_time_zone() {
        let india = TimeZone::fixed(Offset::from_seconds(5 * 3600 + 1800).unwrap());
        assert_eq!(
            shown(thursday(17, 0), &india)[0],
            ("Tomorrow".into(), "2026-12-11T08:00:00".into())
        );
    }
}
