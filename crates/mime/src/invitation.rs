//! Invitations to meetings: the `text/calendar` part of a message (iMIP, RFC 6047) as the reader shows it, and the
//! answer to it (iTIP, RFC 5546). Recurrence rules are only read for what a sentence
//! says of them, never expanded.
//!
//! `Property::read`, `Property::moment` and `unescaped` are adapted from Overlook's
//! `crates/overlook-core/src/ics.rs` (MIT), see THIRD_PARTY_NOTICES.md.

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;
use std::time::SystemTime;

use engine::{Address, Attendance, is_format_char, is_valid_email};
use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, SpanRelativeTo, Timestamp};

use crate::{ParsedMessage, with_part_contents};

/// The most bytes read of a calendar part; a larger one is only an attachment.
pub(crate) const MAX_CALENDAR_BYTES: usize = 1 << 20;
/// The most characters shown of a title, a place or a name.
const MAX_TEXT: usize = 500;
/// The most bytes of an identifier: a longer one can't be answered under.
pub(crate) const MAX_ID: usize = 1024;
/// The longest line written, in bytes, without its line end (RFC 5545 §3.1).
const MAX_LINE: usize = 75;

/// A meeting someone invites the user to, changes or cancels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation {
    /// Names the meeting in every message about it.
    pub uid: String,
    /// The one meeting of a series it is about, by when that was planned; `None` for all of them.
    pub occurrence: Option<Moment>,
    /// Counts the organiser's changes.
    pub sequence: u32,
    /// When it was written, which orders two with the same `sequence`.
    pub stamp: Option<Timestamp>,
    pub cancelled: bool,
    pub title: Option<String>,
    /// Only a cancellation may leave it out.
    pub starts: Option<Moment>,
    /// After its last moment: the day after the last of a meeting of whole days.
    pub ends: Option<Moment>,
    pub place: Option<String>,
    pub organizer: Option<Address>,
    /// The people invited, without rooms and equipment.
    pub guests: Vec<Address>,
    pub repeats: Option<Repeats>,
    /// The part of the message it was read from, as [`crate::Attachment::part`] names it.
    pub part: Vec<u32>,
}

/// How a meeting repeats, as far as a sentence can say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeats {
    pub every: Every,
    pub until: Option<Until>,
}

impl Repeats {
    const SOMEHOW: Repeats = Repeats {
        every: Every::Somehow,
        until: None,
    };
}

/// In English: "Every 2 weeks on Monday and Wednesday, until 29 June 2027".
impl fmt::Display for Repeats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let every = |count: u32, unit: &str| match count {
            1 => format!("Every {unit}"),
            _ => format!("Every {count} {unit}s"),
        };
        match &self.every {
            Every::Somehow => f.write_str("Repeats")?,
            Every::Days(days) => f.write_str(&every(*days, "day"))?,
            Every::WorkingDay => f.write_str("Every weekday")?,
            Every::Weeks(weeks, days) => {
                f.write_str(&every(*weeks, "week"))?;
                let names: Vec<_> = days.iter().map(|&day| day_name(day)).collect();
                match names.split_last() {
                    None => {}
                    Some((day, [])) => write!(f, " on {day}")?,
                    Some((last, others)) => write!(f, " on {} and {last}", others.join(", "))?,
                }
            }
            Every::Months(months, None) => f.write_str(&every(*months, "month"))?,
            Every::Months(months, Some((nth, day))) => {
                let nth = match nth {
                    1 => "first",
                    2 => "second",
                    3 => "third",
                    4 => "fourth",
                    5 => "fifth",
                    _ => "last",
                };
                write!(f, "{} on the {nth} {}", every(*months, "month"), day_name(*day))?;
            }
            Every::Years(years) => f.write_str(&every(*years, "year"))?,
        }
        match self.until {
            None => Ok(()),
            Some(Until::Times(1)) => f.write_str(", once"),
            Some(Until::Times(times)) => write!(f, ", {times} times"),
            Some(Until::Day(day)) => write!(f, ", until {}", day.strftime("%-d %B %Y")),
        }
    }
}

fn day_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

/// What lies between one time of a meeting and the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Every {
    /// None of the others says it.
    Somehow,
    Days(u32),
    /// From Monday to Friday.
    WorkingDay,
    /// On these days of the week, or for none on that of the first time.
    Weeks(u32, Vec<Weekday>),
    /// On the first to fifth such day of the month, or the last for -1; for none on the date of the first time.
    Months(u32, Option<(i8, Weekday)>),
    Years(u32),
}

/// When a meeting stops repeating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    Times(u32),
    Day(Date),
}

/// When a meeting starts or ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moment {
    Day(Date),
    At(Timestamp),
    /// The time where the reader is, or in the `zone` named, which nobody here knows.
    Local {
        at: DateTime,
        zone: Option<String>,
    },
}

/// `2026-12-30`, `2026-12-30T13:00:00Z`, or `2026-12-30T13:00:00` with the zone after a space.
impl fmt::Display for Moment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Moment::Day(day) => day.fmt(f),
            Moment::At(at) => at.fmt(f),
            Moment::Local { at, zone: None } => at.fmt(f),
            Moment::Local { at, zone: Some(zone) } => write!(f, "{at} {zone}"),
        }
    }
}

/// Reads what [`Display`](fmt::Display) wrote.
impl FromStr for Moment {
    type Err = jiff::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Some((at, zone)) = text.split_once(' ') {
            let zone = Some(zone.to_owned());
            return Ok(Moment::Local {
                at: at.parse()?,
                zone,
            });
        }
        if text.ends_with('Z') {
            return Ok(Moment::At(text.parse()?));
        }
        match text.contains('T') {
            true => Ok(Moment::Local {
                at: text.parse()?,
                zone: None,
            }),
            false => Ok(Moment::Day(text.parse()?)),
        }
    }
}

impl Invitation {
    /// The invitation, change or cancellation in the calendar `text`, the `part` of a message, whose
    /// Content-Type names `method`. `None` for any other calendar, and for one without what an answer and a
    /// card need.
    pub(crate) fn read(text: &str, method: Option<&str>, part: Vec<u32>) -> Option<Invitation> {
        let text = unfolded(text);
        let Calendar {
            method: own,
            zones,
            event,
        } = Calendar::of(&text);
        let cancelled = match own.or(method)? {
            method if method.eq_ignore_ascii_case("REQUEST") => false,
            method if method.eq_ignore_ascii_case("CANCEL") => true,
            _ => return None,
        };
        let event = event?;
        let moment = |property: &Property| property.moment(&zones);
        let starts = event.starts.as_ref().and_then(moment);
        if starts.is_none() && !cancelled {
            return None;
        }
        let ends = match &event.ends {
            Some(ends) => moment(ends),
            None => starts
                .as_ref()
                .zip(event.lasts)
                .and_then(|(starts, lasts)| starts.after(lasts)),
        };
        Some(Invitation {
            uid: event
                .uid
                .filter(|uid| !uid.is_empty() && uid.len() <= MAX_ID && !uid.contains(char::is_control))?
                .to_owned(),
            occurrence: match &event.occurrence {
                Some(occurrence) => Some(moment(occurrence)?),
                None => None,
            },
            sequence: event.sequence.and_then(|n| n.parse().ok()).unwrap_or(0),
            stamp: event
                .stamp
                .as_ref()
                .and_then(moment)
                .and_then(|stamp| match stamp {
                    Moment::At(at) => Some(at),
                    _ => None,
                }),
            cancelled,
            title: event.title.and_then(shown),
            ends,
            place: event.place.and_then(shown),
            organizer: event.organizer.as_ref().and_then(Property::person),
            guests: event.guests,
            repeats: match event.rule {
                Some(rule) => Some(repeats(rule, |until| {
                    last_day(until, event.starts.as_ref(), &zones)
                })),
                None => event.repeats.then_some(Repeats::SOMEHOW),
            },
            starts,
            part,
        })
    }

