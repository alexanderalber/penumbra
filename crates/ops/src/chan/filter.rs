//! `chan.filter`: smooths channels over time, with a choice of filter types.
//!
//! Every type steps by the time since the last cook for channels with one sample per frame (so
//! skipped frames and an idle editor still give the right curve) and by the sample period for
//! channels with many samples. A channel's first sample passes unchanged; switching the type
//! carries on from the last output instead of jumping.
//!
//! The linear types of higher order (`critical`, `bessel`, `butterworth`) run their continuous
//! prototype in controllable canonical form, discretised exactly for each step (zero-order hold,
//! by the matrix exponential), so they stay exact and stable for any step length. Each prototype
//! is scaled in time so that its step response reaches 63 % after `rise`, as a first-order lag
//! does after its time constant: switching the type keeps the felt speed.
//!
//! `spring` is a weight on a damped spring, stepped by the closed solution of its equation for a
//! target that rests during the step. It keeps its speed in units per second, so its rate can
//! change in mid-swing without a kink.
//!
//! `box`, `median`, `max` and `min` weigh each sample by the time it held inside the window.

use std::collections::{BTreeMap, VecDeque};

use penumbra_core::{Channel, Chans, Curve, Error, Name, ParamSpec, Tick, Unit, Value};
use penumbra_graph::{
    CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDef, NodeDesc, NodeTypes, Operator,
};

use super::out;

/// The kind of the filter node.
pub const FILTER: &str = "chan.filter";

/// Highest order of the linear types.
const MAX_ORDER: usize = 4;
/// Most history entries `gaussian` weighs for each output sample; a longer window is shortened.
const GAUSSIAN_MAX: usize = 4096;
/// Most history entries `box` keeps per channel; a longer window is shortened.
const BOX_MAX: usize = 1 << 18;
/// Most history entries `median` sorts per channel: a minute at 60 values per second.
const MEDIAN_MAX: usize = 4096;
/// Most history entries `max` and `min` keep per channel. Only a signal that falls (or rises)
/// all through the window needs one per sample.
const EXTREME_MAX: usize = 1 << 18;
/// Most history entries all channels of a `median`, `max` or `min` keep together.
const HISTORY_MAX: usize = 1 << 22;
/// Corner frequency of the speed estimate in `one_euro`, as in the paper by Casiez et al. (2012).
const EURO_SPEED_CUTOFF_HZ: f64 = 1.0;
/// A step longer than this many prototype time units lands on the steady state: the response
/// left over is below 1e-20.
const SETTLED: f64 = 50.0;

/// Registers `chan.filter`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(
        FnNodeType::new(
            NodeDesc::new(
                FILTER,
                "Smooths sudden changes in channel values. Average noisy sensor readings, limit how fast a \
                 value can change or use the adaptive filter for tracking.",
            )
            .stateful()
            .param(
                ParamSpec::choice(
                    "type",
                    &[
                        "first_order",
                        "critical",
                        "bessel",
                        "butterworth",
                        "gaussian",
                        "box",
                        "slew",
                        "one_euro",
                        "spring",
                        "median",
                        "max",
                        "min",
                    ],
                )
                .doc("How it smooths")
                .choice_doc(
                    "first_order",
                    "a lag with its own times up and down: 63 % of a step after `rise` or `fall`",
                )
                .choice_doc(
                    "critical",
                    "starts and stops softer than first_order and never overshoots; a higher `order` is softer",
                )
                .choice_doc("bessel", "keeps the shape of a movement best and overshoots by less than 1 %")
                .choice_doc(
                    "butterworth",
                    "removes fast wiggle most cleanly and overshoots a step: 4 % at order 2, 11 % at order 4",
                )
                .choice_doc(
                    "gaussian",
                    "average over the last `window` seconds, the newest values count most; lags about a \
                     quarter of `window`",
                )
                .choice_doc(
                    "box",
                    "plain average over the last `window` seconds; lags half of `window`, and a wobble \
                     that repeats every `window` seconds vanishes",
                )
                .choice_doc("slew", "moves at most `up` per second upwards and `down` per second downwards")
                .choice_doc(
                    "one_euro",
                    "smooths strongly while the input rests and follows fast moves with little lag: for \
                     tracked positions. `rise` sets the smoothing at rest, `beta` how fast it follows",
                )
                .choice_doc(
                    "spring",
                    "hangs on the input by a spring and swings past it before it rests, like a hand that \
                     stops. `rate` sets how fast it swings, `damping` how soon it rests",
                )
                .choice_doc(
                    "median",
                    "the middle value of the last `window` seconds: a single wrong reading leaves no trace, \
                     and a jump stays a jump, half of `window` late",
                )
                .choice_doc(
                    "max",
                    "the largest value of the last `window` seconds. Divide a level by it to even out loud \
                     and quiet music",
                )
                .choice_doc("min", "the smallest value of the last `window` seconds"),
            )
            .param(
                ParamSpec::int("order", 2)
                    .clamp(2.0, MAX_ORDER as f64)
                    .range(2.0, MAX_ORDER as f64)
                    .doc("Steepness of critical, bessel and butterworth: a higher order lets less wiggle through and starts slower"),
            )
            .param(
                ParamSpec::float("rise", 0.2)
                    .clamp(0.0, 3600.0)
                    .range(0.0, 5.0)
                    .curve(Curve::Power(2.0))
                    .unit(Unit::Seconds)
                    .doc(
                        "Time to cover 63 % of a step up (first_order) or of any step (critical, bessel, \
                         butterworth); 0 follows at once. For one_euro the smoothing at rest",
                    ),
            )
            .param(
                ParamSpec::float("fall", 0.2)
                    .clamp(0.0, 3600.0)
                    .range(0.0, 5.0)
                    .curve(Curve::Power(2.0))
                    .unit(Unit::Seconds)
                    .doc("Time to cover 63 % of a step down"),
            )
            .param(
                ParamSpec::float("window", 0.5)
                    .clamp(0.0, 60.0)
                    .range(0.0, 5.0)
                    .curve(Curve::Power(2.0))
                    .unit(Unit::Seconds)
                    .doc(
                        "How far back gaussian, box, median, max and min look; 0 follows at once. median \
                         drops a wrong reading that lasts less than half of it. On a sound it sorts \
                         thousands of values for each sample, which takes much time",
                    ),
            )
            .param(
                ParamSpec::float("up", 1.0)
                    .clamp(0.0, 1e9)
                    .range(0.0, 10.0)
                    .curve(Curve::Power(2.0))
                    .special(0.0, "no limit")
                    .doc("Fastest rise, in units per second"),
            )
            .param(
                ParamSpec::float("down", 1.0)
                    .clamp(0.0, 1e9)
                    .range(0.0, 10.0)
                    .curve(Curve::Power(2.0))
                    .special(0.0, "no limit")
                    .doc("Fastest fall, in units per second"),
            )
            .param(
                ParamSpec::float("beta", 1.0)
                    .clamp(0.0, 1e6)
                    .range(0.0, 10.0)
                    .curve(Curve::Power(2.0))
                    .doc(
                        "How much a fast move loosens the smoothing: 0 smooths like first_order, higher \
                         follows fast moves more closely. Depends on the units of the input",
                    ),
            )
            .param(
                ParamSpec::float("rate", 2.0)
                    .clamp(0.01, 1000.0)
                    .range(0.1, 20.0)
                    .curve(Curve::Log)
                    .unit(Unit::Hertz)
                    .doc("Swings per second of the spring without damping. Higher follows the input faster"),
            )
            .param(
                ParamSpec::float("damping", 0.5)
                    .clamp(0.0, 100.0)
                    .range(0.0, 2.0)
                    .doc(
                        "How much the spring brakes. At 1 it arrives without swinging past the input. At 0.5 \
                         it shoots past a jump by 16 %, at 0.2 by 53 %, at 0 it swings for ever. Above 1 it \
                         creeps",
                    ),
            )
            .input("in", DataKind::Chan)
            .output("out", DataKind::Chan)
            .time_dependent(),
            || Box::new(Filter::default()) as Box<dyn Operator>,
        )
        .inactive(inactive),
    )
}

