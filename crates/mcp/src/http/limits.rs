//! What the authorization server remembers of strangers, in memory and all of it bounded (docs/SECURITY-SERVER.md,
//! REQ-7 and REQ-8).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use engine::Secret;
use mail_store::new_secret;
use ring::digest::{Digest, SHA256, digest};

const MINUTE: Duration = Duration::from_secs(60);
const PER_MINUTE: usize = 10;
const SOURCES_MAX: usize = 10_000;
const OPEN_PER_SOURCE: usize = 4;

/// When each source sent a request without a valid credential, within the last minute.
#[derive(Default)]
pub(super) struct Requests(HashMap<String, VecDeque<Instant>>);

impl Requests {
    /// Counts a request, or says how long its source has to wait before another.
    pub(super) fn count(&mut self, source: &str, now: Instant) -> Option<Duration> {
        if !self.0.contains_key(source) && self.0.len() >= SOURCES_MAX {
            self.forget_old(now);
            if self.0.len() >= SOURCES_MAX {
                let last = |(_, times): &(&String, &VecDeque<Instant>)| times.back().copied();
                let oldest = self.0.iter().min_by_key(last).map(|(source, _)| source.clone());
                oldest.and_then(|oldest| self.0.remove(&oldest));
            }
        }
        let times = self.0.entry(source.to_owned()).or_default();
        while times.front().is_some_and(|at| now.duration_since(*at) >= MINUTE) {
            times.pop_front();
        }
        match times.front() {
            Some(first) if times.len() >= PER_MINUTE => Some(MINUTE - now.duration_since(*first)),
            _ => {
                times.push_back(now);
                None
            }
        }
    }

    pub(super) fn forget_old(&mut self, now: Instant) {
        let lately = |at: &Instant| now.duration_since(*at) < MINUTE;
        self.0.retain(|_, times| times.back().is_some_and(lately));
        self.0.shrink_to_fit();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Random values that were given out and count once when they come back: passkey challenges, and the tickets of
/// consent pages. A session is found by its value until it ends. A source has [`OPEN_PER_SOURCE`] of them.
pub(super) struct Once<T> {
    given: VecDeque<Given<T>>,
    lasts: Duration,
}

struct Given<T> {
    hash: Digest,
    source: String,
    ends: Instant,
    what: T,
}

impl<T> Once<T> {
    pub(super) const fn new(lasts: Duration) -> Once<T> {
        Once {
            given: VecDeque::new(),
            lasts,
        }
    }

    /// A new value that stands for `what`, in place of the oldest of `source` if it has too many.
    pub(super) fn give(&mut self, source: &str, what: T, now: Instant) -> mail_store::Result<Secret> {
        let value = new_secret("")?;
        self.keep(value.expose(), source, what, now);
        Ok(value)
    }

    /// Lets `value`, which nobody can guess, stand for `what` as [`Self::give`] does.
    pub(super) fn keep(&mut self, value: &str, source: &str, what: T, now: Instant) {
        self.forget_old(now);
        let of_source = |given: &Given<T>| given.source == source;
        if self.given.iter().filter(|given| of_source(given)).count() >= OPEN_PER_SOURCE
            && let Some(oldest) = self.given.iter().position(of_source)
        {
            self.given.remove(oldest);
        }
        if self.given.len() >= SOURCES_MAX * OPEN_PER_SOURCE {
            self.given.pop_front();
        }
        self.given.push_back(Given {
            hash: digest(&SHA256, value.as_bytes()),
            source: source.to_owned(),
            ends: now + self.lasts,
            what,
        });
    }

    /// What `value` stands for, if it was given out lately and did not come back yet.
    pub(super) fn take(&mut self, value: &str, now: Instant) -> Option<T> {
        self.forget_old(now);
        let at = self.position(value, now)?;
        self.given.remove(at).map(|given| given.what)
    }

    /// What `value` stands for, which it goes on to do.
    pub(super) fn find(&self, value: &str, now: Instant) -> Option<&T> {
        let at = self.position(value, now)?;
        self.given.get(at).map(|given| &given.what)
    }

    fn position(&self, value: &str, now: Instant) -> Option<usize> {
        let hash = digest(&SHA256, value.as_bytes());
        let of_value = |given: &Given<T>| given.hash.as_ref() == hash.as_ref() && given.ends > now;
        self.given.iter().position(of_value)
    }

    pub(super) fn forget_old(&mut self, now: Instant) {
        while self.given.front().is_some_and(|given| given.ends <= now) {
            self.given.pop_front();
        }
        if self.given.is_empty() {
            self.given.shrink_to_fit();
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.given.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_source_has_ten_requests_in_any_minute() {
        let (mut requests, start) = (Requests::default(), Instant::now());
        for second in 0..10 {
            assert_eq!(requests.count("a", start + second * SECOND), None);
        }
        assert_eq!(requests.count("a", start + 10 * SECOND), Some(50 * SECOND));
        assert_eq!(requests.count("b", start + 10 * SECOND), None);
        assert_eq!(
            requests.count("a", start + MINUTE),
            None,
            "the first is a minute ago"
        );
        assert_eq!(requests.count("a", start + MINUTE), Some(SECOND));
        requests.forget_old(start + 3 * MINUTE);
        assert!(requests.is_empty());
    }

    #[test]
    fn the_source_that_came_longest_ago_makes_room_for_a_new_one() {
        let (mut requests, start) = (Requests::default(), Instant::now());
        for _ in 0..PER_MINUTE {
            requests.count("first", start);
        }
        let second = start + SECOND;
        for n in 1..SOURCES_MAX {
            requests.count(&n.to_string(), second);
        }
        assert!(requests.count("first", second).is_some());
        assert_eq!(requests.count("new", second), None);
        assert_eq!(requests.0.len(), SOURCES_MAX);
        assert_eq!(requests.count("first", second), None, "forgotten");
    }

    #[test]
    fn a_value_counts_once_and_only_for_a_while() {
        let (mut once, start) = (Once::new(MINUTE), Instant::now());
        let mut give = |what| once.give("a", what, start).unwrap();
        let (first, second) = (give(1), give(2));
        assert_eq!(first.expose().len(), 43, "256 bits in base64url");
        assert_eq!(once.take(first.expose(), start), Some(1));
        assert_eq!(once.take(first.expose(), start), None);
        assert_eq!(once.take("", start), None);
        assert_eq!(once.take(second.expose(), start + MINUTE), None);
        assert!(once.is_empty());
    }

    #[test]
    fn a_source_has_four_values_open_and_replaces_only_its_own() {
        let (mut once, start) = (Once::new(MINUTE), Instant::now());
        let other = once.give("b", 0, start).unwrap();
        let of_a: Vec<Secret> = (1..=5).map(|n| once.give("a", n, start).unwrap()).collect();
        let back: Vec<Option<i32>> = of_a
            .iter()
            .map(|value| once.take(value.expose(), start))
            .collect();
        assert_eq!(back, [None, Some(2), Some(3), Some(4), Some(5)]);
        assert_eq!(once.take(other.expose(), start), Some(0));
    }
}