    /// The calendar that answers it for `guest` (RFC 5546 §3.2.3): only them, with their `answer`. `None`
    /// without an organiser to tell.
    pub fn reply(&self, guest: &Address, answer: Attendance, now: SystemTime) -> Option<String> {
        let organizer = self.organizer.as_ref()?;
        let answer = match answer {
            Attendance::Accepted => "ACCEPTED",
            Attendance::Tentative => "TENTATIVE",
            Attendance::Declined => "DECLINED",
        };
        let now = Timestamp::try_from(now).unwrap_or(Timestamp::UNIX_EPOCH);
        let mut lines = vec![
            "BEGIN:VCALENDAR".to_owned(),
            "PRODID:-//Merle//Merle//EN".to_owned(),
            "VERSION:2.0".to_owned(),
            "METHOD:REPLY".to_owned(),
            "BEGIN:VEVENT".to_owned(),
            format!("UID:{}", self.uid),
            format!("DTSTAMP:{}", now.strftime("%Y%m%dT%H%M%SZ")),
            format!("SEQUENCE:{}", self.sequence),
            person_line("ORGANIZER", organizer, ""),
            person_line("ATTENDEE", guest, &format!(";PARTSTAT={answer}")),
        ];
        lines.extend(self.starts.iter().map(|starts| moment_line("DTSTART", starts)));
        lines.extend(self.ends.iter().map(|ends| moment_line("DTEND", ends)));
        lines.extend(self.occurrence.iter().map(|at| moment_line("RECURRENCE-ID", at)));
        lines.extend(
            self.title
                .iter()
                .map(|title| format!("SUMMARY:{}", escaped(title))),
        );
        lines.extend(["END:VEVENT".to_owned(), "END:VCALENDAR".to_owned()]);
        Some(lines.iter().map(|line| folded(line)).collect())
    }
}

impl Moment {
    fn after(&self, lasts: Span) -> Option<Moment> {
        Some(match self {
            Moment::Day(day) => Moment::Day(day.checked_add(lasts).ok()?),
            Moment::At(at) => {
                let lasts = lasts.to_duration(SpanRelativeTo::days_are_24_hours()).ok()?;
                Moment::At(at.checked_add(lasts).ok()?)
            }
            Moment::Local { at, zone } => Moment::Local {
                at: at.checked_add(lasts).ok()?,
                zone: zone.clone(),
            },
        })
    }
}

/// What of a calendar's text an invitation is read from.
#[derive(Default)]
struct Calendar<'t> {
    method: Option<&'t str>,
    zones: Vec<Zone<'t>>,
    event: Option<Event<'t>>,
}

#[derive(Default)]
struct Event<'t> {
    uid: Option<&'t str>,
    occurrence: Option<Property<'t>>,
    sequence: Option<&'t str>,
    stamp: Option<Property<'t>>,
    title: Option<&'t str>,
    starts: Option<Property<'t>>,
    ends: Option<Property<'t>>,
    lasts: Option<Span>,
    place: Option<&'t str>,
    organizer: Option<Property<'t>>,
    guests: Vec<Address>,
    rule: Option<&'t str>,
    repeats: bool,
}

/// A calendar's `text` with each property on one line.
pub(crate) fn unfolded(text: &str) -> String {
    text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "")
}

/// Hands each line of the unfolded `text` to `each`, after the component it is in, and returns the time zones
/// described there. `BEGIN` is in the component around the one it opens, `END` in the one it closes.
pub(crate) fn read_lines<'t>(text: &'t str, mut each: impl FnMut(&'t str, Property<'t>)) -> Vec<Zone<'t>> {
    let mut zones: Vec<Zone> = Vec::new();
    let mut open: Vec<&str> = Vec::new();
    for property in text.lines().filter_map(Property::read) {
        let inside = open.last().copied().unwrap_or_default();
        if property.is("BEGIN") {
            match property.value {
                "VTIMEZONE" => zones.push(Zone::default()),
                "STANDARD" | "DAYLIGHT" if inside == "VTIMEZONE" => {
                    if let Some(zone) = zones.last_mut() {
                        zone.observances.push(Observance::default());
                    }
                }
                _ => {}
            }
            open.push(property.value);
        } else if property.is("END") {
            open.pop();
        } else if let Some(zone) = zones.last_mut() {
            match inside {
                "VTIMEZONE" if property.is("TZID") => zone.id = Some(property.value),
                "STANDARD" | "DAYLIGHT" => zone.take(property),
                _ => {}
            }
        }
        each(inside, property);
    }
    for zone in &mut zones {
        zone.settle();
    }
    zones
}

/// One line of a calendar or a vCard: `name;params:value`.
#[derive(Clone, Copy)]
pub(crate) struct Property<'t> {
    pub(crate) name: &'t str,
    pub(crate) params: &'t str,
    pub(crate) value: &'t str,
}

/// How a property tells the time. The names of zones are as they are [`shown`].
#[derive(Clone)]
pub(crate) enum Clock<'c> {
    /// Whole days.
    Days,
    Utc,
    /// That of the zone named, which the time zone database has.
    Known(TimeZone, Option<String>),
    /// That of the zone named, which the calendar describes.
    Described(&'c Zone<'c>, Option<String>),
    /// That where the reader is, or in the zone named, which nobody here knows.
    Local(Option<String>),
}

/// How the dates of one property tell the time: each by the zone, unless it is a day or in UTC.
pub(crate) struct Clocks<'c> {
    days: bool,
    zone: Clock<'c>,
}

impl<'c> Clocks<'c> {
    /// The clock that the date `value` is told by.
    pub(crate) fn of(&self, value: &str) -> Clock<'c> {
        if self.days || value.len() == 8 {
            Clock::Days
        } else if value.ends_with('Z') {
            Clock::Utc
        } else {
            self.zone.clone()
        }
    }
}

