//! `chan.lfo`: a wave that repeats, one number per frame.
//!
//! A wave nobody touched runs with the show clock ([`Cycles`]), so any two at one rate swing
//! together and a render matches the live run. `reset` and `hold` take it off the clock: from
//! then on it counts its own way from where it was put, exact at any frame rate and also over
//! frames nobody asked for. A seek back puts it on the clock again.

use penumbra_core::{Chans, Curve, Error, Name, ParamSpec, Tick, Unit};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

use super::{Cycles, MAX_CYCLES_STEP, name_param, out};

/// How near the end of a wave counts as its end, in waves: a position that rounding left just
/// short of a whole wave starts the next one.
const WAVE_SLACK: f64 = 1e-9;

/// Registers `chan.lfo`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.lfo",
            "Generates a repeating signal for pulses, blinks or movement. Choose a sine, triangle, square, \
             sawtooth or pulse wave.",
        )
        .param(
            ParamSpec::float("rate", 1.0)
                .range(0.01, 100.0)
                .curve(Curve::Log)
                .unit(Unit::Hertz)
                .doc("Full waves per second: 1 Hz is one up and down each second, 0.1 one every ten seconds"),
        )
        .param(
            ParamSpec::choice("shape", &["sine", "triangle", "square", "saw", "pulse"])
                .doc("The form of one wave, before amplitude and offset: from -1 to 1, `pulse` from 0 to 1")
                .choice_doc("sine", "smoothly up and down, slow at the turns")
                .choice_doc("triangle", "straight up and straight down at an even speed")
                .choice_doc("square", "1 for the first part of each wave, as long as `width` says, then -1")
                .choice_doc("saw", "rising evenly from -1 to 1, then jumping back")
                .choice_doc(
                    "pulse",
                    "1 for the one frame in which a wave begins, else 0: a trigger at a steady rate. After a \
                     `reset` it comes in the first frame in which the wave runs again. At the frame rate \
                     and above it stays 1",
                ),
        )
        .param(
            ParamSpec::float("width", 0.5)
                .clamp(0.0, 1.0)
                .range(0.0, 1.0)
                .doc(
                    "Share of each wave that the square is up: 0.1 is a short blink, 0 never up, 1 always. \
                     Below 0.5 an up phase shorter than a frame shows for one frame",
                )
                .applies_when("shape", &["square"]),
        )
        .param(ParamSpec::float("amplitude", 1.0).range(0.0, 2.0).doc(
            "Half the swing: the value goes from offset - amplitude to offset + amplitude. A pulse goes \
                     from offset to offset + amplitude",
        ))
        .param(
            ParamSpec::float("offset", 0.0)
                .range(-1.0, 1.0)
                .doc("The centre the wave swings around; 0.5 with amplitude 0.5 gives 0 to 1"),
        )
        .param(
            ParamSpec::float("phase", 0.0).range(0.0, 1.0).more().doc(
                "Shift along the wave, in waves: 0.25 is a quarter wave ahead. Sets lfos of one rate apart",
            ),
        )
        .param(
            ParamSpec::bool("hold", false).doc(
                "The wave stands still while on, and goes on from there without a jump when it turns off",
            ),
        )
        .param(ParamSpec::bool("reset", false).doc(
            "Holds the wave at its start while on; it runs from there when it turns off. Without a reset \
             the wave follows the show clock, and lfos of one rate swing together. After a `reset` or a \
             `hold` it goes its own way until the show seeks back or the project opens again",
        ))
        .param(name_param())
        .output("out", DataKind::Chan)
        .time_dependent(),
        || Box::new(Lfo::default()) as Box<dyn Operator>,
    ))
}

/// Where a wave stood at a time, and its rate since.
#[derive(Clone, Copy)]
struct Anchor {
    at: Tick,
    cycles: f64,
    rate: f64,
}

