//! Events as a calendar's text has them (RFC 5545), and when those of a series are.
//!
//! calcard-next only works out a series' rule, on the clock the series is written by, and only [`by_rule`] names it.
//! Time zones are read as an invitation's are, and what differs in a series is applied here. calcard-next walks a
//! series from its first day and looks for a day that never comes until the year 9999, so [`Rule::cost`] is asked first.

use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;

use engine::{Address, Attendance, is_format_char};
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Span, SpanRelativeTo, Timestamp};

use crate::invitation::{
    Clock, MAX_ID, Moment, Property, Zone, civil, read_lines, shown, unescaped, unfolded, weekday,
};

/// The most days and times of day looked at for the series of one text. A daily series since 1900 takes 46,000.
const MAX_STEPS: u64 = 500_000;
/// Added to the steps of a rule that may never have another day, for looking until the year 9999.
const SEARCH: u64 = 20_000;
/// The most bytes read of an event's notes.
const MAX_NOTES: usize = 1 << 16;
/// Clocks differ from UTC by less, also in a zone that skipped a day.
const MARGIN: SignedDuration = SignedDuration::from_hours(48);
const DAY: SignedDuration = SignedDuration::from_hours(24);

/// An event of a calendar: one meeting, a whole series, or what differs in one meeting of a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Names the event, and the series for one that differs in it. Empty when the calendar leaves it out.
    pub uid: String,
    /// The one meeting of a series it is about, by when that was planned; `None` for all of them.
    pub occurrence: Option<Moment>,
    /// A [`Moment::Day`] for an event of whole days.
    pub starts: Moment,
    /// After its last moment: the day after the last of an event of whole days.
    pub ends: Moment,
    /// The time zone it is planned in, as the calendar names it.
    pub zone: Option<String>,
    pub title: Option<String>,
    pub place: Option<String>,
    pub notes: Option<String>,
    pub organizer: Option<Address>,
    pub guests: Vec<Guest>,
    pub alarms: Vec<Alarm>,
    pub state: EventState,
}

/// Someone invited to an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guest {
    pub address: Address,
    /// `None` until they answer.
    pub answer: Option<Attendance>,
}

/// When an event's reminder is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alarm {
    /// This long after the event starts, or before for a negative time.
    Start(SignedDuration),
    /// This long after the event ends, or before for a negative time.
    End(SignedDuration),
    At(Timestamp),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EventState {
    #[default]
    Confirmed,
    Tentative,
    Cancelled,
}

/// What [`occurrences`] finds in a calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrences {
    /// Every event with a start, whether or not it is on in the window.
    pub events: Vec<Event>,
    /// Those in the window, by their start.
    pub list: Vec<Occurrence>,
    /// The series, as indices of `events`, whose rule can't be read or takes too many steps. Of their meetings only
    /// those with an event of their own are in `list`.
    pub refused: Vec<usize>,
}

/// One time an event is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    /// Which of [`Occurrences::events`] says what is on.
    pub event: usize,
    /// When its series has it, which stays when it is moved; `None` outside a series.
    pub planned: Option<Moment>,
    pub starts: Moment,
    pub ends: Moment,
}