impl Clock<'_> {
    /// What it shows at the time that `value` says by it, midnight for a day.
    pub(crate) fn read(&self, value: &str) -> Option<DateTime> {
        match self {
            Clock::Days => {
                let day = Date::strptime("%Y%m%d", value).ok()?;
                Some(day.to_datetime(Time::midnight()))
            }
            Clock::Utc => civil(value.strip_suffix('Z')?),
            _ => civil(value),
        }
    }

    /// How much work it is to tell when it shows a time, for each of which a described zone goes through its rules.
    pub(crate) fn steps(&self) -> usize {
        match self {
            Clock::Described(zone, _) if !zone.unclear => 1 + zone.each_year.len(),
            _ => 1,
        }
    }

    /// When it shows `at`.
    pub(crate) fn moment(&self, at: DateTime) -> Option<Moment> {
        let (known, zone) = match self {
            Clock::Days => return Some(Moment::Day(at.date())),
            Clock::Utc => return Some(Moment::At(Offset::UTC.to_timestamp(at).ok()?)),
            Clock::Known(zone, name) => {
                let at = at.to_zoned_datetime(zone.clone()).ok();
                (at.map(|at| at.timestamp()), name)
            }
            Clock::Described(zone, name) => {
                let offset = zone.offset(at);
                (offset.and_then(|offset| offset.to_timestamp(at).ok()), name)
            }
            Clock::Local(name) => (None, name),
        };
        Some(match known {
            Some(at) => Moment::At(at),
            None => Moment::Local {
                at,
                zone: zone.clone(),
            },
        })
    }

    /// What it shows `at` that time, for one of a zone that is known here.
    pub(crate) fn shows(&self, at: Timestamp) -> Option<DateTime> {
        match self {
            Clock::Utc => Some(Offset::UTC.to_datetime(at)),
            Clock::Known(zone, _) => Some(at.to_zoned_datetime(zone.clone()).datetime()),
            Clock::Described(zone, _) => {
                let near = zone.offset(Offset::UTC.to_datetime(at))?.to_datetime(at);
                Some(zone.offset(near)?.to_datetime(at))
            }
            Clock::Days | Clock::Local(_) => None,
        }
    }
}

impl<'t> Property<'t> {
    pub(crate) fn read(line: &'t str) -> Option<Property<'t>> {
        let named = line.find([';', ':'])?;
        let (name, rest) = line.split_at(named);
        let mut quoted = false;
        let value = rest.find(|c| {
            quoted ^= c == '"';
            c == ':' && !quoted
        })?;
        Some(Property {
            name,
            params: &rest[..value],
            value: rest[value + 1..].trim(),
        })
    }

    /// Each date of a list of them.
    pub(crate) fn each(&self) -> impl Iterator<Item = Property<'t>> + use<'t> {
        let dates = *self;
        dates.value.split(',').map(move |value| Property {
            value: value.trim(),
            ..dates
        })
    }

    pub(crate) fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    /// Its parameters as they are written, after an empty one.
    pub(crate) fn each_param(&self) -> impl Iterator<Item = &'t str> + use<'t> {
        let mut quoted = false;
        self.params.split(move |c| {
            quoted ^= c == '"';
            c == ';' && !quoted
        })
    }

    pub(crate) fn param(&self, name: &str) -> Option<&'t str> {
        self.each_param()
            .filter_map(|param| param.split_once('='))
            .find(|(named, _)| named.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim_matches('"'))
    }