/// Why param `name` does not count with the filter type of `node`.
fn inactive(node: &NodeDef, desc: &NodeDesc, name: &str) -> Option<&'static str> {
    let kind = node.param(desc, "type").and_then(Value::as_str).unwrap_or("first_order");
    let linear = matches!(kind, "critical" | "bessel" | "butterworth");
    let window = matches!(kind, "gaussian" | "box" | "median" | "max" | "min");
    match name {
        "order" if !linear => Some("Only critical, bessel and butterworth have an order"),
        "rise" if kind == "spring" => Some("The speed of a spring is its `rate`"),
        "rise" if window || kind == "slew" => Some("This type has no time constant; see `window` or `up`"),
        "fall" if kind != "first_order" => {
            Some("Only first_order has its own time down; the others treat both ways alike")
        }
        "window" if !window => Some("Only gaussian, box, median, max and min look back over a window"),
        "up" | "down" if kind != "slew" => Some("Only slew limits the speed"),
        "beta" if kind != "one_euro" => Some("Only one_euro adapts to the speed"),
        "rate" | "damping" if kind != "spring" => Some("Only spring swings"),
        _ => None,
    }
}

/// The filter's type with what it needs per cook.
enum Mode {
    FirstOrder {
        rise: f64,
        fall: f64,
    },
    /// A linear prototype (`key`: type and order) with its step discretised for this cook;
    /// `step` is `None` when `rise` is 0 (follows at once).
    Linear {
        key: (&'static str, usize),
        a0: f64,
        step: Option<Step>,
    },
    Gaussian {
        window: f64,
    },
    Box {
        window: f64,
    },
    Slew {
        up: f64,
        down: f64,
    },
    OneEuro {
        rise: f64,
        beta: f64,
    },
    Spring(Swing),
    /// `max` is the most history entries for a channel.
    /// The window keeps at least `least` of them.
    Median {
        window: f64,
        least: usize,
        max: usize,
    },
    Extreme {
        largest: bool,
        window: f64,
        max: usize,
    },
}

/// One exactly discretised step of a linear prototype: `x' = phi x + gamma u`, `y = a0 x[0]`.
#[derive(Clone, Copy)]
struct Step {
    phi: [[f64; MAX_ORDER]; MAX_ORDER],
    gamma: [f64; MAX_ORDER],
    a0: f64,
}

/// A channel's filter state: its last output and what the type keeps besides.
struct State {
    y: f64,
    inner: Inner,
}

enum Inner {
    /// first_order and slew need only the last output.
    None,
    /// The prototype's state, for the prototype (type and order) it was made with.
    Linear {
        key: (&'static str, usize),
        x: [f64; MAX_ORDER],
    },
    Window(Window),
    /// one_euro's smoothed speed.
    Euro {
        dx: f64,
    },
    /// The spring's speed, in units per second.
    Spring {
        v: f64,
    },
    Median {
        window: Window,
        /// The window's entries by value (then by time, which tells equal values apart).
        sorted: Vec<Entry>,
    },
    Extreme(Extreme),
}

/// The recent samples of a channel: each holds its value for `w` seconds up to its time `t`.
#[derive(Default)]
struct Window {
    t: f64,
    entries: VecDeque<Entry>,
    /// Running sums over `entries` for box: value times weight, and weight.
    sum_xw: f64,
    sum_w: f64,
    /// Pushes since the sums were last recomputed, against creeping rounding error.
    pushes: u32,
}

#[derive(Clone, Copy)]
struct Entry {
    t: f64,
    x: f64,
    w: f64,
}

#[derive(Default)]
struct Filter {
    state: BTreeMap<Name, State>,
    last: Option<Tick>,
}

impl Operator for Filter {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let now = cx.time().tick;
        let Some(input) = cx.input_as::<Chans>(0) else {
            self.state.clear();
            self.last = None;
            return out(Chans::empty(cx.rate().as_f64())?);
        };
        // Going back in time (a seek) starts over, like a new node.
        let dt = match self.last {
            Some(last) if now.0 >= last.0 => Tick(now.0 - last.0).seconds(),
            _ => {
                self.state.clear();
                0.0
            }
        };
        self.last = Some(now);
        let step = if input.len() > 1 { 1.0 / input.rate() } else { dt };
        let mode = mode(cx, step, input.len(), input.channels().len())?;
        let mut shortened = None;
        let mut state = BTreeMap::new();
        let mut channels = Vec::with_capacity(input.channels().len());
        for ch in input.channels() {
            let mut s = self.state.remove(&ch.name);
            let mut samples = Vec::with_capacity(ch.samples.len());
            for &x in &ch.samples {
                let next = match s.take() {
                    None => State::fresh(x, &mode),
                    Some(prev) => prev.advance(x, step, &mode, &mut shortened),
                };
                // Values near the end of the number range can overflow inside a filter, which
                // would never recover from it: start over from the input.
                let next = if next.y.is_finite() { next } else { State::fresh(x, &mode) };
                samples.push(next.y);
                s = Some(next);
            }
            if let Some(s) = s {
                state.insert(ch.name.clone(), s);
            }
            channels.push(Channel { name: ch.name.clone(), samples });
        }
        self.state = state;
        if let Some(seconds) = shortened {
            cx.warn(format!(
                "`window` is too long for this many samples per second; it looks back over the last {seconds:.3} s"
            ));
        }
        out(Chans::new(input.rate(), channels)?.shaped_like(input))
    }
}

/// The mode for this cook from the params, with the linear step for `step` seconds, for an input
/// with `channels` channels of `samples` samples.
fn mode(cx: &CookContext<'_>, step: f64, samples: usize, channels: usize) -> Result<Mode, CookError> {
    let rise = cx.float("rise")?;
    let share = HISTORY_MAX / channels.max(1);
    Ok(match cx.text("type")? {
        kind @ ("critical" | "bessel" | "butterworth") => {
            let kind = match kind {
                "bessel" => "bessel",
                "butterworth" => "butterworth",
                _ => "critical",
            };
            let order = usize::try_from(cx.int("order")?).unwrap_or(2).clamp(2, MAX_ORDER);
            let proto = prototype(kind, order);
            let step = (rise > 0.0).then(|| discretise(&proto, step * proto.t63 / rise));
            Mode::Linear { key: (kind, order), a0: proto.a[0], step }
        }
        "gaussian" => Mode::Gaussian { window: cx.float("window")? },
        "box" => Mode::Box { window: cx.float("window")? },
        "slew" => Mode::Slew { up: cx.float("up")?, down: cx.float("down")? },
        "one_euro" => Mode::OneEuro { rise, beta: cx.float("beta")? },
        "spring" => Mode::Spring(Swing::over(step, cx.float("rate")?, cx.float("damping")?)),
        "median" => {
            // Frames that come late count as the show's frames do.
            let sample = if samples > 1 { step } else { 1.0 / cx.rate().as_f64() };
            Mode::median(cx.float("window")?, sample, share.min(MEDIAN_MAX))
        }
        kind @ ("max" | "min") => {
            Mode::Extreme { largest: kind == "max", window: cx.float("window")?, max: share.min(EXTREME_MAX) }
        }
        _ => Mode::FirstOrder { rise, fall: cx.float("fall")? },
    })
}

impl Mode {
    /// A median over `window` seconds of samples that are `sample` seconds apart when they come in
    /// time. One that holds three or more always keeps three, so a single one never decides.
    fn median(window: f64, sample: f64, max: usize) -> Mode {
        let least = if window >= 3.0 * sample * (1.0 - 1e-6) { 3 } else { 1 };
        Mode::Median { window, least, max }
    }
}

impl State {
    /// The state of a channel whose first sample is `x`.
    fn fresh(x: f64, mode: &Mode) -> State {
        State { y: x, inner: Inner::None }.adopted(mode)
    }