/// The first `limit` times that the events of the calendar `text` are on between `from` and `to`. Whole days, and
/// times without a zone that is known here, are those in `zone`.
pub fn occurrences(text: &str, from: Timestamp, to: Timestamp, zone: &TimeZone, limit: usize) -> Occurrences {
    let text = unfolded(text);
    let (written, zones) = read_events(&text);
    let window = Window { from, to, zone };
    let mut calendar = Calendar::read(written, &zones, &window);

    let mut found = Vec::new();
    let mut refused = Vec::new();
    let mut steps = MAX_STEPS;
    for (index, series) in calendar.planned.iter().enumerate() {
        if series.event.occurrence.is_some() {
            continue;
        }
        let uid = series.written.uid;
        let later = calendar.later.get(uid).map_or_default(Vec::as_slice);
        let excluded = Excluded::read(series, &zones, &window);
        let spare = limit.saturating_add(calendar.changed.len());
        let Some(times) = series.times(later, &calendar.planned, &excluded, &window, spare, &mut steps)
        else {
            refused.push(index);
            continue;
        };
        let repeats = series.written.rule.is_some() || !series.written.added.is_empty();
        let mut seen = HashSet::new();
        for time in times.into_iter().chain(series.added(&zones)) {
            let Some(at) = window.position(&time.planned).filter(|&at| seen.insert(at)) else {
                continue;
            };
            let on = if let Some(event) = calendar.changed.remove(&(uid, at)) {
                let change = &calendar.planned[event].event;
                Some((event, change.starts.clone(), change.ends.clone()))
            } else if excluded.has(time.at.date(), at) {
                None
            } else if let Some(rest) = later[..later.partition_point(|rest| rest.since <= at)].last() {
                rest.moved(&time, series, &calendar.planned[rest.event])
            } else {
                let ends = time.ends.or_else(|| series.length.end(&series.clock, time.at));
                ends.map(|ends| (index, time.planned.clone(), ends))
            };
            if let Some((event, starts, ends)) = on {
                let planned = repeats.then_some(time.planned);
                found.extend(window.holds(Occurrence {
                    event,
                    planned,
                    starts,
                    ends,
                }));
            }
        }
    }
    for event in calendar.changed.into_values() {
        let change = &calendar.planned[event].event;
        found.extend(window.holds(Occurrence {
            event,
            planned: change.occurrence.clone(),
            starts: change.starts.clone(),
            ends: change.ends.clone(),
        }));
    }
    found.sort_by_key(|(at, occurrence)| (*at, occurrence.event));
    found.truncate(limit);
    Occurrences {
        events: calendar
            .planned
            .into_iter()
            .map(|planned| planned.event)
            .collect(),
        list: found.into_iter().map(|(_, occurrence)| occurrence).collect(),
        refused,
    }
}

struct Window<'z> {
    from: Timestamp,
    to: Timestamp,
    zone: &'z TimeZone,
}

impl Window<'_> {
    /// Where `moment` is in time.
    fn position(&self, moment: &Moment) -> Option<Timestamp> {
        let local = match moment {
            Moment::At(at) => return Some(*at),
            Moment::Day(day) => day.to_datetime(Time::midnight()),
            Moment::Local { at, .. } => *at,
        };
        Some(local.to_zoned_datetime(self.zone.clone()).ok()?.timestamp())
    }

    /// `occurrence` after its start, when it is on in the window.
    fn holds(&self, occurrence: Occurrence) -> Option<(Timestamp, Occurrence)> {
        let starts = self.position(&occurrence.starts)?;
        let ends = self.position(&occurrence.ends)?;
        let on = starts < self.to && (ends > self.from || starts >= self.from);
        on.then_some((starts, occurrence))
    }
}

/// The events of a calendar as they are planned.
struct Calendar<'c> {
    planned: Vec<Planned<'c>>,
    /// What differs in one time of a series, as an index of `planned`, by the series and when it has that time.
    changed: HashMap<(&'c str, Timestamp), usize>,
    /// What differs from some time of a series on, in order.
    later: HashMap<&'c str, Vec<Later>>,
}

impl<'c> Calendar<'c> {
    fn read(written: Vec<Written<'c>>, zones: &'c [Zone<'c>], window: &Window<'_>) -> Calendar<'c> {
        let (changes, series): (Vec<_>, Vec<_>) = written
            .into_iter()
            .partition(|written| written.occurrence.is_some());
        let mut planned: Vec<Planned> = series
            .into_iter()
            .filter_map(|series| Planned::read(series, zones, window, None))
            .collect();
        let mut uids = HashMap::new();
        for (index, series) in planned.iter().enumerate() {
            uids.entry(series.written.uid).or_insert(index);
        }
        let mut changed = HashMap::new();
        let mut later: HashMap<&str, Vec<Later>> = HashMap::new();
        for change in changes {
            let uid = change.uid;
            let series = uids.get(uid).map(|&index| &planned[index]);
            let Some(change) = Planned::read(change, zones, window, series) else {
                continue;
            };
            let Some(since) = change
                .event
                .occurrence
                .as_ref()
                .and_then(|at| window.position(at))
            else {
                continue;
            };
            let index = planned.len();
            if let Some(series) = series
                && change.written.and_later
            {
                later
                    .entry(uid)
                    .or_default()
                    .extend(Later::read(series, &change, zones, since, index));
            }
            changed.insert((uid, since), index);
            planned.push(change);
        }
        for later in later.values_mut() {
            later.sort_by_key(|later| later.since);
        }
        Calendar {
            planned,
            changed,
            later,
        }
    }
}

