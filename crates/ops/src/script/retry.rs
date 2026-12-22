//! When a script stopped by the watchdog runs again.
//!
//! One call past `timeout` says little: the machine may have been busy with something else for a
//! moment. So the node tries again, after a pause. A script that really hangs costs time with
//! every try, though: the cook waits for it, and every other script does too, since they share
//! one Python thread. Hence the pauses grow with the tries and with the time a call held Python.
//!
//! - The first pause is 1 s, or ten times what the call held Python: long enough for a hiccup to
//!   pass, short enough for a show.
//! - The next ones are 10, 100 and 1000 s, and at least a hundred times what the call held
//!   Python. So from the second try on a hanging script takes at most 1 % of the time.
//! - After [`TRIES`] timeouts without a call in time between them, the node stops for good. With
//!   the default `timeout` that is after 18 minutes and at most 1 s of hanging in all.
//! - A script that hangs now and then, with good calls between, never stops for good, but its
//!   pauses grow just the same. They start over once it ran without a timeout for 100 s, or a
//!   hundred times what the last one held Python.

use std::time::{Duration, Instant};

/// Timeouts in a row after which a script stays stopped.
pub(super) const TRIES: u32 = 5;

/// The shortest pause after the first timeout, the second and so on.
const PAUSES: [Duration; 4] =
    [Duration::from_secs(1), Duration::from_secs(10), Duration::from_secs(100), Duration::from_secs(1000)];

/// How many times longer than the call held Python the first pause is at least.
const FIRST: u32 = 10;
/// The same for the pauses after it, and for the time without a timeout that starts them over.
const LATER: u32 = 100;

/// The shortest time without a timeout after which the pauses start over.
const CALM: Duration = Duration::from_secs(100);

/// The timeouts of one script so far.
#[derive(Default)]
pub(super) struct Timeouts {
    /// Since the last call that ended in time.
    in_a_row: u32,
    /// The pause the next timeout gets.
    step: usize,
    /// When the script may run again after the last timeout, and how long it has to run without
    /// another one for the pauses to start over.
    last: Option<(Instant, Duration)>,
}

impl Timeouts {
    /// A call ran past its limit and held Python for `held`, until `now`. The pause before the
    /// next try, or `None` when the script stays stopped.
    pub(super) fn timed_out(&mut self, held: Duration, now: Instant) -> Option<Duration> {
        if let Some((again, calm)) = self.last
            && now.saturating_duration_since(again) >= calm.saturating_add(held)
        {
            self.step = 0;
        }
        self.in_a_row += 1;
        if self.in_a_row >= TRIES {
            return None;
        }
        let factor = if self.step == 0 { FIRST } else { LATER };
        let shortest = PAUSES.get(self.step).or(PAUSES.last()).copied().unwrap_or_default();
        let pause = shortest.max(held.saturating_mul(factor));
        self.step = (self.step + 1).min(PAUSES.len() - 1);
        self.last = Some((now + pause, CALM.max(held.saturating_mul(LATER))));
        Some(pause)
    }

    /// A call ended in time. How many timeouts in a row came before it.
    pub(super) fn in_time(&mut self) -> u32 {
        std::mem::take(&mut self.in_a_row)
    }

    pub(super) fn in_a_row(&self) -> u32 {
        self.in_a_row
    }
}

/// A pause as the node's message gives it.
pub(super) fn spoken(pause: Duration) -> String {
    let s = pause.as_secs_f64();
    if s < 120.0 { format!("{s:.0} s") } else { format!("{:.0} min", s / 60.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: Duration = Duration::from_millis(100);

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn a_script_that_always_hangs_stops_for_good_and_costs_little() {
        for held in [0.02, 0.1, 0.2, 1.0, 10.0, 60.0].map(secs) {
            let mut t = Timeouts::default();
            let (mut now, mut lost, start) = (Instant::now(), Duration::ZERO, Instant::now());
            let mut pauses = Vec::new();
            loop {
                now += held;
                lost += held;
                let Some(pause) = t.timed_out(held, now) else { break };
                now += pause;
                pauses.push(pause);
            }
            assert_eq!(pauses.len() + 1, TRIES as usize);
            assert!(pauses.is_sorted(), "{pauses:?}");
            assert!(lost.as_secs_f64() < 0.02 * (now - start).as_secs_f64(), "{held:?}: {lost:?}");
            if held == HELD {
                assert_eq!(pauses, PAUSES);
            }
        }
    }

    #[test]
    fn a_script_that_hangs_now_and_then_goes_on_but_costs_little() {
        // Good calls for `good` seconds after every pause, then a hang.
        for (held, good) in
            [(0.1, 0.01), (0.1, 99.0), (0.1, 101.0), (20.0, 0.01), (20.0, 1999.0), (20.0, 2001.0)]
        {
            let held = secs(held);
            let mut t = Timeouts::default();
            let (mut now, mut lost, start) = (Instant::now(), Duration::ZERO, Instant::now());
            for _ in 0..200 {
                t.in_time();
                now += secs(good) + held;
                lost += held;
                now += t.timed_out(held, now).expect("good calls between: not for good");
            }
            assert!(lost.as_secs_f64() < 0.015 * (now - start).as_secs_f64(), "{held:?} {good}: {lost:?}");
        }
    }

    #[test]
    fn the_pauses_start_over_after_a_calm_time() {
        let mut t = Timeouts::default();
        let now = Instant::now();
        assert_eq!(t.timed_out(HELD, now), Some(secs(1.0)));
        // The pause itself is no calm time.
        let now = now + secs(1.0) + HELD;
        assert_eq!(t.timed_out(HELD, now), Some(secs(10.0)));
        assert_eq!(t.in_time(), 2);
        let now = now + secs(10.0) + secs(101.0);
        assert_eq!(t.timed_out(HELD, now), Some(secs(1.0)));
        assert_eq!(t.in_a_row(), 1);
    }

    #[test]
    fn a_pause_is_given_in_readable_units() {
        assert_eq!(spoken(secs(1.004)), "1 s");
        assert_eq!(spoken(secs(100.0)), "100 s");
        assert_eq!(spoken(secs(1000.0)), "17 min");
    }
}