    /// This state with what `mode` keeps, started from the last output where it does not keep
    /// that yet (a new channel, a type or order switched): as if the input had rested there.
    fn adopted(self, mode: &Mode) -> State {
        let y = self.y;
        let inner = match (mode, self.inner) {
            (Mode::Linear { key, .. }, Inner::Linear { key: k, x }) if k == *key => {
                Inner::Linear { key: k, x }
            }
            (Mode::Linear { key, a0, .. }, _) => Inner::Linear { key: *key, x: steady(*a0, y) },
            (Mode::Gaussian { .. } | Mode::Box { .. }, Inner::Window(w)) => Inner::Window(w),
            (Mode::Gaussian { window } | Mode::Box { window }, _) => {
                Inner::Window(Window::resting(y, *window))
            }
            (Mode::OneEuro { .. }, Inner::Euro { dx }) => Inner::Euro { dx },
            (Mode::OneEuro { .. }, _) => Inner::Euro { dx: 0.0 },
            (Mode::Spring(_), Inner::Spring { v }) => Inner::Spring { v },
            (Mode::Spring(_), _) => Inner::Spring { v: 0.0 },
            (Mode::Median { .. }, Inner::Median { window, sorted }) => Inner::Median { window, sorted },
            (Mode::Median { window, .. }, _) => {
                let window = Window::resting(y, *window);
                Inner::Median { sorted: window.entries.iter().copied().collect(), window }
            }
            (Mode::Extreme { largest, .. }, Inner::Extreme(e)) if e.largest == *largest => Inner::Extreme(e),
            (Mode::Extreme { largest, .. }, _) => Inner::Extreme(Extreme::resting(y, *largest)),
            (Mode::FirstOrder { .. } | Mode::Slew { .. }, _) => Inner::None,
        };
        State { y, inner }
    }

