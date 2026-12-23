//! What the show clock counts: the ticks of a projector output or of a timer, on a grid.
//!
//! A tick reaches the [`Pacer`] as a moment: an output's thread woke after a vsync, or the
//! ticker's turn came. The moment is never early but often a little late, and at times most of a
//! period late, when the system let the thread wait. Rounding each gap alone turns one such tick
//! into two frames and the next, on time again, into another one: a jump in the picture and a
//! frame too many. So the pacer keeps a grid, the times at which ticks are expected, and counts
//! the grid lines a tick has passed.
//!
//! **The rule for a step.** A picture shown one frame early or late in show time is invisible;
//! a picture held twice, or a jump over a frame, is not. So:
//!
//! - A tick moves the clock by exactly one frame, however late it is, unless whole periods went
//!   by without one.
//! - Then the picture has stood still already, and the clock jumps by exactly the periods that
//!   went by.
//! - What the clock is ahead or behind meanwhile ([`Pacer::owed`]) is settled inside the next
//!   such jump, where it does not show. Only a whole frame owed is settled at once.
//!
//! So the clock is always within one frame of what paces it.
//!
//! **The grid follows its source.** A tick earlier than expected moves the grid at once, since a
//! tick cannot come before its vsync. A late one says nothing by itself, but when all of
//! [`WINDOW`] ticks were late, the grid moves by the least of them. So wake-ups do not move it,
//! and a display with another phase is met within a third of a second. A display slightly off the
//! show rate (59.94 Hz for 60 fps) runs show time at its own pace: from the same moves the grid
//! learns its refresh period, once two windows in a row drift the same way: another phase moves
//! the grid in one window only. The timer's ticks follow wall time instead: whatever moves the
//! grid under them is owed to the clock. So do the ticks of a display that turns out much faster
//! than the show, as one does that has just changed its refresh rate and still paces.

use std::time::{Duration, Instant};

use serde::Serialize;

use crate::Rate;

/// Ticks after which the grid moves on to where the least late of them came.
const WINDOW: u32 = 16;
/// Part of the grid's drift over a window that its spacing takes on.
const LEARN: f64 = 0.5;
/// How far a display's refresh period may be from the frame period. Outputs up to a percent off
/// may pace (the output crate decides).
const OFF_RATE: f64 = 0.012;
/// A tick this little before a grid line has passed it. A wake-up can be late by nearly a period
/// less this and still be told from a missed one.
const EARLY: f64 = 0.05;
/// Ticks closer together than this part of a period, two in a row, are those of a display that
/// runs faster than the show.
const FAST: f64 = 0.9;

/// What drives the show clock at the moment ([`Pacer::source`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PaceSource {
    /// A projector output's vsync.
    Vsync,
    /// A timer: no output paces, or its vsync stopped arriving.
    Timer,
}

/// Paces the show clock from a projector output's vsync or, without one, from a timer thread's
/// ticks. When neither has come for [`Pacer::FALLBACK_PERIODS`] frame periods, it counts time by
/// itself. See the module's text for how it counts.
#[derive(Clone, Debug)]
pub struct Pacer {
    /// The frame period in seconds.
    period: f64,
    /// The period between the grid's lines: a display's own refresh period as far as learned.
    spacing: f64,
    /// The last grid line counted.
    line: Instant,
    /// The ticks since the grid was last looked at.
    window: Window,
    /// The source is new, and the grid has not found its phase: what moves the grid until the
    /// first window is full is owed, as with the timer.
    settling: bool,
    /// The drift of the window before, in periods per line.
    drift: f64,
    /// The last tick came less than [`FAST`] after its grid line.
    early: bool,
    /// Two such ticks came in a row: how many others have to come until the source passes for
    /// one at the show rate again.
    fast: u32,
    /// Frames the clock is behind what paces it (negative: ahead), at most one.
    owed: f64,
    /// The last tick, `None` once the pacer counts by itself.
    last: Option<(PaceSource, Instant)>,
    /// The last vsync, kept beside `last` so the ticks a timer still sends do not count.
    vsync: Option<Instant>,
}

/// Some ticks of one source against the grid, in periods.
#[derive(Clone, Copy, Debug, Default)]
struct Window {
    ticks: u32,
    lines: f64,
    /// How late the least late one was.
    least: f64,
    /// What early ones moved the grid back by.
    early: f64,
}

