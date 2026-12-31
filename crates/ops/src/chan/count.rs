//! `chan.count`: how often each channel has risen past a threshold.
//!
//! It cooks in every frame, shown or not. A press lasts one frame, so a count that rested while
//! nothing showed it would come back too low.
//!
//! A channel with one sample per frame counts by its changes. A channel with many samples is a
//! stretch of time that ends now, and the next frame's stretch overlaps it (a `chan.trail`): only
//! the samples since the last cook are looked at, by the channel's rate and the show clock.

use std::collections::BTreeMap;

use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, SampleAxis, Tick};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

use super::out;

/// Highest `max`.
const MAX_COUNT: f64 = 1e9;

/// Registers `chan.count`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.count",
            "Counts how often each channel rises past `threshold`: key presses, beats, people crossing a \
             line. Bind the count to `index` of a switch to go one further with each press.",
        )
        .stateful()
        .param(ParamSpec::float("threshold", 0.5).range(0.0, 1.0).doc(
            "A channel counts when it rises above this value, and again only after it has fallen back. A \
             press held down counts once",
        ))
        .param(ParamSpec::float("hysteresis", 0.0).clamp(0.0, 1e9).range(0.0, 1.0).doc(
            "How far below `threshold` the input must fall before the next rise counts. With `threshold` \
             0.5 and 0.2 here it has to go down to 0.3. Keeps a level that trembles about the threshold \
             from counting again and again",
        ))
        .param(
            ParamSpec::choice("limit", &["none", "loop", "clamp"])
                .doc("What happens at `max`")
                .choice_doc("none", "the count goes on without end")
                .choice_doc("loop", "after `max` it starts again from 0: with `max` 3 it goes 0 1 2 3 0 1")
                .choice_doc("clamp", "the count stops at `max`"),
        )
        .param(
            ParamSpec::int("max", 3)
                .clamp(0.0, MAX_COUNT)
                .range(1.0, 16.0)
                .doc(
                    "The highest count. To step through the inputs of a switch: the number of its last input",
                )
                .applies_when("limit", &["loop", "clamp"]),
        )
        .param(ParamSpec::bool("reset", false).doc("Holds the count at 0 while on"))
        .input("in", DataKind::Chan)
        .describe_input("in", "The channels to watch, one count for each")
        .output("out", DataKind::Chan)
        .describe_output(
            "out",
            "The counts now, with the input's names. It cooks in every frame, shown or not, and so does \
             what it is wired to: a press counts while its scene is not shown. A seek back starts over",
        )
        .time_dependent()
        .eager(),
        || Box::new(Count::default()) as Box<dyn Operator>,
    ))
}

/// One channel's count and whether the channel is up.
#[derive(Clone, Copy)]
struct Counter {
    count: u64,
    up: bool,
}

/// Past which value a channel goes up, and at or below which one down again.
#[derive(Clone, Copy)]
struct Marks {
    up: f64,
    down: f64,
}

impl Counter {
    /// Takes the next sample `x`.
    fn take(&mut self, x: f64, marks: Marks) {
        let up = x > if self.up { marks.down } else { marks.up };
        if up && !self.up {
            self.count = self.count.saturating_add(1);
        }
        self.up = up;
    }
}

/// `count` kept within 0 to `max` by `limit`.
fn limited(count: u64, limit: &str, max: u64) -> u64 {
    match limit {
        "loop" => count % max.saturating_add(1),
        "clamp" => count.min(max),
        _ => count,
    }
}

/// Which samples of a stretch that ends now are new. Counted from one fixed time, so the
/// fractions of samples that fall into each frame add up.
#[derive(Clone, Copy)]
struct Grid {
    from: Tick,
    rate: f64,
    taken: f64,
}

impl Grid {
    fn new_samples(&mut self, now: Tick) -> usize {
        // The little more is for a sample that falls right on the frame.
        let due = (Tick(now.0.saturating_sub(self.from.0)).seconds() * self.rate + 1e-6).floor();
        let new = due - self.taken;
        self.taken = due;
        // `as` saturates, and maps NaN to 0.
        new as usize
    }
}

#[derive(Default)]
struct Count {
    channels: BTreeMap<Name, Counter>,
    grid: Option<Grid>,
    last: Option<Tick>,
}

impl Operator for Count {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let now = cx.time().tick;
        let Some(input) = cx.input_as::<Chans>(0) else {
            *self = Self::default();
            return out(Chans::empty(cx.rate().as_f64())?);
        };
        // What is up when the counting starts (or starts over after a seek back) did not rise. A
        // channel that joins later did: an OSC address appears with its first press.
        let fresh = self.last.is_none_or(|last| now < last);
        if fresh {
            *self = Self::default();
        }
        self.last = Some(now);
        let finite = |v: f64, fallback: f64| if v.is_finite() { v } else { fallback };
        let up = finite(cx.float("threshold")?, 0.5);
        let marks = Marks { up, down: up - finite(cx.float("hysteresis")?, 0.0).max(0.0) };
        let limit = cx.text("limit")?;
        let max = u64::try_from(cx.int("max")?).unwrap_or(0);
        let reset = cx.bool("reset")?;

        let new = if input.len() > 1 && input.axis() == SampleAxis::Time {
            let rate = input.rate();
            let grid = self.grid.filter(|g| g.rate == rate);
            let mut grid = grid.unwrap_or(Grid { from: now, rate, taken: -1.0 });
            let new = grid.new_samples(now);
            self.grid = Some(grid);
            new
        } else {
            // The value now. Taking it twice counts nothing twice.
            self.grid = None;
            1
        };
        let mut channels = BTreeMap::new();
        let mut counts = Vec::with_capacity(input.channels().len());
        for ch in input.channels() {
            let mut c = self.channels.remove(&ch.name).unwrap_or(Counter { count: 0, up: false });
            for &x in ch.samples.iter().skip(ch.samples.len().saturating_sub(new)) {
                c.take(x, marks);
            }
            c.count = if reset || fresh { 0 } else { limited(c.count, limit, max) };
            counts.push(Channel { name: ch.name.clone(), samples: vec![c.count as f64] });
            channels.insert(ch.name.clone(), c);
        }
        self.channels = channels;
        out(Chans::new(cx.rate().as_f64(), counts)?)
    }
}