    /// The state after sample `x`, `step` seconds after the last one.
    fn advance(self, x: f64, step: f64, mode: &Mode, shortened: &mut Option<f64>) -> State {
        let State { y, inner } = self.adopted(mode);
        if step <= 0.0 {
            // Cooked twice at the same time: nothing has passed.
            return State { y, inner };
        }
        match (mode, inner) {
            (Mode::FirstOrder { rise, fall }, inner) => {
                let tau = if x > y { *rise } else { *fall };
                let y = if tau <= 0.0 { x } else { y + (x - y) * (1.0 - (-step / tau).exp()) };
                State { y, inner }
            }
            (Mode::Linear { key, a0, step: None }, _) => {
                State { y: x, inner: Inner::Linear { key: *key, x: steady(*a0, x) } }
            }
            (Mode::Linear { key, step: Some(d), .. }, Inner::Linear { x: s, .. }) => {
                let mut next = [0.0; MAX_ORDER];
                for ((n, row), g) in next.iter_mut().zip(&d.phi).zip(&d.gamma) {
                    *n = row.iter().zip(&s).map(|(p, v)| p * v).sum::<f64>() + g * x;
                }
                State {
                    y: d.a0 * next.first().copied().unwrap_or(0.0),
                    inner: Inner::Linear { key: *key, x: next },
                }
            }
            (Mode::Gaussian { window }, Inner::Window(mut w)) => {
                let y = w.push(x, step, *window, [1, GAUSSIAN_MAX], shortened, |_| {});
                let y = y.unwrap_or_else(|| w.gaussian(*window));
                State { y, inner: Inner::Window(w) }
            }
            (Mode::Box { window }, Inner::Window(mut w)) => {
                let y = w.push(x, step, *window, [1, BOX_MAX], shortened, |_| {});
                let y = y.unwrap_or_else(|| w.average(*window));
                State { y, inner: Inner::Window(w) }
            }
            (Mode::Slew { up, down }, inner) => {
                let rise = if *up > 0.0 { up * step } else { f64::INFINITY };
                let fall = if *down > 0.0 { down * step } else { f64::INFINITY };
                State { y: y + (x - y).clamp(-fall, rise), inner }
            }
            (Mode::OneEuro { rise, beta }, Inner::Euro { dx }) => {
                if *rise <= 0.0 {
                    return State { y: x, inner: Inner::Euro { dx: 0.0 } };
                }
                let speed = (x - y) / step;
                let dx = dx + (speed - dx) * smoothing(EURO_SPEED_CUTOFF_HZ, step);
                let cutoff = 1.0 / (std::f64::consts::TAU * rise) + beta * dx.abs();
                State { y: y + (x - y) * smoothing(cutoff, step), inner: Inner::Euro { dx } }
            }
            (Mode::Spring(swing), Inner::Spring { v }) => {
                let (y, v) = swing.step(x, y, v);
                let v = if v.is_finite() { v } else { 0.0 };
                State { y, inner: Inner::Spring { v } }
            }
            (Mode::Median { window, least, max }, Inner::Median { window: mut w, mut sorted }) => {
                let y = w.push(x, step, *window, [*least, *max], shortened, |gone| {
                    if let Ok(i) = sorted.binary_search_by(|e| e.by_value(&gone)) {
                        sorted.remove(i);
                    }
                });
                let y = match y {
                    Some(x) => {
                        sorted.clear();
                        x
                    }
                    None => {
                        if let Some(new) = w.entries.back()
                            && let Err(i) = sorted.binary_search_by(|e| e.by_value(new))
                        {
                            sorted.insert(i, *new);
                        }
                        w.median(&sorted, *window, *least)
                    }
                };
                State { y, inner: Inner::Median { window: w, sorted } }
            }
            (Mode::Extreme { window, max, .. }, Inner::Extreme(mut e)) => {
                let y = e.push(x, step, *window, *max, shortened);
                State { y, inner: Inner::Extreme(e) }
            }
            // `adopted` made the inner state fit the mode.
            (_, inner) => State { y, inner },
        }
    }
}

/// How far a one-pole low pass with corner frequency `hz` moves towards its input in `step`.
fn smoothing(hz: f64, step: f64) -> f64 {
    1.0 - (-std::f64::consts::TAU * hz * step).exp()
}

/// The prototype state at rest with output `y`: only the first state is not 0.
fn steady(a0: f64, y: f64) -> [f64; MAX_ORDER] {
    [if a0 != 0.0 { y / a0 } else { 0.0 }, 0.0, 0.0, 0.0]
}

impl Window {
    /// A window that has held `y` for all of `window`.
    fn resting(y: f64, window: f64) -> Window {
        let mut w = Window::default();
        if window > 0.0 {
            w.entries.push_back(Entry { t: 0.0, x: y, w: window });
            w.sum_xw = y * window;
            w.sum_w = window;
        }
        w
    }