/// An event with what works out its other times.
struct Planned<'c> {
    written: Written<'c>,
    event: Event,
    clock: Clock<'c>,
    /// What `clock` shows when it starts.
    at: DateTime,
    length: Length,
}

/// A time of a series.
struct Instance {
    planned: Moment,
    /// What the clock of the series shows then.
    at: DateTime,
    /// For a time with an end of its own.
    ends: Option<Moment>,
}

impl<'c> Planned<'c> {
    /// `None` for an event without a start that can be read. One that differs in the `series` may leave out its times,
    /// as a cancellation does.
    fn read(
        mut written: Written<'c>,
        zones: &'c [Zone<'c>],
        window: &Window<'_>,
        series: Option<&Planned<'_>>,
    ) -> Option<Planned<'c>> {
        let own = written.starts;
        let start = own.or(written.occurrence)?;
        let clock = start.clock(zones);
        let at = start.written(&clock)?;
        let starts = clock.moment(at)?;
        let length = written
            .ends
            .and_then(|ends| Length::between(&starts, &ends.moment(zones)?, window))
            .or(written.lasts)
            .or_else(|| series.filter(|_| own.is_none()).map(|series| series.length))
            .unwrap_or(Length::NONE)
            .on(&clock);
        let occurrence = match written.occurrence {
            // The day alone is what counts for a series of whole days.
            Some(occurrence) if series.is_some_and(|series| matches!(series.clock, Clock::Days)) => {
                let clock = occurrence.clock(zones);
                Some(Moment::Day(occurrence.written(&clock)?.date()))
            }
            Some(occurrence) => Some(occurrence.moment(zones)?),
            None => None,
        };
        let title = written.title.and_then(shown).or_else(|| match own {
            Some(_) => None,
            None => series?.event.title.clone(),
        });
        let event = Event {
            uid: written.uid.to_owned(),
            occurrence,
            ends: length.end(&clock, at)?,
            starts,
            zone: start.param("TZID").and_then(shown),
            title,
            place: written.place.and_then(shown),
            notes: written.notes.and_then(notes),
            organizer: written.organizer.take(),
            guests: std::mem::take(&mut written.guests),
            alarms: std::mem::take(&mut written.alarms),
            state: written.state,
        };
        Some(Planned {
            written,
            event,
            clock,
            at,
            length,
        })
    }

    /// What its clock shows at the time of `property`.
    fn shows(&self, property: Property<'_>, zones: &[Zone<'_>]) -> Option<DateTime> {
        let clock = property.clock(zones);
        let written = property.written(&clock)?;
        let there = match clock.moment(written)? {
            Moment::At(at) => self.clock.shows(at),
            _ => None,
        };
        Some(there.unwrap_or(written))
    }

    /// The times its rule plans about the window, or its only one without a rule: all that can be on in it, when they
    /// take the time and length of one of `later`. `None` when the rule can't be read or takes more than `steps`, which
    /// it is taken from. `spare` is how many can be needed without counting those `excluded` or outside the window.
    fn times(
        &self,
        later: &[Later],
        planned: &[Planned<'_>],
        excluded: &Excluded,
        window: &Window<'_>,
        spare: usize,
        steps: &mut u64,
    ) -> Option<Vec<Instance>> {
        let Some(rule) = self.written.rule else {
            return Some(vec![Instance {
                planned: self.event.starts.clone(),
                at: self.at,
                ends: Some(self.event.ends.clone()),
            }]);
        };
        let mut rule = Rule::read(rule)?;
        let until = match rule.until {
            Some(until) => Some(self.until(until, window)?),
            None => None,
        };
        if until.is_some_and(|until| until < self.at) {
            return Some(Vec::new());
        }
        let furthest = later
            .iter()
            .map(|later| later.shift.abs())
            .max()
            .unwrap_or_default();
        let lengths = later.iter().map(|later| planned[later.event].length);
        let longest = lengths.chain([self.length]).map(Length::at_most).max()?;
        let after = furthest.saturating_add(MARGIN);
        let before = after.saturating_add(longest);
        let from = window.from.saturating_add(-before).ok()?;
        let to = window.to.saturating_add(after).ok()?;

        let start = Offset::UTC.to_timestamp(self.at).ok()?;
        let last = until.and_then(|until| Offset::UTC.to_timestamp(until).ok());
        let cost = rule.cost(start.duration_until(last.map_or(to, |last| last.min(to))))?;
        *steps = steps.checked_sub(cost)?;
        let most = u64::try_from(spare)
            .unwrap_or(u64::MAX)
            .saturating_add(excluded.count().saturating_mul(rule.steps(DAY)))
            .saturating_add(rule.steps(before.saturating_add(after)))
            .min(cost);

        if let Some(until) = until {
            rule.parts
                .push(format!("UNTIL={}", until.strftime("%Y%m%dT%H%M%S")));
        }
        let times = by_rule(
            self.at,
            &rule.parts.join(";"),
            from,
            to,
            usize::try_from(most).ok()?,
        )?;
        let time = |at| {
            Some(Instance {
                planned: self.clock.moment(at)?,
                at,
                ends: None,
            })
        };
        Some(times.into_iter().filter_map(time).collect())
    }

    /// The last time a rule's `until` allows, on the clock of the series. A day allows all of it.
    fn until(&self, until: &str, window: &Window<'_>) -> Option<DateTime> {
        if until.len() == 8 {
            return Some(Date::strptime("%Y%m%d", until).ok()?.to_datetime(Time::MAX));
        }
        let Some(utc) = until.strip_suffix('Z') else {
            return civil(until);
        };
        let utc = civil(utc)?;
        let at = Offset::UTC.to_timestamp(utc).ok()?;
        Some(match self.clock {
            // Its times are taken as the reader's.
            Clock::Local(Some(_)) => at.to_zoned_datetime(window.zone.clone()).datetime(),
            _ => self.clock.shows(at).unwrap_or(utc),
        })
    }

    /// The times it has beside its rule.
    fn added<'a>(&'a self, zones: &'a [Zone<'a>]) -> impl Iterator<Item = Instance> + 'a {
        self.written
            .added
            .iter()
            .flat_map(Property::each)
            .filter_map(|date| {
                let (start, end) = match date.value.split_once('/') {
                    Some((start, end)) => (Property { value: start, ..date }, Some(end)),
                    None => (date, None),
                };
                let at = self.shows(start, zones)?;
                let ends = match end {
                    Some(lasts) if lasts.starts_with('P') => {
                        let clock = start.clock(zones);
                        Length::read(lasts)?.end(&clock, start.written(&clock)?)
                    }
                    Some(end) => Property { value: end, ..date }.moment(zones),
                    None => None,
                };
                Some(Instance {
                    planned: match self.clock {
                        Clock::Days => Moment::Day(at.date()),
                        _ => start.moment(zones)?,
                    },
                    at,
                    ends,
                })
            })
    }
}