impl Anchor {
    fn position(&self, now: Tick) -> f64 {
        self.cycles + Tick(now.0 - self.at.0).seconds() * self.rate
    }
}

#[derive(Default)]
struct Lfo {
    /// The wave on the show clock.
    cycles: Cycles,
    /// The wave's own way once `reset` or `hold` took it off the clock.
    own: Option<Anchor>,
    /// Time and position of the last cook.
    last: Option<(Tick, f64)>,
    starts: Starts,
}

impl Lfo {
    /// The wave's position at `now`, in waves.
    fn advance(&mut self, now: Tick, rate: f64, hold: bool, reset: bool) -> f64 {
        let last = self.last.filter(|(at, _)| now.0 >= at.0);
        if last.is_none() {
            // The first cook, or a seek back.
            self.own = None;
        }
        let gap = last.map_or(0.0, |(at, _)| Tick(now.0 - at.0).seconds());
        let clocked = self.own.is_none();
        let position = if reset {
            self.own = Some(Anchor { at: now, cycles: 0.0, rate });
            0.0
        } else if hold {
            let stood = match last {
                // Not cooked for a while, a wave on the clock is where the clock says.
                Some((_, p)) if !(clocked && gap > MAX_CYCLES_STEP) => p,
                _ => now.seconds() * rate,
            };
            self.own = Some(Anchor { at: now, cycles: stood, rate });
            stood
        } else if let Some(mut own) = self.own {
            if own.rate != rate
                && let Some((at, p)) = last
            {
                own = Anchor { at, cycles: p, rate };
            }
            self.own = Some(own);
            own.position(now)
        } else {
            self.cycles.advance(now, rate)
        };
        let position = if position.is_finite() { position } else { 0.0 };
        self.last = Some((now, position));
        position
    }
}

/// Finds the frames in which a wave begins, for `pulse`. Positions are in waves with the phase
/// added; a wave begins where one arrives at a whole number, from either side.
#[derive(Default)]
struct Starts {
    /// The frame of the last cook, and the position there.
    last: Option<(Tick, f64)>,
    /// Where this frame's step came from.
    from: f64,
    /// `reset` put the wave at its start, and it has not run since.
    waiting: bool,
}

/// What [`Starts::step`] needs to know about the wave at a cook.
struct Wave {
    /// The position without the phase.
    position: f64,
    phase: f64,
    rate: f64,
    hold: bool,
    reset: bool,
}

impl Starts {
    /// Whether a wave begins in the frame at `now`; `frame` is the length of a frame in seconds.
    fn step(&mut self, now: Tick, wave: &Wave, frame: f64) -> bool {
        let at = wave.position + wave.phase;
        // Just before the start of the wave, so that the start itself is still to come.
        let start = wave.phase - 2.0 * WAVE_SLACK * if wave.rate < 0.0 { -1.0 } else { 1.0 };
        match self.last {
            Some((last, _)) if now == last => {}
            Some((last, before)) if now > last => {
                let gap = Tick(now.0.saturating_sub(last.0)).seconds();
                let runs = !wave.reset && !wave.hold;
                self.from = if gap > MAX_CYCLES_STEP {
                    // Cooked again after a rest: only what begins in this very frame.
                    self.waiting &= !runs;
                    if runs { at - wave.rate * frame } else { at }
                } else if self.waiting && runs {
                    self.waiting = false;
                    start
                } else {
                    before
                };
            }
            // A show starts with a wave, also when its first frame comes a little late.
            None if now.seconds() <= MAX_CYCLES_STEP => self.from = start,
            // Made while the show runs, or sought back: only what begins in this very frame.
            _ => {
                self.waiting = false;
                self.from = at - wave.rate * frame;
            }
        }
        if wave.reset {
            self.waiting = true;
            self.from = at;
        }
        self.last = Some((now, at));
        if at >= self.from {
            (at + WAVE_SLACK).floor() > (self.from + WAVE_SLACK).floor()
        } else {
            (at - WAVE_SLACK).ceil() < (self.from - WAVE_SLACK).ceil()
        }
    }
}