    /// Adds sample `x`, held for `step`, and drops what fell out of `window`; keeps at least `least`
    /// and at most `max` entries and notes in `shortened` the window that leaves. Each entry dropped goes to `gone`.
    /// Returns `x` itself, with no entry left, when the window is 0.
    fn push(
        &mut self,
        x: f64,
        step: f64,
        window: f64,
        [least, max]: [usize; 2],
        shortened: &mut Option<f64>,
        mut gone: impl FnMut(Entry),
    ) -> Option<f64> {
        self.t += step;
        if window <= 0.0 {
            self.entries.clear();
            self.sum_xw = 0.0;
            self.sum_w = 0.0;
            return Some(x);
        }
        // A window that came in from a type switch or a fresh start sits at time 0.
        self.entries.push_back(Entry { t: self.t, x, w: step });
        self.sum_xw += x * step;
        self.sum_w += step;
        let start = self.t - window;
        while let Some(front) = self.entries.front().copied() {
            if self.entries.len() <= if front.t > start { max } else { least } {
                break;
            }
            if front.t > start {
                *shortened = Some(self.t - front.t);
            }
            self.entries.pop_front();
            self.sum_xw -= front.x * front.w;
            self.sum_w -= front.w;
            gone(front);
        }
        self.pushes += 1;
        if self.pushes >= 4096 {
            self.pushes = 0;
            self.sum_xw = self.entries.iter().map(|e| e.x * e.w).sum();
            self.sum_w = self.entries.iter().map(|e| e.w).sum();
        }
        None
    }

    /// The middle value of the last `window` seconds: half of the time lies below it, half above.
    /// `sorted` holds the window's entries by value.
    ///
    /// Of `least` samples or more none decides alone: when one fills half of the window or more,
    /// because its frame came late, each counts the same, whatever time it held.
    fn median(&self, sorted: &[Entry], window: f64, least: usize) -> f64 {
        let start = self.t - window;
        let front = self.entries.front();
        // The oldest entry may reach back past the window's start: count only its part inside.
        let inside = |e: &Entry| match front {
            Some(f) if f.t == e.t => e.w.min(e.t - start).max(0.0),
            // One kept for `least` may end before the window, and the next begin before it.
            _ if e.t - e.w < start - 1e-6 * e.w => e.w.min(e.t - start).max(0.0),
            _ => e.w,
        };
        let half = sorted.iter().map(inside).sum::<f64>() / 2.0;
        // The entry at time 0 stands for all the samples before the first.
        let alone = |e: &Entry| e.t > 0.0 && inside(e) >= half * (1.0 - 1e-6);
        let alike = least > 1 && sorted.len() >= least && sorted.iter().any(alone);
        let held = |e: &Entry| if alike { 1.0 } else { inside(e) };
        let half = if alike { sorted.len() as f64 / 2.0 } else { half };
        let slack = half * 1e-9;
        let mut below = 0.0;
        let mut lower = None;
        for e in sorted {
            below += held(e);
            if lower.is_none() && below >= half - slack {
                lower = Some(e.x);
            }
            if below > half + slack {
                // An even split has two middle values: the point between them.
                return lower.map_or(e.x, |l| l / 2.0 + e.x / 2.0);
            }
        }
        lower.or(self.entries.back().map(|e| e.x)).unwrap_or(0.0)
    }

    /// The time-weighted average over the last `window` seconds.
    fn average(&self, window: f64) -> f64 {
        let start = self.t - window;
        // The oldest entry may reach back past the window's start: count only its part inside.
        let (mut xw, mut w) = (self.sum_xw, self.sum_w);
        if let Some(front) = self.entries.front() {
            let outside = (front.w - (front.t - start)).clamp(0.0, front.w);
            xw -= front.x * outside;
            w -= outside;
        }
        let last = self.entries.back().map_or(0.0, |e| e.x);
        if w > 1e-12 { xw / w } else { last }
    }

    /// The average over the last `window` seconds, weighted by a half Gaussian (sigma a third of
    /// the window) on each entry's age.
    fn gaussian(&self, window: f64) -> f64 {
        let start = self.t - window;
        let sigma = window / 3.0;
        let (mut xw, mut w) = (0.0, 0.0);
        for e in &self.entries {
            let held = e.w.min(e.t - start).max(0.0);
            if held <= 0.0 {
                continue;
            }
            let age = self.t - (e.t - held / 2.0);
            let g = held * (-(age * age) / (2.0 * sigma * sigma)).exp();
            xw += e.x * g;
            w += g;
        }
        let last = self.entries.back().map_or(0.0, |e| e.x);
        if w > 1e-300 { xw / w } else { last }
    }
}

impl Entry {
    /// The order by value, then by time.
    fn by_value(&self, other: &Entry) -> std::cmp::Ordering {
        self.x.total_cmp(&other.x).then(self.t.total_cmp(&other.t))
    }
}

/// The largest (or smallest) value of a window, in constant time per sample on average: only the
/// samples that can still become the largest are kept, so the oldest kept one always is it.
struct Extreme {
    largest: bool,
    t: f64,
    /// Values with the time they last held, oldest first; each beats all after it.
    entries: VecDeque<(f64, f64)>,
}

impl Extreme {
    /// A window that has held `y` until now.
    fn resting(y: f64, largest: bool) -> Extreme {
        Extreme { largest, t: 0.0, entries: VecDeque::from([(0.0, y)]) }
    }