/// What a series is like from some time on, until another one changes it again.
struct Later {
    since: Timestamp,
    /// The index of the event that says so.
    event: usize,
    /// How much later than planned its clock shows.
    shift: SignedDuration,
    /// Whether that is the clock of the series, for a change in UTC.
    same_clock: bool,
}

impl Later {
    fn read(
        series: &Planned<'_>,
        change: &Planned<'_>,
        zones: &[Zone<'_>],
        since: Timestamp,
        event: usize,
    ) -> Option<Later> {
        let planned = series.shows(change.written.occurrence?, zones)?;
        let there = match change.event.starts {
            Moment::At(at) if matches!(change.clock, Clock::Utc) => series.clock.shows(at),
            _ => None,
        };
        Some(Later {
            since,
            event,
            shift: planned.duration_until(there.unwrap_or(change.at)),
            same_clock: there.is_some(),
        })
    }

    /// The event, start and end that `time` of the `series` has by the `change`.
    fn moved(
        &self,
        time: &Instance,
        series: &Planned<'_>,
        change: &Planned<'_>,
    ) -> Option<(usize, Moment, Moment)> {
        let clock = match self.same_clock {
            true => &series.clock,
            false => &change.clock,
        };
        let at = time.at.checked_add(self.shift).ok()?;
        Some((self.event, clock.moment(at)?, change.length.end(clock, at)?))
    }
}

/// The times a series leaves out.
struct Excluded {
    days: HashSet<Date>,
    times: HashSet<Timestamp>,
}

impl Excluded {
    fn read(series: &Planned<'_>, zones: &[Zone<'_>], window: &Window<'_>) -> Excluded {
        let mut excluded = Excluded {
            days: HashSet::new(),
            times: HashSet::new(),
        };
        for date in series.written.excluded.iter().flat_map(Property::each) {
            let clock = date.clock(zones);
            let Some(written) = date.written(&clock) else {
                continue;
            };
            if matches!(clock, Clock::Days) || matches!(series.clock, Clock::Days) {
                excluded.days.insert(written.date());
            } else {
                let at = clock.moment(written);
                excluded.times.extend(at.and_then(|at| window.position(&at)));
            }
        }
        excluded
    }