    /// When it says, in the zone it names, which one of `zones` may describe.
    pub(crate) fn moment(&self, zones: &[Zone<'_>]) -> Option<Moment> {
        let clock = self.clock(zones);
        clock.moment(clock.read(self.value)?)
    }

    /// The clock its time is told by.
    pub(crate) fn clock<'c>(&self, zones: &'c [Zone<'c>]) -> Clock<'c>
    where
        't: 'c,
    {
        self.clocks(zones).of(self.value)
    }

    /// The clocks of each of its dates.
    pub(crate) fn clocks<'c>(&self, zones: &'c [Zone<'c>]) -> Clocks<'c>
    where
        't: 'c,
    {
        Clocks {
            days: self
                .param("VALUE")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("DATE")),
            zone: self.zone(zones),
        }
    }

    /// The clock of the zone it names, which one of `zones` may describe.
    pub(crate) fn zone<'c>(&self, zones: &'c [Zone<'c>]) -> Clock<'c>
    where
        't: 'c,
    {
        let id = self
            .param("TZID")
            .filter(|id| !id.is_empty() && id.len() <= MAX_ID && !id.contains(char::is_control));
        let Some(id) = id else {
            return Clock::Local(None);
        };
        let name = shown(id);
        match TimeZone::get(id) {
            Ok(zone) => Clock::Known(zone, name),
            Err(_) => match zones.iter().find(|zone| zone.id == Some(id)) {
                Some(zone) => Clock::Described(zone, name),
                None => Clock::Local(name),
            },
        }
    }

    /// Who is invited, for someone and not a room or a thing.
    pub(crate) fn guest(&self) -> Option<Address> {
        let thing = self
            .param("CUTYPE")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("ROOM") || kind.eq_ignore_ascii_case("RESOURCE"));
        self.person().filter(|_| !thing)
    }

    /// The person a `mailto:` names.
    pub(crate) fn person(&self) -> Option<Address> {
        let mailto = self
            .value
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"));
        let email = match mailto {
            true => self.value[7..].trim(),
            false => self.param("EMAIL")?,
        };
        (is_valid_email(email) && email.len() <= MAX_ID && !email.contains(char::is_control)).then(|| {
            Address {
                name: self
                    .param("CN")
                    .and_then(shown)
                    .filter(|name| !name.eq_ignore_ascii_case(email)),
                email: email.to_owned(),
            }
        })
    }
}

pub(crate) fn civil(text: &str) -> Option<DateTime> {
    DateTime::strptime("%Y%m%dT%H%M%S", text).ok()
}

impl<'t> Calendar<'t> {
    /// Reads the unfolded lines of `text`: the time zones, and the event of a whole series or else the first.
    fn of(text: &'t str) -> Calendar<'t> {
        let mut calendar = Calendar::default();
        let mut event = Event::default();
        let mut invited = HashSet::new();
        calendar.zones = read_lines(text, |inside, property| {
            if property.is("BEGIN") {
                if property.value == "VEVENT" {
                    (event, invited) = Default::default();
                }
            } else if property.is("END") {
                let better = calendar
                    .event
                    .as_ref()
                    .is_none_or(|kept| kept.occurrence.is_some() && event.occurrence.is_none());
                if inside == "VEVENT" && better {
                    calendar.event = Some(std::mem::take(&mut event));
                }
            } else if inside == "VEVENT" {
                event.take(property, &mut invited);
            } else if inside == "VCALENDAR" && property.is("METHOD") {
                calendar.method = Some(property.value);
            }
        });
        calendar
    }
}

impl<'t> Event<'t> {
    fn take(&mut self, property: Property<'t>, invited: &mut HashSet<String>) {
        let value = property.value;
        match property.name.to_ascii_uppercase().as_str() {
            "UID" => self.uid = Some(value),
            "RECURRENCE-ID" => self.occurrence = Some(property),
            "SEQUENCE" => self.sequence = Some(value),
            "DTSTAMP" => self.stamp = Some(property),
            "SUMMARY" => self.title = Some(value),
            "DTSTART" => self.starts = Some(property),
            "DTEND" => self.ends = Some(property),
            "DURATION" => self.lasts = value.parse().ok(),
            "LOCATION" => self.place = Some(value),
            "ORGANIZER" => self.organizer = Some(property),
            "RRULE" => self.rule = Some(value),
            "RDATE" => self.repeats = true,
            "ATTENDEE" => {
                let guest = property.guest();
                self.guests
                    .extend(guest.filter(|guest| invited.insert(guest.email.to_lowercase())));
            }
            _ => {}
        }
    }
}

/// A time zone the calendar describes itself (RFC 5545 §3.6.5), as Outlook's are, which it names as Windows does.
#[derive(Default)]
pub(crate) struct Zone<'t> {
    id: Option<&'t str>,
    /// Those read so far, until they are settled.
    observances: Vec<Observance>,
    /// The dates one began on, in order, each with its place among them.
    dates: Vec<(DateTime, usize, Offset)>,
    /// Those that begin each year.
    each_year: Vec<EachYear>,
    /// It has a rule that isn't one of [`Yearly`]'s, or too many, so what time it is there isn't known.
    unclear: bool,
}

/// Standard or summer time: when it began, or begins each year, and how far it is from UTC.
#[derive(Default)]
struct Observance {
    first: Option<DateTime>,
    began: Vec<DateTime>,
    yearly: Option<Yearly>,
    offset: Option<Offset>,
}

/// On the `nth` `weekday` of `month` each year, from the end when negative.
struct Yearly {
    month: i8,
    nth: i8,
    weekday: Weekday,
    until: Option<DateTime>,
}

/// An observance that begins each year.
struct EachYear {
    yearly: Yearly,
    since: DateTime,
    time: Time,
    place: usize,
    offset: Offset,
}

/// The most yearly changes read of a time zone, as each is looked at for every time there. A real one has about ten.
const MAX_YEARLY: usize = 64;

impl Zone<'_> {
    fn take(&mut self, property: Property<'_>) {
        let Some(observance) = self.observances.last_mut() else {
            return;
        };
        if property.is("DTSTART") {
            let first = civil(property.value);
            observance.first = first.or(observance.first);
            observance.began.extend(first);
        } else if property.is("RDATE") {
            observance
                .began
                .extend(property.value.split(',').filter_map(civil));
        } else if property.is("TZOFFSETTO") {
            observance.offset = offset(property.value);
        } else if property.is("RRULE") {
            observance.yearly = Yearly::read(property.value);
            self.unclear |= observance.yearly.is_none();
        }
    }

    /// Orders what was read, so that [`Zone::offset`] needn't go through all of it.
    fn settle(&mut self) {
        for (place, observance) in std::mem::take(&mut self.observances).into_iter().enumerate() {
            let began = observance.began;
            let (Some(offset), Some(since)) = (observance.offset, began.iter().min().copied()) else {
                continue;
            };
            let time = observance.first.unwrap_or(began[0]).time();
            self.each_year.extend(observance.yearly.map(|yearly| EachYear {
                yearly,
                since,
                time,
                place,
                offset,
            }));
            self.dates.extend(began.into_iter().map(|at| (at, place, offset)));
        }
        self.dates.sort_unstable();
        self.unclear |= self.each_year.len() > MAX_YEARLY;
    }

    /// How far the zone is from UTC when its clocks show `at`.
    fn offset(&self, at: DateTime) -> Option<Offset> {
        if self.unclear {
            return None;
        }
        let past = self.dates.partition_point(|(began, ..)| *began <= at);
        let last = self.dates[..past].last().copied();
        let yearly = self
            .each_year
            .iter()
            .filter_map(|each| Some((each.began(at)?, each.place, each.offset)));
        let (.., offset) = yearly.chain(last).max()?;
        Some(offset)
    }
}

impl EachYear {
    /// When it last began by `at`.
    fn began(&self, at: DateTime) -> Option<DateTime> {
        if at < self.since {
            return None;
        }
        let yearly = &self.yearly;
        let by = yearly.until.map_or(at, |until| until.min(at));
        [by.year(), by.year() - 1].into_iter().find_map(|year| {
            let month = Date::new(year, yearly.month, 1).ok()?;
            let day = month.nth_weekday_of_month(yearly.nth, yearly.weekday).ok()?;
            Some(day.to_datetime(self.time)).filter(|began| *began <= by)
        })
    }
}

impl Yearly {
    fn read(rule: &str) -> Option<Yearly> {
        let rule = Rule::read(rule);
        if !rule.every.eq_ignore_ascii_case("YEARLY") || rule.odd {
            return None;
        }
        let [(nth, weekday)] = rule.days[..] else {
            return None;
        };
        Some(Yearly {
            month: rule.month?,
            nth: nth.or(rule.nth)?,
            weekday,
            until: match rule.until {
                Some(until) => Some(civil(until.trim_end_matches('Z'))?),
                None => None,
            },
        })
    }
}

/// `+0100` or `-023000`.
fn offset(text: &str) -> Option<Offset> {
    let (sign, digits) = match text.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    let part = |at: usize| {
        digits
            .get(at..at + 2)
            .map_or(Some(0), |part| part.parse::<i32>().ok())
    };
    if digits.len() != 4 && digits.len() != 6 {
        return None;
    }
    Offset::from_seconds(sign * (part(0)? * 3600 + part(2)? * 60 + part(4)?)).ok()
}

/// The parts of a recurrence rule (RFC 5545 §3.3.10) that words or a time zone need.
#[derive(Default)]
struct Rule<'t> {
    every: &'t str,
    interval: u32,
    count: Option<u32>,
    until: Option<&'t str>,
    days: Vec<(Option<i8>, Weekday)>,
    nth: Option<i8>,
    month: Option<i8>,
    /// It has a part that none of the others say.
    odd: bool,
}

impl<'t> Rule<'t> {
    fn read(text: &'t str) -> Rule<'t> {
        let mut rule = Rule::default();
        for (name, value) in text.split(';').filter_map(|part| part.split_once('=')) {
            match name.to_ascii_uppercase().as_str() {
                "FREQ" => rule.every = value,
                "INTERVAL" => rule.interval = value.parse().unwrap_or(1),
                "COUNT" => rule.count = value.parse().ok(),
                "UNTIL" => rule.until = Some(value),
                "BYDAY" => rule.days = value.split(',').take(7).filter_map(weekday).collect(),
                "BYSETPOS" => rule.nth = value.parse().ok(),
                "BYMONTH" => rule.month = value.parse().ok(),
                "WKST" => {}
                _ => rule.odd = true,
            }
        }
        rule.interval = rule.interval.max(1);
        rule
    }
}

/// `TU`, or `-1SU` for the last Sunday.
pub(crate) fn weekday(text: &str) -> Option<(Option<i8>, Weekday)> {
    let (nth, day) = text.split_at_checked(text.len().checked_sub(2)?)?;
    let day = match day.to_ascii_uppercase().as_str() {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    };
    match nth {
        "" => Some((None, day)),
        nth => Some((Some(nth.parse().ok()?), day)),
    }
}

/// The day a rule's `until` is on where the meeting `starts`: it is written in UTC, often as the last second of that day.
fn last_day(until: &str, starts: Option<&Property<'_>>, zones: &[Zone<'_>]) -> Option<Date> {
    let there = until
        .strip_suffix('Z')
        .and_then(civil)
        .and_then(|utc| Offset::UTC.to_timestamp(utc).ok())
        .and_then(|until| starts?.zone(zones).shows(until));
    match there {
        Some(there) => Some(there.date()),
        None => Date::strptime("%Y%m%d", until.get(..8)?).ok(),
    }
}