    /// Adds sample `x`, held for `step`, and gives the largest (smallest) value of the last
    /// `window` seconds. Keeps at most `max` entries and notes in `shortened` the window that
    /// leaves.
    fn push(&mut self, x: f64, step: f64, window: f64, max: usize, shortened: &mut Option<f64>) -> f64 {
        self.t += step;
        while self.entries.back().is_some_and(|&(_, v)| if self.largest { v <= x } else { v >= x }) {
            self.entries.pop_back();
        }
        self.entries.push_back((self.t, x));
        let start = self.t - window;
        // A value that ends at the window's start is out; the slack keeps rounding from holding
        // it for a sample more.
        while let Some(&(t, _)) = self.entries.front()
            && self.entries.len() > 1
        {
            let inside = t > start + step * 1e-6;
            if inside && self.entries.len() <= max {
                break;
            }
            if inside {
                *shortened = Some(self.t - t);
            }
            self.entries.pop_front();
        }
        self.entries.front().map_or(x, |&(_, v)| v)
    }
}

/// One step of a damped spring that pulls towards a target at rest: the closed solution of
/// `y'' = w^2 (target - y) - 2 damping w y'`, as factors on the distance to the target and the
/// speed.
#[derive(Clone, Copy)]
struct Swing {
    /// The distance left of a distance, and of a speed.
    keep: f64,
    drift: f64,
    /// The speed that comes of a distance, and is left of a speed.
    pull: f64,
    coast: f64,
}

impl Swing {
    /// The step over `dt` seconds of a spring that swings `rate` times per second when undamped.
    fn over(dt: f64, rate: f64, damping: f64) -> Swing {
        let w = std::f64::consts::TAU * rate;
        let (z, h) = (damping, w * dt);
        // e^(-z h) cos(k h) and e^(-z h) sin(k h) / k with k = sqrt(1 - z^2), or their hyperbolic
        // forms past z = 1.
        let k = (1.0 - z * z).abs().sqrt();
        let (cos, sin) = if z < 1.0 {
            let fade = (-z * h).exp();
            (fade * (k * h).cos(), fade * if k * h > 0.0 { (k * h).sin() / k } else { h })
        } else if k * h < 1e-3 {
            // Close to z = 1 both exponentials below agree and their difference loses its digits.
            let fade = (-z * h).exp();
            let q = (k * h) * (k * h);
            (fade * (1.0 + q / 2.0), fade * h * (1.0 + q / 6.0))
        } else {
            let (slow, fast) = ((-h / (z + k)).exp(), (-h * (z + k)).exp());
            ((slow + fast) / 2.0, (slow - fast) / (2.0 * k))
        };
        Swing { keep: cos + z * sin, drift: sin / w, pull: -w * sin, coast: cos - z * sin }
    }

