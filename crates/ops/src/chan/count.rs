//! `chan.count`: how often each channel has risen past a threshold.
//!
//! It cooks in every frame, shown or not. A press lasts one frame, so a count that rested while
//! nothing showed it would come back too low.
//!
//! Of a channel with many samples it looks at the newest, as bindings do. Which of the others are
//! new since the last frame, nothing says: a stretch may overlap the one before or stand still.
//!
//! In show mode the counts outlast a crash: a show that steps through its pieces by a count goes on
//! at the piece it was at. A channel that is not there yet after the restart, such as an OSC
//! address, finds its count when it comes.

use std::collections::BTreeMap;

use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, Tick};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

use super::out;

/// Highest `max`.
const MAX_COUNT: f64 = 1e9;
/// Most bytes a place in a show has: counts of some hundred channels.
const MAX_PLACE_BYTES: usize = 1 << 16;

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
        .describe_input("in", "The channels to watch, one count for each. Of a channel with many samples it watches the newest")
        .output("out", DataKind::Chan)
        .describe_output(
            "out",
            "The counts now, with the input's names. It cooks in every frame, shown or not, and so does \
             what it is wired to: a press counts while its scene is not shown. A seek back starts over, and a \
             channel that goes away loses its count",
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

#[derive(Default)]
struct Count {
    channels: BTreeMap<Name, Counter>,
    last: Option<Tick>,
    /// Counts from before a crash restart whose channels have not come yet.
    resume: BTreeMap<Name, u64>,
}

impl Operator for Count {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let now = cx.time().tick;
        let Some(input) = cx.input_as::<Chans>(0) else {
            *self = Self { resume: std::mem::take(&mut self.resume), ..Self::default() };
            return out(Chans::empty(cx.rate().as_f64())?);
        };
        // What is up when the counting starts (or starts over after a seek back) did not rise. A
        // channel that joins later did: an OSC address appears with its first press.
        let fresh = self.last.is_none_or(|last| now < last);
        if self.last.is_some_and(|last| now < last) {
            *self = Self::default();
        }
        self.last = Some(now);
        let finite = |v: f64, fallback: f64| if v.is_finite() { v } else { fallback };
        let up = finite(cx.float("threshold")?, 0.5);
        let marks = Marks { up, down: up - finite(cx.float("hysteresis")?, 0.0).max(0.0) };
        let limit = cx.text("limit")?;
        let max = u64::try_from(cx.int("max")?).unwrap_or(0);
        let reset = cx.bool("reset")?;
        if reset {
            self.resume.clear();
        }

        let mut channels = BTreeMap::new();
        let mut counts = Vec::with_capacity(input.channels().len());
        for ch in input.channels() {
            // What is up after a restart was no press either.
            let resumed = self.resume.remove(&ch.name).map(|count| Counter { count, up: true });
            let fresh = fresh && resumed.is_none();
            let known = resumed.or(self.channels.remove(&ch.name));
            let mut c = known.unwrap_or(Counter { count: 0, up: false });
            // The value now. Taking it twice counts nothing twice.
            c.take(ch.value(), marks);
            c.count = if reset || fresh { 0 } else { limited(c.count, limit, max) };
            counts.push(Channel { name: ch.name.clone(), samples: vec![c.count as f64] });
            channels.insert(ch.name.clone(), c);
        }
        self.channels = channels;
        out(Chans::new(cx.rate().as_f64(), counts)?)
    }

    /// The counts above 0, by channel.
    fn show_place(&self) -> Option<String> {
        let counted = self.channels.iter().map(|(name, c)| (name.as_str(), c.count));
        let waiting = self.resume.iter().map(|(name, count)| (name.as_str(), *count));
        let counts: BTreeMap<&str, u64> = waiting.chain(counted).filter(|(_, n)| *n > 0).collect();
        if counts.is_empty() {
            return None;
        }
        serde_json::to_string(&counts).ok().filter(|s| s.len() <= MAX_PLACE_BYTES)
    }

    fn restore_show_place(&mut self, place: &str) -> Result<(), String> {
        if place.len() > MAX_PLACE_BYTES {
            return Err(format!("{} bytes are no counts", place.len()));
        }
        let counts: BTreeMap<String, u64> =
            serde_json::from_str(place).map_err(|e| format!("no counts: {e}"))?;
        let named = counts.into_iter().map(|(name, count)| Ok((Name::new(&name)?, count)));
        self.resume = named.collect::<Result<_, Error>>().map_err(|e| e.to_string())?;
        Ok(())
    }
}
