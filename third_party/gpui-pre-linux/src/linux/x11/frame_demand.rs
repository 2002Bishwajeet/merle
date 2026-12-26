// Modified by Merle: a new file, the pace of a window's refresh loop (third_party/README.md, #814).

//! The published loop ticks at the display's rate for as long as a window shows, which wakes an app that draws nothing
//! 60 times a second or more. A window here keeps that rate while something asks for frames, and is otherwise only
//! looked at now and then.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// How long the loop keeps the display's rate after the last demand: GPUI goes on presenting for a second after fast
/// input.
const LINGER: Duration = Duration::from_millis(1100);
/// How often a resting window is looked at. Whatever asks for a frame without saying so waits this long at most.
const IDLE_INTERVAL: Duration = Duration::from_millis(250);

pub(crate) struct FrameDemand {
    last: Cell<Instant>,
    resting: Cell<bool>,
    wake: Box<dyn Fn()>,
}

impl FrameDemand {
    /// `wake` has to restart the loop, which may wait up to [`IDLE_INTERVAL`] for its next tick.
    pub(crate) fn new(now: Instant, wake: impl Fn() + 'static) -> Self {
        Self {
            last: Cell::new(now),
            resting: Cell::new(false),
            wake: Box::new(wake),
        }
    }

    /// Something asks for a frame.
    pub(crate) fn demand(&self, now: Instant) {
        self.last.set(now);
        if self.resting.replace(false) {
            (self.wake)();
        }
    }

    /// When the tick after the one due at `scheduled` is due. Frames the loop was too late for are skipped.
    pub(crate) fn next_tick(
        &self,
        mut scheduled: Instant,
        now: Instant,
        refresh_rate: Duration,
    ) -> Instant {
        if now.saturating_duration_since(self.last.get()) >= LINGER {
            self.resting.set(true);
            return now + IDLE_INTERVAL;
        }
        while scheduled < now {
            scheduled += refresh_rate;
        }
        scheduled
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    const RATE: Duration = Duration::from_millis(16);

    fn demand(start: Instant) -> (FrameDemand, Rc<Cell<u32>>) {
        let wakes = Rc::new(Cell::new(0));
        let counted = wakes.clone();
        let demand = FrameDemand::new(start, move || counted.set(counted.get() + 1));
        (demand, wakes)
    }

    #[test]
    fn keeps_the_displays_rate_after_demand_and_skips_late_frames() {
        let start = Instant::now();
        let (demand, _) = demand(start);
        assert_eq!(demand.next_tick(start, start, RATE), start);
        let late = start + RATE * 2 + Duration::from_millis(1);
        assert_eq!(demand.next_tick(start, late, RATE), start + RATE * 3);
    }

    #[test]
    fn rests_without_demand() {
        let start = Instant::now();
        let (demand, _) = demand(start);
        let quiet = start + LINGER;
        assert_eq!(demand.next_tick(quiet, quiet, RATE), quiet + IDLE_INTERVAL);
    }

    #[test]
    fn demand_wakes_a_resting_loop_once() {
        let start = Instant::now();
        let (demand, wakes) = demand(start);
        demand.demand(start);
        assert_eq!(wakes.get(), 0, "the loop was not resting");

        let quiet = start + LINGER;
        demand.next_tick(quiet, quiet, RATE);
        demand.demand(quiet);
        demand.demand(quiet);
        assert_eq!(wakes.get(), 1);
        assert_eq!(demand.next_tick(quiet, quiet, RATE), quiet);
    }
}