    /// The most days and times that can be left out.
    fn count(&self) -> u64 {
        u64::try_from(self.days.len().saturating_add(self.times.len())).unwrap_or(u64::MAX)
    }

    fn has(&self, day: Date, at: Timestamp) -> bool {
        self.days.contains(&day) || self.times.contains(&at)
    }
}

/// How long an event lasts (RFC 5545 §3.3.6): days by the calendar, then an exact time.
#[derive(Clone, Copy)]
struct Length {
    days: i64,
    time: SignedDuration,
}

impl Length {
    const NONE: Length = Length {
        days: 0,
        time: SignedDuration::ZERO,
    };

    fn read(lasts: &str) -> Option<Length> {
        let lasts: Span = lasts.parse().ok()?;
        let time = lasts
            .try_weeks(0)
            .and_then(|lasts| lasts.try_days(0))
            .and_then(|lasts| lasts.to_duration(SpanRelativeTo::days_are_24_hours()));
        Some(Length {
            days: i64::from(lasts.get_weeks()) * 7 + i64::from(lasts.get_days()),
            time: time.ok()?,
        })
    }

    fn between(starts: &Moment, ends: &Moment, window: &Window<'_>) -> Option<Length> {
        let time = match (starts, ends) {
            (Moment::Day(first), Moment::Day(end)) => first.duration_until(*end),
            (Moment::Local { at: first, zone }, Moment::Local { at: end, zone: same }) if zone == same => {
                first.duration_until(*end)
            }
            _ => window.position(starts)?.duration_until(window.position(ends)?),
        };
        Some(Length { days: 0, time })
    }

    /// As an event of the `clock` can last: whole days at least one, and none a negative time.
    fn on(self, clock: &Clock<'_>) -> Length {
        match clock {
            Clock::Days => Length {
                days: (self.days + self.time.as_secs() / DAY.as_secs()).max(1),
                ..Length::NONE
            },
            _ if self.days < 0 || self.time.is_negative() => Length::NONE,
            _ => self,
        }
    }