impl Window {
    /// Takes in a tick `off` periods after its grid line, the last of `lines`. Gives how far the
    /// grid moves, and how far it drifted per line when the window is full.
    fn add(&mut self, lines: f64, off: f64) -> (f64, Option<f64>) {
        self.least = if self.ticks == 0 { off } else { self.least.min(off) };
        self.ticks += 1;
        self.lines += lines;
        let mut moved = 0.0;
        if off < 0.0 {
            moved = off;
            self.early += off;
            self.least = 0.0;
        }
        if self.ticks < WINDOW {
            return (moved, None);
        }
        let full = std::mem::take(self);
        (moved + full.least, Some((full.least + full.early) / full.lines.max(1.0)))
    }
}

impl Pacer {
    pub const FALLBACK_PERIODS: u32 = 3;

    pub fn new(rate: Rate, start: Instant) -> Self {
        let period = (f64::from(rate.den()) / f64::from(rate.num().max(1))).max(1e-6);
        Self {
            period,
            spacing: period,
            line: start,
            window: Window::default(),
            settling: true,
            drift: 0.0,
            early: false,
            fast: 0,
            owed: 0.0,
            last: None,
            vsync: None,
        }
    }

    /// `line` moved by `seconds`, which may be negative.
    fn shifted(line: Instant, seconds: f64) -> Instant {
        let by = Duration::try_from_secs_f64(seconds.abs()).unwrap_or_default();
        if seconds < 0.0 { line.checked_sub(by) } else { line.checked_add(by) }.unwrap_or(line)
    }

    /// Seconds from the last grid line to `at`, negative before it.
    fn since_line(&self, at: Instant) -> f64 {
        at.saturating_duration_since(self.line).as_secs_f64()
            - self.line.saturating_duration_since(at).as_secs_f64()
    }

    fn silence(&self) -> Duration {
        Duration::try_from_secs_f64(self.period * f64::from(Self::FALLBACK_PERIODS)).unwrap_or(Duration::MAX)
    }

    /// Whether an output's vsync came recently enough to pace.
    pub fn vsync_recent(&self, now: Instant) -> bool {
        self.vsync.is_some_and(|v| now.saturating_duration_since(v) < self.silence())
    }

    pub fn source(&self, now: Instant) -> PaceSource {
        if self.vsync_recent(now) { PaceSource::Vsync } else { PaceSource::Timer }
    }

    /// The frames the show clock moves by at `now`, and the moment that made it move: the newest
    /// `vsync` that arrived since the last call, else the newest `tick` of the timer while no
    /// output paces, else the time itself when both stay away. `None`: nothing is due.
    ///
    /// Ask with everything that has arrived, also after a cook pass of many periods: the ticks
    /// that waited meanwhile say what paces, not how long the pass took.
    pub fn answer(
        &mut self,
        vsync: Option<Instant>,
        tick: Option<Instant>,
        now: Instant,
    ) -> Option<(u64, Instant)> {
        let (frames, at) = if let Some(at) = vsync {
            self.vsync = self.vsync.max(Some(at));
            (self.tick(PaceSource::Vsync, at), at)
        } else if let Some(at) = tick.filter(|at| !self.vsync_recent(*at)) {
            (self.tick(PaceSource::Timer, at), at)
        } else if now >= self.next_deadline() {
            (self.count_alone(now), now)
        } else {
            return None;
        };
        (frames > 0).then_some((frames, at))
    }

    /// When to look again without a tick: the moment the ticks would count as stopped, or the
    /// next grid line while the pacer counts by itself.
    pub fn next_deadline(&self) -> Instant {
        match self.last {
            Some((_, at)) => at.checked_add(self.silence()).unwrap_or(at),
            None => Self::shifted(self.line, self.period),
        }
    }