/// How often `rule` has the meeting, with the `last_day` of its end. The day of a meeting once a week is left out: the
/// date says it, where the reader is.
fn repeats(rule: &str, last_day: impl Fn(&str) -> Option<Date>) -> Repeats {
    let rule = Rule::read(rule);
    let every = match rule.every.to_ascii_uppercase().as_str() {
        "DAILY" if rule.days.is_empty() => Every::Days(rule.interval),
        "DAILY" if rule.interval > 1 => return Repeats::SOMEHOW,
        "DAILY" | "WEEKLY" => {
            let working = |&(_, day): &(_, Weekday)| !matches!(day, Weekday::Saturday | Weekday::Sunday);
            match rule.days[..] {
                [_, _, _, _, _] if rule.interval == 1 && rule.days.iter().all(working) => Every::WorkingDay,
                [_, .., _] => Every::Weeks(rule.interval, rule.days.iter().map(|&(_, day)| day).collect()),
                _ => Every::Weeks(rule.interval, Vec::new()),
            }
        }
        "MONTHLY" => {
            let on = match rule.days[..] {
                [(nth, day)] => nth.or(rule.nth).map(|nth| (nth, day)),
                _ => None,
            };
            Every::Months(rule.interval, on.filter(|(nth, _)| matches!(nth, -1 | 1..=5)))
        }
        "YEARLY" => Every::Years(rule.interval),
        _ => return Repeats::SOMEHOW,
    };
    let until = match rule.count {
        Some(count) => Some(Until::Times(count)),
        None => rule.until.and_then(last_day).map(Until::Day),
    };
    Repeats { every, until }
}

/// `text` as it is shown on one line, at most [`MAX_TEXT`] characters of it; `None` when nothing is left.
pub(crate) fn shown(text: &str) -> Option<String> {
    let text = &text[..text.floor_char_boundary(8 * MAX_TEXT)];
    let text: String = unescaped(text).chars().filter(|&c| !is_format_char(c)).collect();
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let line: String = words.join(" ").chars().take(MAX_TEXT).collect();
    (!line.is_empty()).then_some(line)
}

pub(crate) fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(escaped) => out.push(escaped),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | ';' | ',') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn person_line(name: &str, person: &Address, params: &str) -> String {
    let shown = person.name.as_deref().unwrap_or(&person.email);
    let shown: String = shown.chars().filter(|&c| c != '"' && !c.is_control()).collect();
    format!("{name}{params};CN=\"{shown}\":mailto:{}", person.email)
}

fn moment_line(name: &str, moment: &Moment) -> String {
    match moment {
        Moment::Day(day) => format!("{name};VALUE=DATE:{}", day.strftime("%Y%m%d")),
        Moment::At(at) => format!("{name}:{}", at.strftime("%Y%m%dT%H%M%SZ")),
        Moment::Local { at, zone } => {
            let zone = zone
                .as_ref()
                .map_or_default(|zone| format!(";TZID=\"{}\"", zone.replace('"', "")));
            format!("{name}{zone}:{}", at.strftime("%Y%m%dT%H%M%S"))
        }
    }
}

/// `line` with its line end, folded so that none is longer than [`MAX_LINE`] bytes.
pub(crate) fn folded(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 2);
    let mut rest = line;
    let mut room = MAX_LINE;
    while rest.len() > room {
        let (head, tail) = rest.split_at(rest.floor_char_boundary(room));
        out.push_str(head);
        out.push_str("\r\n ");
        rest = tail;
        room = MAX_LINE - 1;
    }
    out.push_str(rest);
    out.push_str("\r\n");
    out
}