    /// The end of what starts when the `clock` shows `at`.
    fn end(self, clock: &Clock<'_>, at: DateTime) -> Option<Moment> {
        let days = Span::new().try_days(self.days).ok()?;
        Some(match clock.moment(at.checked_add(days).ok()?)? {
            Moment::Day(day) => Moment::Day(day),
            Moment::At(at) => Moment::At(at.checked_add(self.time).ok()?),
            Moment::Local { at, zone } => Moment::Local {
                at: at.checked_add(self.time).ok()?,
                zone,
            },
        })
    }

    fn at_most(self) -> SignedDuration {
        let days = SignedDuration::from_secs(self.days.saturating_mul(DAY.as_secs()));
        days.saturating_add(self.time)
    }
}

/// What is needed of a recurrence rule (RFC 5545 §3.3.10) to tell how long it takes to work out.
struct Rule<'t> {
    /// Its parts as written, but for `UNTIL`.
    parts: Vec<String>,
    until: Option<&'t str>,
    count: Option<u64>,
    interval: i64,
    /// The seconds of the shortest period of its frequency.
    period: i64,
    /// How many days it looks at in each period.
    days: u64,
    /// How many times of day it has on each of them.
    times: u64,
    /// How many of its parts leave out days.
    filters: u32,
    /// Whether some part leaves out times.
    sparse: bool,
}

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const WEEK: i64 = 7 * DAY.as_secs();

