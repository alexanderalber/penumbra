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
/// short of a whole wave starts the next pulse.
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
                .doc("The form of one wave, from -1 to 1 before amplitude and offset")
                .choice_doc("sine", "smoothly up and down, slow at the turns")
                .choice_doc("triangle", "straight up and straight down at an even speed")
                .choice_doc("square", "1 for the first half of each wave, -1 for the second, jumping between")
                .choice_doc("saw", "rising evenly from -1 to 1, then jumping back")
                .choice_doc("pulse", "1 for the first part of each wave, as long as `width` says, then -1"),
        )
        .param(
            ParamSpec::float("width", 0.1)
                .clamp(0.0, 1.0)
                .range(0.0, 1.0)
                .doc(
                    "Share of each wave that the pulse is up: 0.5 is a square wave, 0 never up, 1 always. \
                     A pulse shorter than a frame shows for one frame",
                )
                .applies_when("shape", &["pulse"]),
        )
        .param(
            ParamSpec::float("amplitude", 1.0)
                .range(0.0, 2.0)
                .doc("Half the swing: the value goes from offset - amplitude to offset + amplitude"),
        )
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
             the wave follows the show clock, and lfos of one rate swing together",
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
    /// How far the wave ran up to the last cook, in waves; 0 when it was put somewhere.
    step: f64,
}

impl Lfo {
    /// The wave's position at `now`, in waves.
    fn advance(&mut self, now: Tick, rate: f64, hold: bool, reset: bool) -> f64 {
        let last = self.last.filter(|(at, _)| now.0 >= at.0);
        if last.is_none() {
            // The first cook, or a seek back.
            self.own = None;
            self.step = 0.0;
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
        if reset || (clocked && gap > MAX_CYCLES_STEP) {
            self.step = 0.0;
        } else if gap > 0.0 && !hold {
            self.step = last.map_or(0.0, |(_, p)| position - p);
        }
        self.last = Some((now, position));
        position
    }
}

/// Whether a pulse that fills the first `width` of each wave is up at `x` (0 to 1), after a step
/// of `step` waves to there. One that the step passed over whole is up now, so none is lost
/// between two frames.
fn pulse(x: f64, step: f64, width: f64) -> bool {
    if width <= 0.0 {
        return false;
    }
    let x = if x > 1.0 - WAVE_SLACK { 0.0 } else { x };
    let before = x - step;
    x < width || (step > 0.0 && before < -WAVE_SLACK) || (step < 0.0 && before >= 1.0 + width)
}

impl Operator for Lfo {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let cycles = self.advance(cx.time().tick, cx.float("rate")?, cx.bool("hold")?, cx.bool("reset")?);
        let x = (cycles + cx.float("phase")?).rem_euclid(1.0);
        let up = |on: bool| if on { 1.0 } else { -1.0 };
        let wave = match cx.text("shape")? {
            "triangle" => 1.0 - 4.0 * (x - 0.5).abs(),
            "square" => up(x < 0.5),
            "saw" => 2.0 * x - 1.0,
            "pulse" => up(pulse(x, self.step, cx.float("width")?)),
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

    #[test]
    fn no_pulse_is_lost_between_two_frames() {
        for rate in [1.0, 0.7, 7.3, 29.0, -1.0, -7.3] {
            for width in [1e-6, 0.01, 0.3] {
                let mut lfo = Lfo::default();
                let (mut rises, mut was) = (0, true);
                for f in 0..=600 {
                    let x = lfo.advance(tick(f), rate, false, false).rem_euclid(1.0);
                    let on = pulse(x, lfo.step, width);
                    rises += i32::from(on && !was);
                    was = on;
                }
                let want = rate.abs() * 10.0;
                assert!(
                    (f64::from(rises) - want).abs() <= 1.0,
                    "{rate} Hz, width {width}: {rises} of {want}"
                );
            }
        }
        assert!(!pulse(0.0, 0.1, 0.0) && !pulse(0.05, 0.1, 0.0), "width 0 is never up");
        assert!(pulse(0.999, 0.01, 1.0));
        assert!(!pulse(0.5, 0.01, 0.5) && pulse(0.499, 0.01, 0.5));
    }
}