    /// Place and speed after the step from `y` at speed `v`, pulled to `target`.
    fn step(&self, target: f64, y: f64, v: f64) -> (f64, f64) {
        let d = y - target;
        (target + self.keep * d + self.drift * v, self.pull * d + self.coast * v)
    }
}

/// A continuous linear prototype with unit gain at rest, as the monic denominator
/// `s^n + a[n-1] s^(n-1) + ... + a[0]` over the numerator `a[0]`, and the time its step response
/// takes to reach 63 %.
struct Prototype {
    order: usize,
    a: [f64; MAX_ORDER],
    t63: f64,
}

/// The prototype of `kind` at `order` (2 to 4). Bessel is normalised to unit group delay at rest,
/// Butterworth and critical (equal poles) to a corner at 1 rad/s; the `t63` values come from the
/// test that checks them against the step response.
fn prototype(kind: &str, order: usize) -> Prototype {
    let (a, t63) = match (kind, order) {
        ("bessel", 3) => ([15.0, 15.0, 6.0, 0.0], 1.134_415_453_501),
        ("bessel", 4) => ([105.0, 105.0, 45.0, 10.0], 1.125_672_175_339),
        ("bessel", _) => ([3.0, 3.0, 0.0, 0.0], 1.127_077_348_737),
        ("butterworth", 3) => ([1.0, 2.0, 2.0, 0.0], 2.469_343_206_031),
        ("butterworth", 4) => {
            ([1.0, 2.613_125_929_752_753, 3.414_213_562_373_095, 2.613_125_929_752_753], 3.168_511_622_233)
        }
        ("butterworth", _) => ([1.0, std::f64::consts::SQRT_2, 0.0, 0.0], 1.753_124_803_485),
        (_, 3) => ([1.0, 3.0, 3.0, 0.0], 3.258_252_468_867),
        (_, 4) => ([1.0, 4.0, 6.0, 4.0], 4.351_992_687_802),
        _ => ([1.0, 2.0, 1.0, 0.0], 2.146_193_220_621),
    };
    Prototype { order: order.clamp(2, MAX_ORDER), a, t63 }
}

/// Size of the augmented matrix: the states and the held input.
const AUG: usize = MAX_ORDER + 1;
type Matrix = [[f64; AUG]; AUG];

/// The prototype's step over `h` time units with the input held (zero-order hold): the
/// exponential of `[[A, b], [0, 0]] h`.
fn discretise(p: &Prototype, h: f64) -> Step {
    let a0 = p.a[0];
    let mut d = Step { phi: [[0.0; MAX_ORDER]; MAX_ORDER], gamma: [0.0; MAX_ORDER], a0 };
    if !h.is_finite() || h >= SETTLED {
        // Settled within the step: the state at rest for the held input.
        d.gamma = steady(a0, 1.0);
        return d;
    }
    let mut m: Matrix = [[0.0; AUG]; AUG];
    // Controllable canonical form: x[i]' = x[i+1], the last state takes the input.
    for (i, row) in m.iter_mut().enumerate().take(p.order) {
        if i + 1 < p.order {
            if let Some(v) = row.get_mut(i + 1) {
                *v = h;
            }
        } else {
            for (v, a) in row.iter_mut().zip(&p.a).take(p.order) {
                *v = -a * h;
            }
            if let Some(v) = row.last_mut() {
                *v = h;
            }
        }
    }
    let e = expm(&m);
    for ((phi, gamma), row) in d.phi.iter_mut().zip(d.gamma.iter_mut()).zip(&e) {
        for (p, v) in phi.iter_mut().zip(row) {
            *p = *v;
        }
        *gamma = row.last().copied().unwrap_or(0.0);
    }
    d
}

/// The matrix exponential by scaling and squaring around a Taylor series. The matrices here are
/// small and their norm modest, so 18 terms after scaling below 0.5 are accurate to rounding.
fn expm(m: &Matrix) -> Matrix {
    let norm = m.iter().map(|r| r.iter().map(|v| v.abs()).sum::<f64>()).fold(0.0, f64::max);
    let mut squarings = 0;
    let mut scale = 1.0;
    while norm * scale > 0.5 && squarings < 64 {
        scale *= 0.5;
        squarings += 1;
    }
    let x = m.map(|r| r.map(|v| v * scale));
    let mut sum = identity();
    let mut term = identity();
    for k in 1..=18 {
        term = mul(&term, &x).map(|r| r.map(|v| v / f64::from(k)));
        for (s, t) in sum.iter_mut().zip(&term) {
            for (a, b) in s.iter_mut().zip(t) {
                *a += b;
            }
        }
    }
    for _ in 0..squarings {
        sum = mul(&sum, &sum);
    }
    sum
}

fn identity() -> Matrix {
    let mut m = [[0.0; AUG]; AUG];
    for (i, row) in m.iter_mut().enumerate() {
        if let Some(v) = row.get_mut(i) {
            *v = 1.0;
        }
    }
    m
}

fn mul(a: &Matrix, b: &Matrix) -> Matrix {
    let mut c = [[0.0; AUG]; AUG];
    for (ci, ai) in c.iter_mut().zip(a) {
        for (aik, bk) in ai.iter().zip(b) {
            for (cij, bkj) in ci.iter_mut().zip(bk) {
                *cij += aik * bkj;
            }
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The prototype's step response at time `t` from rest at 0.
    fn step_response(p: &Prototype, t: f64) -> f64 {
        let d = discretise(p, t);
        d.a0 * d.gamma[0]
    }

    /// First time the step response reaches 63.2 %, by scanning and bisection.
    fn first_63(p: &Prototype) -> f64 {
        let target = 1.0 - (-1.0f64).exp();
        let mut t = 0.0;
        while step_response(p, t + 0.01) < target {
            t += 0.01;
        }
        let (mut lo, mut hi) = (t, t + 0.01);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if step_response(p, mid) < target { lo = mid } else { hi = mid }
        }
        lo
    }

    #[test]
    fn prototypes_reach_63_percent_at_their_t63() {
        for kind in ["critical", "bessel", "butterworth"] {
            for order in 2..=4 {
                let p = prototype(kind, order);
                let t = first_63(&p);
                assert!((t - p.t63).abs() < 1e-9, "{kind} {order}: t63 is {t:.12}, table says {}", p.t63);
                // Unit gain at rest.
                assert!((step_response(&p, 200.0) - 1.0).abs() < 1e-12, "{kind} {order}");
            }
        }
    }

    /// The spring after `seconds` in steps of `dt`, from rest at 0 towards 1.
    fn swing(rate: f64, damping: f64, seconds: f64, dt: f64) -> (f64, f64) {
        let s = Swing::over(dt, rate, damping);
        (0..(seconds / dt).round() as usize).fold((0.0, 0.0), |(y, v), _| s.step(1.0, y, v))
    }

    #[test]
    fn a_spring_lands_in_the_same_place_at_any_step() {
        for damping in [0.0, 0.2, 0.9999, 1.0, 1.000_000_1, 1.0001, 1.5, 40.0, 100.0] {
            let (y, v) = swing(1.5, damping, 0.5, 0.5);
            for dt in [0.25, 0.1, 1.0 / 60.0, 1.0 / 500.0] {
                let (y2, v2) = swing(1.5, damping, 0.5, dt);
                assert!((y - y2).abs() < 1e-9 && (v - v2).abs() < 1e-7, "{damping} {dt}: {y} {y2}, {v} {v2}");
            }
        }
        // Against the equation itself, in small steps.
        for damping in [0.3, 1.0, 1.7] {
            let w = std::f64::consts::TAU * 1.5;
            let (mut y, mut v, dt) = (0.0, 0.0, 1e-6);
            for _ in 0..300_000 {
                v += dt * (w * w * (1.0 - y) - 2.0 * damping * w * v);
                y += dt * v;
            }
            let (want, _) = swing(1.5, damping, 0.3, 0.3);
            assert!((y - want).abs() < 1e-4, "{damping}: {y} {want}");
        }
    }

    #[test]
    fn a_spring_overshoots_as_documented_and_never_from_1_up() {
        let peak = |damping: f64| {
            (1..4000)
                .map(|i| swing(1.0, damping, f64::from(i) * 0.002, f64::from(i) * 0.002).0)
                .fold(0.0, f64::max)
                - 1.0
        };
        assert!((peak(0.5) - 0.163).abs() < 0.001, "{}", peak(0.5));
        assert!((peak(0.2) - 0.527).abs() < 0.001, "{}", peak(0.2));
        assert!((peak(0.0) - 1.0).abs() < 0.001, "{}", peak(0.0));
        for damping in [1.0, 1.3, 2.0, 100.0] {
            assert!(peak(damping) <= 1e-12, "{damping}: {}", peak(damping));
        }
        // Steps far longer than a swing stay bounded; a damped spring has arrived.
        for damping in [0.0, 0.5, 1.0, 100.0] {
            let (y, v) = swing(1000.0, damping, 1e6, 1e6);
            assert!(y.abs() <= 2.0 + 1e-6 && v.is_finite(), "{damping}: {y} {v}");
            assert!(damping == 0.0 || (y - 1.0).abs() < 1e-9, "{damping}: {y}");
        }
    }

    /// `samples` through the type of `mode`, one every `step` seconds, and whether its history
    /// was cut.
    fn run(mode: &Mode, step: f64, samples: &[f64]) -> (Vec<f64>, Option<f64>) {
        let mut cut = None;
        let mut s: Option<State> = None;
        let out = samples
            .iter()
            .map(|&x| {
                let next = match s.take() {
                    None => State::fresh(x, mode),
                    Some(s) => s.advance(x, step, mode, &mut cut),
                };
                let y = next.y;
                s = Some(next);
                y
            })
            .collect();
        (out, cut)
    }

    /// Reproducible values from 0 to 9, many of them equal.
    fn digits(n: i64) -> Vec<f64> {
        (0..n).map(|i| f64::from(super::super::hash(i, 3) % 10)).collect()
    }

    #[test]
    fn median_largest_and_smallest_match_a_search_through_the_window() {
        let samples = digits(500);
        for len in [1_usize, 2, 3, 5, 8, 31] {
            // Samples of 10 ms, `len` of them in the window.
            let window = len as f64 * 0.01;
            let slices: Vec<Vec<f64>> = (0..samples.len())
                .map(|i| {
                    let mut w: Vec<f64> = (0..len).map(|k| samples[i.saturating_sub(k)]).collect();
                    w.sort_by(f64::total_cmp);
                    w
                })
                .collect();
            let (median, _) = run(&Mode::median(window, 0.01, MEDIAN_MAX), 0.01, &samples);
            let (max, _) = run(&Mode::Extreme { largest: true, window, max: EXTREME_MAX }, 0.01, &samples);
            let (min, _) = run(&Mode::Extreme { largest: false, window, max: EXTREME_MAX }, 0.01, &samples);
            for (i, w) in slices.iter().enumerate() {
                let want = (w[(len - 1) / 2] + w[len / 2]) / 2.0;
                assert_eq!(median[i], want, "median of {len} at {i}: {w:?}");
                assert_eq!((max[i], min[i]), (w[len - 1], w[0]), "{len} at {i}: {w:?}");
            }
        }
    }

    #[test]
    fn median_drops_a_wrong_value_on_a_late_frame() {
        let frame = 1.0 / 60.0;
        for (window, late) in [(0.05, 2.0), (0.05, 3.0), (0.05, 30.0), (0.5, 20.0), (0.5, 100.0)] {
            let mode = Mode::median(window, frame, MEDIAN_MAX);
            let mut s = State::fresh(1.0, &mode);
            for i in 0..200 {
                // Every 50 frames a wrong value that comes late, then right ones.
                let (x, step) = if i % 50 == 49 { (9.0, late * frame) } else { (1.0, frame) };
                s = s.advance(x, step, &mode, &mut None);
                assert_eq!(s.y, 1.0, "window {window}, {late} frames, at {i}");
            }
            // A real jump still comes through, and a late frame within it changes nothing.
            for i in 0..40 {
                s = s.advance(5.0, if i == 30 { late * frame } else { frame }, &mode, &mut None);
            }
            assert_eq!(s.y, 5.0);
        }
    }

    #[test]
    fn a_history_that_is_too_long_is_cut_and_says_so() {
        let falling: Vec<f64> = (0..300).map(|i| -f64::from(i)).collect();
        let (max, cut) = run(&Mode::Extreme { largest: true, window: 60.0, max: 100 }, 0.01, &falling);
        assert_eq!(max.last(), Some(&-200.0));
        assert!(cut.is_some_and(|s| (s - 1.0).abs() < 0.02), "{cut:?}");
        let (median, cut) = run(&Mode::median(60.0, 0.01, 101), 0.01, &falling);
        assert_eq!(median.last(), Some(&-249.0));
        assert!(cut.is_some());
        // The largest needs no room for what can no longer be it.
        let (_, cut) = run(&Mode::Extreme { largest: false, window: 60.0, max: 100 }, 0.01, &falling);
        assert_eq!(cut, None);
    }

    #[test]
    fn a_window_that_changes_while_it_runs_and_a_window_of_0() {
        let samples = digits(60);
        for kind in 0..3 {
            let mode = |window: f64| match kind {
                0 => Mode::median(window, 0.01, MEDIAN_MAX),
                k => Mode::Extreme { largest: k == 1, window, max: EXTREME_MAX },
            };
            let mut s = State::fresh(4.0, &mode(0.0));
            for (i, &x) in samples.iter().enumerate() {
                let window = [0.3, 0.05, 0.0, 60.0][i / 15];
                s = s.advance(x, 0.01, &mode(window), &mut None);
                assert!((0.0..=9.0).contains(&s.y));
                if window == 0.0 {
                    assert_eq!(s.y, x);
                }
                if let Inner::Median { window, sorted } = &s.inner {
                    assert_eq!(window.entries.len(), sorted.len());
                }
            }
        }
    }

    #[test]
    fn overshoot_as_documented() {
        let peak = |kind: &str, order: usize| {
            let p = prototype(kind, order);
            (1..4000).map(|i| step_response(&p, f64::from(i) * 0.01)).fold(0.0, f64::max) - 1.0
        };
        for order in 2..=4 {
            assert!(peak("critical", order) < 1e-9, "critical {order}");
            assert!(peak("bessel", order) < 0.01, "bessel {order}");
        }
        assert!((peak("butterworth", 2) - 0.043).abs() < 0.001, "{}", peak("butterworth", 2));
        assert!((peak("butterworth", 4) - 0.108).abs() < 0.001, "{}", peak("butterworth", 4));
        assert!((peak("butterworth", 3) - 0.081).abs() < 0.002, "{}", peak("butterworth", 3));
    }

    #[test]
    fn steps_compose() {
        // Ten steps of 0.1 land where one step of 1 does.
        let p = prototype("butterworth", 4);
        let (small, big) = (discretise(&p, 0.1), discretise(&p, 1.0));
        let run = |d: &Step, n: usize| {
            let mut x = [0.0; MAX_ORDER];
            for _ in 0..n {
                let mut next = [0.0; MAX_ORDER];
                for ((v, row), g) in next.iter_mut().zip(&d.phi).zip(&d.gamma) {
                    *v = row.iter().zip(&x).map(|(a, b)| a * b).sum::<f64>() + g;
                }
                x = next;
            }
            x
        };
        let (a, b) = (run(&small, 10), run(&big, 1));
        for (a, b) in a.iter().zip(&b) {
            assert!((a - b).abs() < 1e-12, "{a} {b}");
        }
    }
}