impl<'t> Rule<'t> {
    /// `None` for a rule with a part that isn't known, is there twice or has a value it can't have.
    fn read(text: &'t str) -> Option<Rule<'t>> {
        let mut rule = Rule {
            parts: Vec::new(),
            until: None,
            count: None,
            interval: 1,
            period: 0,
            days: 1,
            times: 1,
            filters: 0,
            sparse: false,
        };
        let (mut hours, mut minutes, mut seconds) = (0, 0, 0);
        let mut names = HashSet::new();
        for part in text.split(';').filter(|part| !part.is_empty()) {
            let (name, value) = part.split_once('=')?;
            let name = name.to_ascii_uppercase();
            if !names.insert(name.clone()) {
                return None;
            }
            let filters = match name.as_str() {
                "FREQ" => {
                    (rule.period, rule.days) = match value.to_ascii_uppercase().as_str() {
                        "YEARLY" => (365 * DAY.as_secs(), 366),
                        "MONTHLY" => (28 * DAY.as_secs(), 31),
                        "WEEKLY" => (WEEK, 7),
                        "DAILY" => (DAY.as_secs(), 1),
                        "HOURLY" => (HOUR, 1),
                        "MINUTELY" => (MINUTE, 1),
                        "SECONDLY" => (1, 1),
                        _ => return None,
                    };
                    0
                }
                "UNTIL" => {
                    rule.until = Some(value);
                    continue;
                }
                "INTERVAL" => {
                    rule.interval = i64::from(value.parse::<u16>().ok()?.max(1));
                    0
                }
                "COUNT" => {
                    rule.count = Some(value.parse::<u32>().ok().filter(|&count| count > 0)?.into());
                    0
                }
                "BYHOUR" => {
                    hours = numbers(value, 0..=23)?;
                    0
                }
                "BYMINUTE" => {
                    minutes = numbers(value, 0..=59)?;
                    0
                }
                "BYSECOND" => {
                    seconds = numbers(value, 0..=59)?;
                    0
                }
                "BYDAY" => {
                    value.split(',').try_for_each(|day| weekday(day).map(drop))?;
                    1
                }
                "BYMONTHDAY" => numbers(value, -31..=31).map(|_| 1)?,
                "BYYEARDAY" => numbers(value, -366..=366).map(|_| 1)?,
                "BYWEEKNO" => numbers(value, -53..=53).map(|_| 1)?,
                "BYMONTH" => numbers(value, 1..=12).map(|_| 1)?,
                "BYSETPOS" => numbers(value, -366..=366).map(|_| 1)?,
                "WKST" => weekday(value).map(|_| 0)?,
                "RSCALE" if value.eq_ignore_ascii_case("GREGORIAN") => 0,
                "SKIP" if value.eq_ignore_ascii_case("OMIT") => 0,
                _ => return None,
            };
            rule.filters += filters;
            rule.parts.push(format!("{name}={value}"));
        }
        if rule.period == 0 {
            return None;
        }
        for (count, period) in [(hours, HOUR), (minutes, MINUTE), (seconds, 1)] {
            if rule.period > period {
                rule.times *= count.max(1);
            } else {
                rule.sparse |= count > 0;
            }
        }
        Some(rule)
    }

    /// The most days and times of day it looks at in `span`.
    fn steps(&self, span: SignedDuration) -> u64 {
        let periods = span.as_secs() / (self.period * self.interval);
        let periods = u64::try_from(periods).unwrap_or(0).saturating_add(2);
        let periods = match self.count {
            Some(count) if self.filters == 0 && !self.sparse => periods.min(count),
            _ => periods,
        };
        periods.saturating_mul(self.days).saturating_mul(self.times)
    }

    /// The most steps it takes to work it out for `span` from its first day, and to find that the next one is after it.
    /// `None` for a rule that may look too long for that one.
    fn cost(&self, span: SignedDuration) -> Option<u64> {
        let skips_days =
            self.interval > 1 && self.period * self.interval > DAY.as_secs() && self.period != WEEK;
        let search = match self.filters {
            0 => 0,
            1 if !skips_days => self.steps(DAY * 366),
            _ if self.period < HOUR => return None,
            _ => SEARCH,
        };
        // Without a time that comes, it looks at each period of a day.
        let times = match self.sparse {
            true => u64::try_from(DAY.as_secs() / self.period).ok()?,
            false => 0,
        };
        Some(self.steps(span).saturating_add(search).saturating_add(times))
    }
}

/// How many numbers the list `value` has, if all are in `range` and none is a zero that means nothing.
fn numbers(value: &str, range: RangeInclusive<i16>) -> Option<u64> {
    let zero = *range.start() == 0;
    value.split(',').try_fold(0, |count, number| {
        let number: i16 = number.parse().ok()?;
        (range.contains(&number) && (zero || number != 0)).then_some(count + 1)
    })
}

/// The first `most` times from `from` to `to` of a series that starts `at` and repeats by `rule`, all on its own clock,
/// which here is written as UTC. `None` when calcard-next can't use the rule.
fn by_rule(at: DateTime, rule: &str, from: Timestamp, to: Timestamp, most: usize) -> Option<Vec<DateTime>> {
    use calcard_next::common::timezone::Tz;
    use calcard_next::icalendar::ICalendar;

    let at = at.strftime("%Y%m%dT%H%M%S");
    let text =
        format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:{at}\nRRULE:{rule}\nEND:VEVENT\nEND:VCALENDAR\n");
    let series = ICalendar::parse(text).ok()?;
    let expanded = series.expand_dates_between(Tz::Floating, from, to, most);
    // One that isn't of a series is the first day of a rule it could not read.
    let usable =
        expanded.errors.is_empty() && expanded.events.iter().all(|event| event.series_comp_id.is_some());
    usable.then(|| {
        expanded
            .events
            .iter()
            .map(|event| event.start.datetime())
            .collect()
    })
}

/// The lines of an event that say something [`Event`] keeps or [`occurrences`] needs.
#[derive(Default)]
struct Written<'t> {
    uid: &'t str,
    occurrence: Option<Property<'t>>,
    /// Whether it is about the meetings after `occurrence` too.
    and_later: bool,
    starts: Option<Property<'t>>,
    ends: Option<Property<'t>>,
    lasts: Option<Length>,
    rule: Option<&'t str>,
    added: Vec<Property<'t>>,
    excluded: Vec<Property<'t>>,
    title: Option<&'t str>,
    place: Option<&'t str>,
    notes: Option<&'t str>,
    organizer: Option<Address>,
    guests: Vec<Guest>,
    invited: HashSet<String>,
    alarms: Vec<Alarm>,
    state: EventState,
}