    fn tick(&mut self, source: PaceSource, at: Instant) -> u64 {
        let before = self.last.replace((source, at));
        let same = before.is_some_and(|(s, _)| s == source);
        if let Some((_, last)) = before
            && at <= last
        {
            // Two outputs' threads raced: the period of this one is counted.
            self.last = Some((source, last));
            return 0;
        }
        let passed = self.since_line(at) / self.spacing;
        if !same && passed <= -1.0 {
            // Sent late by a thread that was held up. The time since is counted already.
            self.last = before;
            return 0;
        }
        let early = std::mem::replace(&mut self.early, same && passed < FAST);
        if !same {
            // Another source, whose phase has nothing to do with the grid's.
            self.spacing = self.period;
            self.window = Window::default();
            self.drift = 0.0;
            self.fast = 0;
            self.settling = true;
            self.line = at;
            return self.settle((passed + self.owed).max(-1.0));
        }
        // Each of its ticks would count as a frame, or none would: the time between them counts.
        if early && self.early {
            self.fast = WINDOW;
        } else if !self.early {
            self.fast = self.fast.saturating_sub(1);
        }
        if self.fast > 0 {
            self.settling = true;
            self.spacing = self.period;
        }
        let lines = (passed + EARLY).floor();
        if lines < 1.0 && passed < 0.5 {
            // The tick before was so late that it passed for this one: its period is counted.
            // The picture moves on all the same, a frame ahead.
            self.line = at;
            self.window = Window::default();
            let owes_all = self.settling || source == PaceSource::Timer;
            self.owed += if owes_all { passed - 1.0 } else { -1.0 };
            return self.step(1.0);
        }
        let lines = lines.max(1.0);
        let (moved, drift) = self.window.add(lines, passed - lines);
        self.line = Self::shifted(self.line, (lines + moved) * self.spacing);
        if let (PaceSource::Vsync, Some(drift), 0) = (source, drift, self.fast) {
            let before = std::mem::replace(&mut self.drift, drift);
            let steady =
                if before * drift > 0.0 { before.abs().min(drift.abs()).copysign(drift) } else { 0.0 };
            let (least, most) = (self.period * (1.0 - OFF_RATE), self.period * (1.0 + OFF_RATE));
            self.spacing = (self.spacing * (1.0 + LEARN * steady)).clamp(least, most);
        }
        if self.settling || source == PaceSource::Timer {
            self.owed += moved;
        }
        self.settling &= self.window.ticks > 0;
        self.step(lines)
    }

    /// Frames due while no tick comes: the periods that passed by the clock on the wall.
    fn count_alone(&mut self, now: Instant) -> u64 {
        self.last = None;
        self.spacing = self.period;
        let lines = (self.since_line(now) / self.period).floor();
        if lines < 1.0 {
            return 0;
        }
        self.line = Self::shifted(self.line, lines * self.period);
        self.step(lines)
    }

    /// The step for `lines` periods. With more than one the picture stood still, and what is
    /// owed goes along; with one, only a whole frame owed changes the step.
    fn step(&mut self, lines: f64) -> u64 {
        let extra = if lines > 1.0 {
            self.owed.round()
        } else if self.owed >= 1.0 {
            1.0
        } else if self.owed < -1.0 {
            -1.0
        } else {
            0.0
        };
        self.owed -= extra;
        whole(lines + extra)
    }

    /// The step at a change of source, `total` frames behind: a single one if that leaves less
    /// than a frame owed. None right after a pass, whose picture the new source shows.
    fn settle(&mut self, total: f64) -> u64 {
        let step = if total < 0.5 {
            0.0
        } else if total < 2.0 {
            1.0
        } else {
            total.round()
        };
        self.owed = total - step;
        whole(step)
    }
}