/// Where the calendar with the invitation of `message` is, and each attached copy of it, as Google sends one.
pub fn invitation_parts<'m>(raw: &[u8], message: &'m ParsedMessage) -> Vec<&'m [u32]> {
    let Some(invitation) = &message.invitation else {
        return Vec::new();
    };
    let copies = message.attachments.iter().filter(|file| {
        file.stored
            && file.part != invitation.part
            && matches!(file.content_type.as_str(), "text/calendar" | "application/ics")
    });
    let own = message
        .attachments
        .iter()
        .filter(|file| file.part == invitation.part);
    let parts: Vec<&[u32]> = own.chain(copies).map(|file| file.part.as_slice()).collect();
    let mut calendar = None;
    let mut same = Vec::with_capacity(parts.len());
    with_part_contents(raw, &parts, |content| {
        let content = content.unwrap_or_default();
        same.push(calendar.get_or_insert_with(|| content.clone().into_owned()) == content.as_ref());
    });
    parts
        .into_iter()
        .zip(same)
        .filter_map(|(part, same)| same.then_some(part))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use jiff::civil::date;

    use super::*;
    use crate::{decode_text, parse, part_content};

    const GOOGLE: &[u8] = include_bytes!("../tests/corpus/34-invitation-google.eml");
    const OUTLOOK: &[u8] = include_bytes!("../tests/corpus/35-invitation-outlook.eml");
    const APPLE: &[u8] = include_bytes!("../tests/corpus/36-invitation-apple.eml");

    fn at(text: &str) -> Option<Moment> {
        text.parse().ok()
    }

    fn person(name: &str, email: &str) -> Address {
        Address {
            name: Some(name.into()),
            email: email.into(),
        }
    }

    /// An invitation with `lines` in its event beside a UID, and `zone` before it.
    fn calendar(zone: &str, lines: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\nMETHOD:REQUEST\n{zone}BEGIN:VEVENT\nUID:tea@example.com\n{lines}\nEND:VEVENT\nEND:VCALENDAR\n"
        )
    }

    fn read(calendar: &str) -> Option<Invitation> {
        Invitation::read(calendar, None, vec![1])
    }

    fn event(lines: &str) -> Invitation {
        read(&calendar("", lines)).unwrap()
    }

    #[test]
    fn the_calendar_of_an_invitation_and_its_copy_are_told_from_other_files() {
        let told = |raw: &[u8]| -> Vec<bool> {
            let message = parse(raw);
            let parts = invitation_parts(raw, &message);
            let files = message.attachments.iter();
            files.map(|file| parts.contains(&file.part.as_slice())).collect()
        };
        assert_eq!(told(GOOGLE), [true, true]);
        let (invitation, attached) = std::str::from_utf8(GOOGLE)
            .unwrap()
            .split_once("name=\"invite.ics\"")
            .unwrap();
        let without_event = |part: &str| part.replacen("QkVHSU46VkVWRU5U", "QkVHSU46VkVWRU5V", 1);
        let another_attached = format!("{invitation}name=\"invite.ics\"{}", without_event(attached));
        let unreadable = format!("{}name=\"invite.ics\"{attached}", without_event(invitation));
        assert_eq!(
            [another_attached, unreadable].map(|raw| told(raw.as_bytes())),
            [vec![true, false], vec![false, false]]
        );
    }

    #[test]
    fn reads_what_google_outlook_and_apple_send() {
        let read = [GOOGLE, OUTLOOK, APPLE].map(|raw| *parse(raw).invitation.unwrap());
        assert_eq!(
            read,
            [
                Invitation {
                    uid: "7kukuqrfedlm2f9t0@google.com".into(),
                    occurrence: None,
                    sequence: 0,
                    stamp: Some("2026-12-28T09:30:00Z".parse().unwrap()),
                    cancelled: false,
                    title: Some("Rehearsal for the spring concert".into()),
                    starts: at("2027-01-12T14:00:00Z"),
                    ends: at("2027-01-12T15:00:00Z"),
                    place: Some("Studio 2, 14 Rue de la Lune, Paris".into()),
                    organizer: Some(person("Marek Dvořák", "marek@choir.example")),
                    guests: vec![
                        person("Marek Dvořák", "marek@choir.example"),
                        Address {
                            name: None,
                            email: "demo1@example.org".into()
                        },
                        person("Théo Laurent", "theo@choir.example"),
                    ],
                    repeats: None,
                    part: vec![1, 3],
                },
                Invitation {
                    uid: "040000008200E00074C5B7101A82E00800000000B0C1D2E3F4A5DB01000000000000000010000000A1B2C3D4E5F60718293A4B5C6D7E8F90".into(),
                    occurrence: None,
                    sequence: 0,
                    stamp: Some("2026-12-28T10:15:00Z".parse().unwrap()),
                    cancelled: false,
                    title: Some("Compiler review".into()),
                    starts: at("2027-03-29T12:00:00Z"),
                    ends: at("2027-03-29T12:45:00Z"),
                    place: Some("Microsoft Teams Meeting".into()),
                    organizer: Some(person("Hopper, Grace", "grace@navy.example")),
                    guests: vec![
                        person("Lovelace, Ada", "demo1@example.org"),
                        person("Alan Turing", "alan@navy.example"),
                    ],
                    repeats: Some(Repeats {
                        every: Every::Weeks(2, vec![Weekday::Monday, Weekday::Wednesday]),
                        until: Some(Until::Day(date(2027, 6, 29))),
                    }),
                    part: vec![3],
                },
                Invitation {
                    uid: "5D0C1E6B-7B52-4B0E-9E3A-2F1D8C6A4E77".into(),
                    occurrence: None,
                    sequence: 1,
                    stamp: Some("2026-12-28T11:02:00Z".parse().unwrap()),
                    cancelled: false,
                    title: Some("Dinner at Katherine\u{2019}s".into()),
                    starts: at("2027-01-15T23:30:00Z"),
                    ends: at("2027-01-16T01:00:00Z"),
                    place: Some("12 Orbit Lane Hampton VA United States".into()),
                    organizer: Some(person("Katherine Johnson", "katherine@langley.example")),
                    guests: vec![
                        person("Katherine Johnson", "katherine@langley.example"),
                        Address {
                            name: None,
                            email: "demo1@example.org".into()
                        },
                    ],
                    repeats: None,
                    part: vec![2, 2],
                },
            ]
        );
    }

    #[test]
    fn a_message_that_is_only_a_calendar_is_an_invitation_too() {
        let calendar = calendar("", "DTSTART:20270112T140000Z");
        let raw = format!("Content-Type: text/calendar; method=REQUEST\n\n{calendar}");
        let invitation = parse(raw.as_bytes()).invitation.unwrap();
        assert_eq!(
            (invitation.part.as_slice(), invitation.starts),
            (&[1][..], at("2027-01-12T14:00:00Z"))
        );
    }

    #[test]
    fn a_meeting_lasts_until_its_end_or_for_its_duration_or_whole_days() {
        let days = |from: &str, to: &str| {
            let day = |text: &str| Some(Moment::Day(text.parse().unwrap()));
            (day(from), day(to))
        };
        for (lines, expected) in [
            (
                "DTSTART:20270112T140000Z\nDURATION:PT1H30M",
                (at("2027-01-12T14:00:00Z"), at("2027-01-12T15:30:00Z")),
            ),
            (
                "DTSTART:20270112T140000Z\nDURATION:P1D",
                (at("2027-01-12T14:00:00Z"), at("2027-01-13T14:00:00Z")),
            ),
            (
                "DTSTART;VALUE=DATE:20270112\nDTEND;VALUE=DATE:20270115",
                days("2027-01-12", "2027-01-15"),
            ),
            (
                "DTSTART;VALUE=DATE:20270112\nDURATION:P2D",
                days("2027-01-12", "2027-01-14"),
            ),
            (
                "DTSTART;TZID=\"Europe/Berlin\":20270712T140000",
                (at("2027-07-12T12:00:00Z"), None),
            ),
        ] {
            let event = event(lines);
            assert_eq!((event.starts, event.ends), expected, "{lines}");
        }
    }

    #[test]
    fn a_zone_the_calendar_describes_has_its_own_summer_time() {
        let zone = "BEGIN:VTIMEZONE\nTZID:Eastern Standard Time\n\
             BEGIN:DAYLIGHT\nDTSTART:19870405T020000\nTZOFFSETTO:-0400\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=4;UNTIL=20060402T070000Z\nEND:DAYLIGHT\n\
             BEGIN:STANDARD\nDTSTART:20071104T020000\nTZOFFSETTO:-0500\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\nEND:STANDARD\n\
             BEGIN:DAYLIGHT\nDTSTART:20070311T020000\nTZOFFSETTO:-0400\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\nEND:DAYLIGHT\n\
             END:VTIMEZONE\n";
        for (local, expected) in [
            ("20270115T120000", "2027-01-15T17:00:00Z"),
            ("20270314T010000", "2027-03-14T06:00:00Z"),
            ("20270314T120000", "2027-03-14T16:00:00Z"),
            ("20271201T120000", "2027-12-01T17:00:00Z"),
        ] {
            let starts = format!("DTSTART;TZID=Eastern Standard Time:{local}");
            assert_eq!(
                read(&calendar(zone, &starts)).unwrap().starts,
                at(expected),
                "{local}"
            );
        }
    }

    #[test]
    fn an_unknown_time_zone_keeps_the_time_as_written() {
        let odd = "BEGIN:VTIMEZONE\nTZID:Odd\nBEGIN:STANDARD\nDTSTART:20000101T000000\nTZOFFSETTO:+0300\n\
             RRULE:FREQ=YEARLY;BYMONTH=10;BYMONTHDAY=8,9,10;BYDAY=SU\nEND:STANDARD\nEND:VTIMEZONE\n";
        for (zone, starts, named) in [
            (
                "",
                "DTSTART;TZID=Mars Standard Time:20270112T140000",
                Some("Mars Standard Time"),
            ),
            (
                "",
                "DTSTART;TZID=../../etc/passwd:20270112T140000",
                Some("../../etc/passwd"),
            ),
            (odd, "DTSTART;TZID=Odd:20270112T140000", Some("Odd")),
            ("", "DTSTART:20270112T140000", None),
        ] {
            let invitation = read(&calendar(zone, starts)).unwrap();
            assert_eq!(
                invitation.starts,
                Some(Moment::Local {
                    at: "2027-01-12T14:00:00".parse().unwrap(),
                    zone: named.map(str::to_owned),
                }),
                "{starts}"
            );
        }
    }

    #[test]
    fn a_repeat_is_said_in_words() {
        use Weekday::{Friday, Monday, Saturday, Tuesday, Wednesday};

        for (every, until, words) in [
            (Every::Days(1), None, "Every day"),
            (Every::Days(1), Some(Until::Times(5)), "Every day, 5 times"),
            (Every::Days(2), Some(Until::Times(1)), "Every 2 days, once"),
            (Every::Weeks(1, Vec::new()), None, "Every week"),
            (Every::Weeks(2, vec![Friday]), None, "Every 2 weeks on Friday"),
            (Every::WorkingDay, None, "Every weekday"),
            (
                Every::Weeks(3, vec![Monday, Wednesday, Saturday]),
                Some(Until::Day(date(2027, 3, 3))),
                "Every 3 weeks on Monday, Wednesday and Saturday, until 3 March 2027",
            ),
            (Every::Somehow, None, "Repeats"),
            (
                Every::Months(1, Some((2, Tuesday))),
                None,
                "Every month on the second Tuesday",
            ),
            (
                Every::Months(2, Some((-1, Friday))),
                None,
                "Every 2 months on the last Friday",
            ),
            (Every::Months(6, None), None, "Every 6 months"),
            (Every::Years(1), None, "Every year"),
        ] {
            assert_eq!(Repeats { every, until }.to_string(), words);
        }
    }

    #[test]
    fn a_repeat_is_read_as_far_as_a_sentence_can_say_it() {
        use Weekday::{Friday, Monday, Saturday, Tuesday, Wednesday};

        for (rule, every, until) in [
            ("FREQ=DAILY", Every::Days(1), None),
            ("FREQ=DAILY;COUNT=5", Every::Days(1), Some(Until::Times(5))),
            ("FREQ=WEEKLY;BYDAY=TU", Every::Weeks(1, Vec::new()), None),
            ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", Every::WorkingDay, None),
            (
                "FREQ=WEEKLY;INTERVAL=3;BYDAY=MO,WE,SA;UNTIL=20270303",
                Every::Weeks(3, vec![Monday, Wednesday, Saturday]),
                Some(Until::Day(date(2027, 3, 3))),
            ),
            ("FREQ=DAILY;BYDAY=FR,TH,WE,TU,MO", Every::WorkingDay, None),
            ("FREQ=DAILY;INTERVAL=2;BYDAY=MO,TU", Every::Somehow, None),
            (
                "FREQ=MONTHLY;BYDAY=2TU",
                Every::Months(1, Some((2, Tuesday))),
                None,
            ),
            (
                "FREQ=MONTHLY;BYDAY=FR;BYSETPOS=-1",
                Every::Months(1, Some((-1, Friday))),
                None,
            ),
            ("FREQ=MONTHLY;BYDAY=-2FR", Every::Months(1, None), None),
            ("FREQ=MONTHLY;BYMONTHDAY=12", Every::Months(1, None), None),
            ("FREQ=YEARLY", Every::Years(1), None),
            ("FREQ=SECONDLY;INTERVAL=0", Every::Somehow, None),
            ("nonsense", Every::Somehow, None),
        ] {
            let repeats = event(&format!("DTSTART:20270112T140000Z\nRRULE:{rule}")).repeats;
            assert_eq!(repeats, Some(Repeats { every, until }), "{rule}");
        }
        assert_eq!(
            (
                event("DTSTART:20270112T140000Z\nRDATE:20270113T140000Z").repeats,
                event("DTSTART:20270112T140000Z").repeats,
            ),
            (Some(Repeats::SOMEHOW), None)
        );
    }

    #[test]
    fn a_repeat_ends_on_the_day_it_does_where_the_meeting_is() {
        let eastern = "BEGIN:VTIMEZONE\nTZID:Eastern Standard Time\n\
             BEGIN:STANDARD\nDTSTART:16010101T020000\nTZOFFSETTO:-0500\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\nEND:STANDARD\n\
             BEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETTO:-0400\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\nEND:DAYLIGHT\n\
             END:VTIMEZONE\n";
        for (starts, until, day) in [
            (";TZID=America/New_York:20270601T140000", "20270630T035959Z", 29),
            (";TZID=America/New_York:20270601T140000", "20270630T040000Z", 30),
            (
                ";TZID=Eastern Standard Time:20270601T140000",
                "20270630T035959Z",
                29,
            ),
            (
                ";TZID=Eastern Standard Time:20270601T140000",
                "20270630T040000Z",
                30,
            ),
            (";TZID=Asia/Tokyo:20270601T090000", "20270629T145959Z", 29),
            (";TZID=Asia/Tokyo:20270601T080000", "20270628T230000Z", 29),
            (";TZID=America/New_York:20270601T140000", "20270629", 29),
            (";TZID=Mars Standard Time:20270601T140000", "20270629T140000Z", 29),
            (":20270601T140000Z", "20270629T140000Z", 29),
        ] {
            let lines = format!("DTSTART{starts}\nRRULE:FREQ=WEEKLY;UNTIL={until}");
            assert_eq!(
                read(&calendar(eastern, &lines)).unwrap().repeats,
                Some(Repeats {
                    every: Every::Weeks(1, Vec::new()),
                    until: Some(Until::Day(date(2027, 6, day))),
                }),
                "{starts} {until}"
            );
        }
    }

    #[test]
    fn a_series_is_read_before_the_days_that_differ_in_it() {
        let text = "BEGIN:VCALENDAR\nMETHOD:REQUEST\n\
             BEGIN:VEVENT\nUID:a\nRECURRENCE-ID:20270119T140000Z\nDTSTART:20270119T160000Z\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:a\nDTSTART:20270112T140000Z\nRRULE:FREQ=WEEKLY\n\
             BEGIN:VALARM\nUID:b\nSUMMARY:Alarm\nEND:VALARM\nEND:VEVENT\n\
             BEGIN:VEVENT\nUID:c\nDTSTART:20270212T140000Z\nEND:VEVENT\nEND:VCALENDAR";
        let series = read(text).unwrap();
        assert_eq!(
            (
                series.uid.as_str(),
                series.occurrence,
                series.starts,
                series.title
            ),
            ("a", None, at("2027-01-12T14:00:00Z"), None)
        );
        let one_day = event("RECURRENCE-ID;TZID=Europe/Paris:20270119T150000\nDTSTART:20270119T160000Z");
        assert_eq!(one_day.occurrence, at("2027-01-19T14:00:00Z"));
    }

    #[test]
    fn only_requests_and_cancellations_are_invitations() {
        let cancelled =
            "BEGIN:VCALENDAR\nMETHOD:cancel\nBEGIN:VEVENT\nUID:a\nSEQUENCE:2\nEND:VEVENT\nEND:VCALENDAR";
        let read = |method: &str, named| {
            Invitation::read(&cancelled.replace("METHOD:cancel", method), named, vec![1])
                .map(|invitation| (invitation.cancelled, invitation.sequence))
        };
        assert_eq!(
            [
                read("METHOD:cancel", None),
                read("X-NONE:", Some("CANCEL")),
                read("METHOD:REPLY", Some("REQUEST")),
                read("METHOD:PUBLISH", None),
                read("X-NONE:", None),
            ],
            [Some((true, 2)), Some((true, 2)), None, None, None]
        );
    }

    #[test]
    fn a_broken_or_huge_part_stays_an_attachment() {
        let long = "x".repeat(MAX_CALENDAR_BYTES);
        let nested = "BEGIN:VEVENT\n".repeat(50_000);
        for (calendar, readable) in [
            ("BEGIN:VCALENDAR\nMETHOD:REQUEST\nEND:VCALENDAR".to_owned(), false),
            (
                "BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nUID:a\nDTSTART:2027".to_owned(),
                false,
            ),
            (calendar("", "DTSTART:20271345T990000Z"), false),
            (calendar("", "DTSTART:2027é112T140000Z"), false),
            (calendar("", "DTSTART;VALUE=DATE:🎉🎉"), false),
            (calendar("", "SUMMARY:No time"), false),
            (calendar("", "DTSTART:20270112T140000Z\nUID:"), false),
            (
                calendar("", &format!("DTSTART:20270112T140000Z\nUID:{}", "u".repeat(2000))),
                false,
            ),
            (
                calendar("", &format!("DTSTART:20270112T140000Z\nSUMMARY:{long}")),
                false,
            ),
            (calendar(&nested, "DTSTART:20270112T140000Z"), true),
            (
                calendar(
                    "",
                    &format!("DTSTART:20270112T140000Z\nSUMMARY:{}", &long[..900_000]),
                ),
                true,
            ),
            (
                calendar(
                    "",
                    "DTSTART:20270112T140000Z\nRRULE:FREQ=SECONDLY;INTERVAL=4294967296;BYDAY=99999MO",
                ),
                true,
            ),
        ] {
            let raw = format!(
                "Subject: Tea\nContent-Type: multipart/mixed; boundary=b\n\n--b\n\nHello\n--b\n\
                 Content-Type: text/calendar; method=REQUEST\n\n{calendar}\n--b--\n"
            );
            let message = parse(raw.as_bytes());
            let start = &calendar[..calendar.floor_char_boundary(120)];
            assert_eq!(
                (
                    message.invitation.is_some(),
                    message.text.as_deref().map(str::trim),
                    message.attachments.len()
                ),
                (readable, Some("Hello"), 1),
                "{start}"
            );
        }
    }

    #[test]
    fn what_is_shown_is_one_short_line() {
        let shown = event(&format!(
            "DTSTART:20270112T140000Z\nSUMMARY:Tea\\n and\u{7}\u{202e} cake\\, {}\nLOCATION: \\n ",
            "x".repeat(900)
        ));
        let title = shown.title.unwrap();
        assert_eq!(
            (
                title.starts_with("Tea and cake, xxx"),
                title.chars().count(),
                shown.place
            ),
            (true, MAX_TEXT, None)
        );
    }

    #[test]
    fn a_reply_names_the_event_and_only_the_guest_who_answers() {
        let outlook = *parse(OUTLOOK).invitation.unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_798_466_400);
        let guest = person("Ada \"Countess\" Lovelace", "demo1@example.org");
        assert_eq!(
            outlook.reply(&guest, Attendance::Tentative, now).unwrap(),
            "BEGIN:VCALENDAR\r\n\
             PRODID:-//Merle//Merle//EN\r\n\
             VERSION:2.0\r\n\
             METHOD:REPLY\r\n\
             BEGIN:VEVENT\r\n\
             UID:040000008200E00074C5B7101A82E00800000000B0C1D2E3F4A5DB01000000000000000\r\n \
             010000000A1B2C3D4E5F60718293A4B5C6D7E8F90\r\n\
             DTSTAMP:20261228T140000Z\r\n\
             SEQUENCE:0\r\n\
             ORGANIZER;CN=\"Hopper, Grace\":mailto:grace@navy.example\r\n\
             ATTENDEE;PARTSTAT=TENTATIVE;CN=\"Ada Countess Lovelace\":mailto:demo1@example\r\n \
             .org\r\n\
             DTSTART:20270329T120000Z\r\n\
             DTEND:20270329T124500Z\r\n\
             SUMMARY:Compiler review\r\n\
             END:VEVENT\r\n\
             END:VCALENDAR\r\n"
        );
    }

    #[test]
    fn a_reply_repeats_what_it_answers() {
        let guest = person("Ada", "ada@example.org");
        for lines in [
            "SEQUENCE:7\nDTSTART;VALUE=DATE:20270112\nDTEND;VALUE=DATE:20270113\nSUMMARY:Tea\\, cake\\; más",
            "SEQUENCE:7\nDTSTART;TZID=Mars Time:20270112T140000\nRECURRENCE-ID;TZID=Mars Time:20270112T130000",
        ] {
            let asked = event(&format!("{lines}\nORGANIZER;CN=Marek:mailto:marek@example.com"));
            let reply = asked.reply(&guest, Attendance::Declined, UNIX_EPOCH).unwrap();
            assert!(reply.lines().all(|line| line.len() <= MAX_LINE), "{reply}");
            assert!(reply.contains("PARTSTAT=DECLINED"), "{reply}");
            let read = read(&reply.replace("METHOD:REPLY", "METHOD:REQUEST")).unwrap();
            assert_eq!(
                read,
                Invitation {
                    stamp: Some(Timestamp::UNIX_EPOCH),
                    guests: vec![guest.clone()],
                    ..asked
                }
            );
        }
    }

    #[test]
    fn without_an_organiser_there_is_nobody_to_answer() {
        for organizer in ["", "ORGANIZER:invalid:nomail", "ORGANIZER:mailto:nobody"] {
            let invitation = event(&format!("DTSTART:20270112T140000Z\n{organizer}"));
            let reply = invitation.reply(
                &person("Ada", "ada@example.org"),
                Attendance::Accepted,
                UNIX_EPOCH,
            );
            assert_eq!(reply, None, "{organizer}");
        }
    }

    #[test]
    fn a_moment_is_read_back_as_it_was_written() {
        for text in [
            "2027-01-12",
            "2027-01-12T14:00:00Z",
            "2027-01-12T14:00:00",
            "2027-01-12T14:00:00 Mars Standard Time",
        ] {
            assert_eq!(text.parse::<Moment>().unwrap().to_string(), text);
        }
        assert!("tomorrow".parse::<Moment>().is_err());
    }

    #[test]
    fn the_part_is_the_calendar_it_was_read_from() {
        let invitation = parse(GOOGLE).invitation.unwrap();
        let calendar = decode_text(None, &part_content(GOOGLE, &invitation.part).unwrap());
        assert!(calendar.starts_with("BEGIN:VCALENDAR") && calendar.contains(&invitation.uid));
    }
}
