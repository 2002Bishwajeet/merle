//! When to snooze a thread until, or send a message at (#23): a few presets to pick from with the
//! keyboard, or a day on a calendar and a time.

use std::rc::Rc;
use std::time::SystemTime;

use gpui_kit::component::calendar::{Calendar, CalendarState, Date, Matcher};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::time_field::{TimeField, TimeFieldState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{App, AppContext as _, ParentElement as _, SharedString, Styled as _, Window, div};
use jiff::tz::TimeZone;
use mail_service::later::{MORNING, presets};

use crate::format;
use crate::theme::{StyledText as _, TextRole};

const CUSTOM: &str = "Pick a date and time\u{2026}";

type OnPick = Rc<dyn Fn(SystemTime, &mut Window, &mut App)>;

/// Opens the presets over the window, filtered as you type, with a last entry that picks a day
/// and time instead. `placeholder` asks the question ("Snooze until…"), and `ok` names the button
/// that confirms a picked day ("Snooze"). `on_pick` runs with the time chosen.
pub(crate) fn pick(
    placeholder: &'static str,
    ok: &'static str,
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
            .map(|&(label, at)| item(label, format::when(at, now, &zone)))
            .chain([item(CUSTOM, String::new())])
            .collect();
        let (presets, on_pick) = (presets.clone(), on_pick.clone());
        dialog.close_button(false).child(
            Command::new(&command)
                .items(items)
                .placeholder(placeholder)
                .on_confirm(move |index, window, cx| {
                    window.close_dialog(cx);
                    let on_pick = on_pick.clone();
                    match presets.get(index.row) {
                        Some(&(_, at)) => window.defer(cx, move |window, cx| on_pick(at, window, cx)),
                        None => window.defer(cx, move |window, cx| {
                            pick_day(placeholder, ok, on_pick, window, cx);
                        }),
                    }
                }),
        )
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}

fn item(label: &'static str, when: String) -> CommandItem {
    let when = SharedString::from(when);
    CommandItem::new().label(label).child(move |_, cx| {
        h_flex().w_full().justify_between().child(label).child(
            div()
                .text_role(TextRole::Chrome)
                .text_color(cx.theme().muted_foreground)
                .child(when.clone()),
        )
    })
}

/// A day on a calendar, from today on, and a time, tomorrow morning to start with.
fn pick_day(title: &'static str, ok: &'static str, on_pick: OnPick, window: &mut Window, cx: &mut App) {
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
            .title(title.trim_end_matches('\u{2026}'))
            .description(
                v_flex().gap(space.md).child(Calendar::new(&day)).child(
                    h_flex()
                        .gap(space.sm)
                        .child(div().text_role(TextRole::Chrome).child("Time"))
                        .child(TimeField::new(&at)),
                ),
            )
            .ok_text(ok)
            .cancel_text("Cancel")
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
                        window.push_notification("Pick a time that hasn't passed yet.", cx);
                        false
                    }
                    None => {
                        window.push_notification("Pick a day.", cx);
                        false
                    }
                }
            })
    });
}