/// A count of frames; `as` saturates and takes NaN and negative numbers as 0.
fn whole(frames: f64) -> u64 {
    frames.round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    const VSYNC: PaceSource = PaceSource::Vsync;
    const TIMER: PaceSource = PaceSource::Timer;

    /// The frame period of the shows here, in seconds.
    const P: f64 = 1.0 / 60.0;

    /// Random numbers that are the same in every run (xorshift).
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// A tick that is due at `due` (frame periods since the start) and comes at `at`.
    #[derive(Clone, Copy)]
    struct Beat {
        source: PaceSource,
        due: f64,
        at: f64,
    }

    /// Ticks from `from` to `to`, every `spacing` periods; `part` of them late by up to `most`.
    fn beats(source: PaceSource, from: f64, to: f64, spacing: f64, part: f64, most: f64) -> Vec<Beat> {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
        let n = ((to - from) / spacing) as u64;
        (1..=n)
            .map(|i| {
                let due = from + i as f64 * spacing;
                let late = if dice.roll() < part { dice.roll() * most } else { dice.roll() * 0.005 };
                Beat { source, due, at: due + late * spacing }
            })
            .collect()
    }

    /// What a show made of its ticks.
    #[derive(Debug, Default)]
    struct Run {
        passes: u64,
        frames: u64,
        /// Passes that moved the clock by more than one frame.
        jumps: u64,
        /// Ticks after the start that moved nothing: the picture stood.
        held: u64,
        /// The clock against the ticks due so far, in frames: the most ahead and behind.
        ahead: f64,
        behind: f64,
    }

    /// Plays `beats` as the cook thread does: it takes everything that arrived, cooks one pass
    /// of `cost(pass)` periods and looks again. `truth(t)` is the frame that is due at `t`.
    fn play(beats: &[Beat], cost: impl Fn(u64) -> f64, truth: impl Fn(f64) -> f64) -> Run {
        let start = Instant::now();
        let at = |t: f64| start + Duration::from_secs_f64(t * P);
        let mut pacer = Pacer::new(Rate::FPS_60, start);
        let mut run = Run::default();
        let (mut now, mut next) = (0.0_f64, 0);
        let end = beats.last().map_or(0.0, |b| b.at);
        while now < end {
            let deadline = pacer.next_deadline().saturating_duration_since(start).as_secs_f64() / P;
            let arrival = beats.get(next).map_or(f64::MAX, |b| b.at);
            now = now.max(deadline.min(arrival));
            let (mut vsync, mut tick) = (None, None);
            while let Some(b) = beats.get(next).filter(|b| b.at <= now) {
                *(if b.source == VSYNC { &mut vsync } else { &mut tick }) = Some(*b);
                next += 1;
            }
            let Some((frames, moved)) =
                pacer.answer(vsync.map(|b| at(b.at)), tick.map(|b| at(b.at)), at(now))
            else {
                run.held += u64::from(vsync.or(tick).is_some() && now > 3.0);
                // The deadline's moment, rounded to whole nanoseconds, may come a little early.
                now += 1e-6;
                continue;
            };
            run.passes += 1;
            run.frames += frames;
            run.jumps += u64::from(frames > 1);
            // Measured against when the tick was due, not when it woke somebody.
            let due = [vsync, tick].into_iter().flatten().find(|b| at(b.at) == moved);
            let off = run.frames as f64 - truth(due.map_or(now, |b| b.due));
            run.ahead = run.ahead.max(off);
            run.behind = run.behind.max(-off);
            now += cost(run.passes);
        }
        run
    }

    const QUICK: fn(u64) -> f64 = |_| 0.3;
    const HOUR: f64 = 216_000.0;

    #[test]
    fn ticks_on_time_are_a_frame_each() {
        for source in [VSYNC, TIMER] {
            let r = play(&beats(source, 0.0, 10_000.0, 1.0, 0.0, 0.0), QUICK, |t| t);
            assert_eq!((r.passes, r.frames, r.jumps, r.held), (10_000, 10_000, 0, 0), "{source:?} {r:?}");
        }
    }

    #[test]
    fn a_late_wake_up_is_no_jump_and_gains_no_frame() {
        for part in [0.01, 0.05] {
            for source in [VSYNC, TIMER] {
                let b = beats(source, 0.0, HOUR, 1.0, part, 0.9);
                let r = play(&b, QUICK, |t| t);
                assert_eq!((r.frames, r.jumps, r.held), (b.len() as u64, 0, 0), "{part} {source:?} {r:?}");
            }
        }
    }

    #[test]
    fn a_wake_up_a_whole_period_late_costs_one_jump_and_no_frame() {
        let mut b = beats(VSYNC, 0.0, 1000.0, 1.0, 0.0, 0.0);
        for i in [200, 400, 600] {
            b[i].at = b[i].due + 0.99;
        }
        let r = play(&b, |_| 0.001, |t| t);
        // Counted as a missed tick, the next one moves the picture on all the same; the frame
        // ahead goes into the next gap, which then needs no jump.
        assert!(r.jumps <= 2 && r.held == 0 && r.ahead <= 2.0, "{r:?}");
        assert!(r.frames.abs_diff(1000) <= 1, "{r:?}");
    }

    #[test]
    fn missed_ticks_are_jumped_over_exactly() {
        for missing in [1_usize, 2, 30, 1000] {
            for source in [VSYNC, TIMER] {
                let mut b = beats(source, 0.0, 3000.0, 1.0, 0.0, 0.0);
                b.drain(500..500 + missing);
                let r = play(&b, QUICK, |t| t);
                assert_eq!(r.frames, 3000, "{missing} {source:?} {r:?}");
                // The pacer may have counted by itself just before the ticks come back.
                assert!(r.behind < 0.1 && r.ahead < 0.1 && r.held <= 1, "{missing} {source:?} {r:?}");
            }
        }
    }

    #[test]
    fn passes_longer_than_a_frame_keep_the_clock_on_time() {
        // In the endurance run the clock lost 38,593 frames in eight hours: after a pass of more
        // than three periods the clock counted by itself, forgot the tick before, and took the
        // tick that had waited as a single frame whatever time the pass had taken.
        for cost in [1.4, 2.5, 3.5, 4.0, 7.3] {
            for source in [VSYNC, TIMER] {
                let r = play(&beats(source, 0.0, 20_000.0, 1.0, 0.05, 0.9), |_| cost, |t| t);
                assert!(r.ahead <= 1.0 && r.behind <= 1.0, "{cost} {source:?} {r:?}");
            }
        }
        // Now and then a long pass, as a shader compiling makes one.
        let r =
            play(&beats(TIMER, 0.0, HOUR, 1.0, 0.01, 0.9), |n| if n % 97 == 0 { 4.3 } else { 0.4 }, |t| t);
        assert!(r.ahead <= 1.0 && r.behind <= 1.0, "{r:?}");
    }

    #[test]
    fn a_display_a_little_off_the_show_rate_paces_at_its_own() {
        for hz in [59.4, 59.94, 60.06, 60.6] {
            let spacing = 60.0 / hz;
            let b = beats(VSYNC, 0.0, HOUR, spacing, 0.0, 0.0);
            let r = play(&b, QUICK, |t| t / spacing);
            assert_eq!((r.frames, r.jumps, r.held), (b.len() as u64, 0, 0), "{hz} Hz {r:?}");
            // Late wake-ups on top. While the grid learns the period, a late tick of a display a
            // whole percent off may pass for a missed one.
            let b = beats(VSYNC, 0.0, HOUR, spacing, 0.05, 0.85);
            let r = play(&b, QUICK, |t| t / spacing);
            assert!(r.jumps <= 1 && r.held == 0 && r.frames.abs_diff(b.len() as u64) <= 1, "{hz} Hz {r:?}");
        }
    }

    #[test]
    fn changes_between_vsync_and_timer_do_not_drift() {
        // Vsyncs and timer by turns, each at another phase, with late ticks and gaps between.
        let mut b = Vec::new();
        let mut dice = Dice(7);
        let mut t = 0.0;
        for i in 0..2000 {
            let source = if i % 2 == 0 { VSYNC } else { TIMER };
            let from = t + dice.roll() * 4.0;
            t = from + 5.0 + dice.roll() * 60.0;
            b.extend(beats(source, from, t, 1.0, 0.05, 0.9));
        }
        // On a machine where a pass takes too long now and then, too.
        for cost in [QUICK, |n| if n % 50 == 0 { 3.7 } else { 0.4 }] {
            let r = play(&b, cost, |t| t);
            // A frame, and a little for the first ticks of a source whose phase is not known yet.
            assert!(r.ahead <= 1.2 && r.behind <= 1.5, "{r:?} after {t} periods");
        }
    }

    #[test]
    fn another_display_with_another_phase_costs_no_jump() {
        for phase in [0.1, 0.4, 0.6, 0.9] {
            let mut b = beats(VSYNC, 0.0, 1000.0, 1.0, 0.0, 0.0);
            b.extend(beats(VSYNC, 1000.0 + phase, 3000.0, 60.0 / 59.94, 0.0, 0.0));
            let r = play(&b, QUICK, |t| t);
            assert_eq!((r.frames, r.jumps, r.held), (b.len() as u64, 0, 0), "{phase} {r:?}");
        }
    }

    #[test]
    fn a_stall_after_a_change_of_display_is_counted_exactly() {
        for phase in [0.1, 0.4, 0.6, 0.9] {
            // Long enough for the grid to have moved, too short for it to have settled.
            for ticks in [16.0, 20.0, 33.0, 50.0] {
                let mut b = beats(VSYNC, 0.0, 1000.0, 1.0, 0.0, 0.0);
                b.extend(beats(VSYNC, 1000.0 + phase, 1000.0 + phase + ticks, 1.0, 0.0, 0.0));
                b.extend(beats(VSYNC, 8200.0 + phase + ticks, 8300.0 + phase + ticks, 1.0, 0.0, 0.0));
                let r = play(&b, |n| if n == 1000 + ticks as u64 { 7200.0 } else { 0.3 }, |t| t);
                assert!(r.ahead <= 1.1 && r.behind <= 1.1, "{phase} {ticks} {r:?}");
            }
        }
    }

    #[test]
    fn a_display_that_turns_faster_neither_stops_nor_races_the_clock() {
        for hz in [75.0, 100.0, 120.0, 144.0, 165.0, 240.0] {
            for periods in [15.0, 60.0, 600.0] {
                let mut b = beats(VSYNC, 0.0, 1000.0, 1.0, 0.0, 0.0);
                b.extend(beats(VSYNC, 1000.0, 1000.0 + periods, 60.0 / hz, 0.05, 0.8));
                b.extend(beats(TIMER, 1000.0 + periods, 2000.0 + periods, 1.0, 0.0, 0.0));
                let r = play(&b, |_| 0.01, |t| t);
                assert!(r.ahead <= 2.0 && r.behind <= 2.0 && r.jumps <= 1, "{hz} Hz {periods} {r:?}");
            }
        }
    }

    #[test]
    fn a_tick_that_was_held_up_counts_no_time_twice() {
        let start = Instant::now();
        let at = |t: f64| start + Duration::from_secs_f64(t * P);
        for source in [VSYNC, TIMER] {
            let mut p = Pacer::new(Rate::FPS_60, start);
            let mut frames = 0;
            let mut ask = |tick: Option<f64>, now: f64| {
                let tick = tick.map(at);
                let (v, t) = if source == VSYNC { (tick, None) } else { (None, tick) };
                frames += p.answer(v, t, at(now)).map_or(0, |(n, _)| n);
                frames
            };
            for i in 1..=100 {
                ask(Some(f64::from(i)), f64::from(i));
            }
            // The thread that ticks is held up for ten seconds, and the pacer counts by itself.
            for i in 104..=700 {
                ask(None, f64::from(i) + 0.1);
            }
            assert_eq!(ask(None, 700.2), 700, "{source:?}");
            assert_eq!(ask(Some(101.0), 700.3), 700, "{source:?}");
            for i in 701..=800 {
                ask(Some(f64::from(i)), f64::from(i));
            }
            assert!(ask(None, 800.1).abs_diff(800) <= 1, "{source:?}");
        }
    }

    #[test]
    fn an_hour_asleep_passes_at_once() {
        let mut b = beats(TIMER, 0.0, 100.0, 1.0, 0.0, 0.0);
        b.extend(beats(TIMER, 100.0 + HOUR + 0.4, 400.0 + HOUR, 1.0, 0.0, 0.0));
        let r = play(&b, QUICK, |t| t);
        assert!(r.ahead <= 1.0 && r.behind <= 1.0 && r.jumps <= 2, "{r:?}");
    }

    #[test]
    fn without_ticks_the_pacer_counts_time_itself() {
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        let mut p = Pacer::new(Rate::FPS_60, start);
        assert_eq!(p.source(start), PaceSource::Timer);
        assert_eq!(p.answer(None, None, start), None);
        assert_eq!(p.answer(None, None, ms(17)), Some((1, ms(17))));
        assert_eq!(p.answer(None, None, ms(20)), None);
        assert_eq!(p.answer(None, None, ms(101)), Some((5, ms(101))));
        // Time going backwards (a clock glitch) is not negative.
        assert_eq!(p.answer(None, None, start), None);
        // Vsync takes over, and the timer's ticks do not count beside it.
        assert_eq!(p.answer(Some(ms(111)), None, ms(111)), Some((1, ms(111))));
        assert_eq!(p.source(ms(112)), PaceSource::Vsync);
        assert_eq!(p.answer(None, Some(ms(117)), ms(117)), None);
        assert_eq!(p.answer(Some(ms(127)), Some(ms(125)), ms(127)), Some((1, ms(127))));
        // A vsync from the past (threads racing) counts nothing.
        assert_eq!(p.answer(Some(ms(126)), None, ms(128)), None);
        // It stops: after three periods the frames missed are due at once.
        assert_eq!(p.answer(None, None, ms(170)), None);
        assert_eq!(p.answer(None, None, ms(178)), Some((3, ms(178))));
        assert_eq!(p.source(ms(178)), PaceSource::Timer);
        assert_eq!(p.answer(None, None, ms(195)), Some((1, ms(195))));
    }
}