/// Whether a square that fills the first `width` of each wave is up at the position `at`, reached
/// from `from`. An up phase that the step passed over whole is up now, so no blink is lost
/// between two frames. From half a wave on that takes a rate above half the frame rate, where
/// waves are lost anyway: there the square is what it is at that moment.
fn square(at: f64, from: f64, width: f64) -> bool {
    let x = at.rem_euclid(1.0);
    if x < width || width <= 0.0 || width >= 0.5 {
        return x < width;
    }
    let passed = if at > from {
        // More than the step before the start that `Starts` takes: a wave put at its start was
        // up there.
        from < (at - width).floor() - 3.0 * WAVE_SLACK
    } else {
        at < (from - width).floor()
    };
    passed || x > 1.0 - WAVE_SLACK
}

impl Operator for Lfo {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let now = cx.time().tick;
        let (rate, phase) = (cx.float("rate")?, cx.float("phase")?);
        let (hold, reset) = (cx.bool("hold")?, cx.bool("reset")?);
        let position = self.advance(now, rate, hold, reset);
        let wave = Wave { position, phase, rate, hold, reset };
        let begins = self.starts.step(now, &wave, 1.0 / cx.rate().as_f64());
        let x = (position + phase).rem_euclid(1.0);
        let up = |on: bool| if on { 1.0 } else { -1.0 };
        let wave = match cx.text("shape")? {
            "triangle" => 1.0 - 4.0 * (x - 0.5).abs(),
            "square" => up(square(position + phase, self.starts.from, cx.float("width")?)),
            "saw" => 2.0 * x - 1.0,
            "pulse" if begins => 1.0,
            "pulse" => 0.0,
            _ => (x * std::f64::consts::TAU).sin(),
        };
        let name = Name::new(cx.text("name")?).map_err(|e| e.context("`name`"))?;
        out(Chans::single(name, cx.float("offset")? + cx.float("amplitude")? * wave, cx.rate().as_f64())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(frame: i64) -> Tick {
        Tick::from_units(frame, 60)
    }

    /// The position at each of `frames`, with the rate, hold and reset that `at` gives there.
    fn run(frames: &[i64], at: impl Fn(i64) -> (f64, bool, bool)) -> Vec<f64> {
        let mut lfo = Lfo::default();
        frames
            .iter()
            .map(|&f| {
                let (rate, hold, reset) = at(f);
                let p = lfo.advance(tick(f), rate, hold, reset);
                assert_eq!(lfo.advance(tick(f), rate, hold, reset), p, "a second cook at {f}");
                p
            })
            .collect()
    }

    #[test]
    fn untouched_it_is_the_wave_on_the_clock_bit_for_bit() {
        // Steady stretches, rates that change, gaps of more than half a second, a seek back.
        let rates = [1.0, 0.37, 0.37, 7.3, 0.0, -2.1];
        let mut frames: Vec<i64> = (0..300).collect();
        frames.extend([400, 401, 402, 500, 10, 11, 12, 200]);
        let mut cycles = Cycles::default();
        let mut lfo = Lfo::default();
        for (i, &f) in frames.iter().enumerate() {
            let rate = rates[i / 20 % rates.len()];
            let (a, b) = (cycles.advance(tick(f), rate), lfo.advance(tick(f), rate, false, false));
            assert_eq!(a.to_bits(), b.to_bits(), "frame {f}");
        }
    }

    #[test]
    fn hold_stands_still_and_goes_on_without_a_jump() {
        let frames: Vec<i64> = (0..=300).collect();
        let held = |f: i64| (0.7, (100..200).contains(&f), false);
        let p = run(&frames, held);
        assert!(p[99..200].iter().all(|v| *v == p[99]), "still while held");
        for w in p.windows(2) {
            let d = w[1] - w[0];
            assert!(d == 0.0 || (d - 0.7 / 60.0).abs() < 1e-9, "{d}");
        }
        // Frames nobody asked for, two seconds of them, count as run and as held.
        let few = run(&[0, 60, 99, 100, 150, 199, 300], held);
        assert!((few[6] - p[300]).abs() < 1e-9, "{} {}", few[6], p[300]);
    }

    #[test]
    fn reset_starts_the_wave_there_and_it_keeps_its_own_time() {
        let frames: Vec<i64> = (0..=600).collect();
        // On for one frame; the rate changes later.
        let at = |f: i64| (if f > 300 { 2.0 } else { 0.5 }, false, f == 100);
        let p = run(&frames, at);
        assert_eq!(p[100], 0.0);
        assert!((p[300] - 0.5 * 200.0 / 60.0).abs() < 1e-9);
        assert!((p[600] - (0.5 * 200.0 + 2.0 * 300.0) / 60.0).abs() < 1e-9);
        // The same after a long gap: it does not fall back to the clock.
        let few = run(&[0, 100, 300, 600], at);
        assert!((few[3] - p[600]).abs() < 1e-9, "{}", few[3]);
        // A seek back does.
        let mut lfo = Lfo::default();
        lfo.advance(tick(50), 1.0, false, true);
        assert_eq!(lfo.advance(tick(30), 1.0, false, false), 0.5);
        // Opened with hold on, it stands where the clock says.
        assert_eq!(Lfo::default().advance(tick(30), 1.0, true, false), 0.5);
    }

    /// The frames of `frames` in which a wave begins, with the rate, phase, hold and reset that
    /// `at` gives there.
    fn starts(frames: impl Iterator<Item = i64>, at: impl Fn(i64) -> (f64, f64, bool, bool)) -> Vec<i64> {
        let mut lfo = Lfo::default();
        frames
            .filter(|&f| {
                let (rate, phase, hold, reset) = at(f);
                let mut cook = || {
                    let position = lfo.advance(tick(f), rate, hold, reset);
                    let wave = Wave { position, phase, rate, hold, reset };
                    lfo.starts.step(tick(f), &wave, 1.0 / 60.0)
                };
                let begins = cook();
                assert_eq!(cook(), begins, "a second cook at {f}");
                begins
            })
            .collect()
    }

    #[test]
    fn a_pulse_is_one_frame_at_the_start_of_each_wave() {
        for rate in [2.0, -2.0] {
            let every_30: Vec<i64> = (0..=20).map(|k| k * 30).collect();
            assert_eq!(starts(0..=600, |_| (rate, 0.0, false, false)), every_30, "{rate} Hz");
        }
        // A quarter wave ahead, the first start comes after three quarters.
        assert_eq!(starts(0..=100, |_| (1.0, 0.25, false, false)), [45]);
        assert_eq!(starts(0..=100, |_| (-1.0, 0.25, false, false)), [15, 75]);
        // As fast as the frames it stays up. Standing still it shows the start of the show.
        assert_eq!(starts(0..=9, |_| (60.0, 0.0, false, false)).len(), 10);
        assert_eq!(starts(0..=9, |_| (0.0, 0.0, false, false)), [0]);
        // Made in mid-show, it waits for the next wave.
        assert_eq!(starts(100..=200, |_| (1.0, 0.0, false, false)), [120, 180]);
        // A phase that moves takes the wave along.
        assert_eq!(starts(0..=100, |f| (0.0, f as f64 / 40.0, false, false)), [0, 40, 80]);
    }

    #[test]
    fn no_wave_starts_unseen_between_two_frames() {
        for rate in [1.0, 0.7, 7.3, 29.0, -1.0, -7.3] {
            // Every frame, and with one left out now and then.
            for skip in [1, 3, 7] {
                let cooked = (0..=6000).filter(|f| skip == 1 || f % skip != 1 || *f == 6000);
                let n = starts(cooked, |_| (rate, 0.0, false, false)).len() as f64;
                let want = (rate.abs() * 100.0 + 1e-6).floor() + 1.0;
                assert_eq!(n, want, "{rate} Hz, skipping one of {skip}");
            }
        }
        // Many waves in a gap show as one.
        assert_eq!(starts([0, 10, 35, 36].into_iter(), |_| (7.0, 0.0, false, false)), [0, 10, 35]);
    }

    #[test]
    fn a_square_of_any_width_loses_no_blink() {
        let rises = |rate: f64, width: f64| {
            let mut lfo = Lfo::default();
            let (mut rises, mut was) = (0, true);
            for f in 0..=600 {
                let position = lfo.advance(tick(f), rate, false, false);
                let (hold, reset) = (false, false);
                lfo.starts.step(tick(f), &Wave { position, phase: 0.0, rate, hold, reset }, 1.0 / 60.0);
                let on = square(position, lfo.starts.from, width);
                rises += i32::from(on && !was);
                was = on;
            }
            rises
        };
        for rate in [1.0, 0.7, 7.3, 29.0, -1.0, -7.3] {
            for width in [1e-6, 0.01, 0.3] {
                let (n, want) = (f64::from(rises(rate, width)), f64::abs(rate) * 10.0);
                assert!((n - want).abs() <= 1.0, "{rate} Hz, width {width}: {n} of {want}");
            }
        }
        assert_eq!((rises(7.3, 0.0), rises(7.3, 1.0)), (0, 0));
        // Half a wave is the plain square, whatever the step was.
        for i in 0..4000 {
            let at = f64::from(i) * 0.00937 - 11.0;
            for from in [at - 0.7, at, at + 0.7, at - 5.0] {
                assert_eq!(square(at, from, 0.5), at.rem_euclid(1.0) < 0.5);
            }
        }
        assert!(square(0.29, 0.28, 0.3) && !square(0.3, 0.29, 0.3));
        assert!(!square(0.3, 0.29, 0.0) && square(0.999, 0.99, 1.0));
    }

    #[test]
    fn a_pulse_missed_over_a_rest_is_not_made_up_for() {
        // Cooked again after 1.5 s, in the middle of a wave, on the clock and off it.
        let at = |_: i64| (1.0, 0.0, false, false);
        assert_eq!(starts((0..=10).chain(100..=130), at), [0, 120]);
        let at = |f: i64| (1.0, 0.0, false, f == 5);
        assert_eq!(starts((0..=10).chain(100..=130), at), [0, 6, 125]);
        // Right when a wave begins it does come.
        let at = |_: i64| (1.0, 0.0, false, false);
        assert_eq!(starts((0..=10).chain(120..=130), at), [0, 120]);
        // Let go of meanwhile, and still held.
        let at = |f: i64| (1.0, 0.0, false, (5..=50).contains(&f));
        assert_eq!(starts((0..=10).chain(95..=110), at), [0]);
        let at = |f: i64| (1.0, 0.0, f > 4 && f < 110, false);
        assert_eq!(starts((0..=10).chain(95..=112), at), [0]);
    }

    #[test]
    fn a_reset_gives_one_pulse_when_the_wave_runs_again() {
        // Let go after frame 119: the wave starts, and the next one is counted from there.
        for from in [119, 100] {
            let at = |f: i64| (1.0, 0.0, false, (from..120).contains(&f));
            assert_eq!(starts(0..=250, at), [0, 60, 120, 179, 239], "held from {from}");
        }
        // Held as well, it waits for that too. A hold alone gives none.
        let at = |f: i64| (1.0, 0.0, (110..150).contains(&f), (100..120).contains(&f));
        assert_eq!(starts(0..=200, at), [0, 60, 150]);
        let at = |f: i64| (1.0, 0.0, (61..=100).contains(&f), false);
        assert_eq!(starts(0..=170, at), [0, 60, 160]);
    }
}