/// The events and time zones of an unfolded `text`.
fn read_events(text: &str) -> (Vec<Written<'_>>, Vec<Zone<'_>>) {
    let mut events = Vec::new();
    let mut open: Option<Written> = None;
    let mut alarm = (None, None);
    let zones = read_lines(text, |inside, property| {
        if property.is("BEGIN") {
            match property.value {
                "VEVENT" => open = Some(Written::default()),
                "VALARM" => alarm = (None, None),
                _ => {}
            }
        } else if property.is("END") {
            match inside {
                "VEVENT" => events.extend(open.take()),
                "VALARM" => {
                    if let Some(event) = &mut open {
                        event.alarms.extend(read_alarm(alarm));
                    }
                }
                _ => {}
            }
        } else if inside == "VALARM" {
            match property.name.to_ascii_uppercase().as_str() {
                "ACTION" => alarm.0 = Some(property.value),
                "TRIGGER" => alarm.1 = Some(property),
                _ => {}
            }
        } else if inside == "VEVENT"
            && let Some(event) = &mut open
        {
            event.take(property);
        }
    });
    (events, zones)
}

/// A reminder that is shown or heard. The server sends those by mail, and Apple writes `NONE` for no reminder.
fn read_alarm((action, trigger): (Option<&str>, Option<Property<'_>>)) -> Option<Alarm> {
    let action = action?;
    if !action.eq_ignore_ascii_case("DISPLAY") && !action.eq_ignore_ascii_case("AUDIO") {
        return None;
    }
    let trigger = trigger?;
    if let Some(lasts) = Length::read(trigger.value) {
        let after = lasts.at_most();
        let from_end = trigger
            .param("RELATED")
            .is_some_and(|end| end.eq_ignore_ascii_case("END"));
        return Some(if from_end {
            Alarm::End(after)
        } else {
            Alarm::Start(after)
        });
    }
    match trigger.moment(&[])? {
        Moment::At(at) => Some(Alarm::At(at)),
        _ => None,
    }
}

impl<'t> Written<'t> {
    fn take(&mut self, property: Property<'t>) {
        let value = property.value;
        match property.name.to_ascii_uppercase().as_str() {
            "UID" if value.len() <= MAX_ID => self.uid = value,
            "RECURRENCE-ID" => {
                self.occurrence = Some(property);
                self.and_later = property
                    .param("RANGE")
                    .is_some_and(|range| range.eq_ignore_ascii_case("THISANDFUTURE"));
            }
            "DTSTART" => self.starts = Some(property),
            "DTEND" => self.ends = Some(property),
            "DURATION" => self.lasts = Length::read(value),
            "RRULE" => self.rule = Some(value),
            "RDATE" => self.added.push(property),
            "EXDATE" => self.excluded.push(property),
            "SUMMARY" => self.title = Some(value),
            "LOCATION" => self.place = Some(value),
            "DESCRIPTION" => self.notes = Some(value),
            "ORGANIZER" => self.organizer = property.person(),
            "ATTENDEE" => {
                let answer = property.param("PARTSTAT").unwrap_or_default();
                let answer = match answer.to_ascii_uppercase().as_str() {
                    "ACCEPTED" => Some(Attendance::Accepted),
                    "TENTATIVE" => Some(Attendance::Tentative),
                    "DECLINED" => Some(Attendance::Declined),
                    _ => None,
                };
                let guest = property.guest();
                let guest = guest.filter(|guest| self.invited.insert(guest.email.to_lowercase()));
                self.guests.extend(guest.map(|address| Guest { address, answer }));
            }
            "STATUS" => {
                self.state = match value.to_ascii_uppercase().as_str() {
                    "CANCELLED" => EventState::Cancelled,
                    "TENTATIVE" => EventState::Tentative,
                    _ => EventState::Confirmed,
                }
            }
            _ => {}
        }
    }
}

/// The notes in `text` with their lines, at most [`MAX_NOTES`] bytes; `None` when nothing is left.
fn notes(text: &str) -> Option<String> {
    let text = unescaped(&text[..text.floor_char_boundary(MAX_NOTES)]);
    let kept = |&c: &char| c == '\n' || c == '\t' || !(c.is_control() || is_format_char(c));
    let text: String = text.chars().filter(kept).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}
