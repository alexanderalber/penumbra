//! `chan.delay`: the input as it was some seconds ago.
//!
//! The node keeps what it got, frame by frame, as it is: names, rate and all samples. So
//! channels that come and go, a trail and a spectrum are all late by the same time. Only a new
//! result is kept, so an input at rest costs nothing.
//!
//! The output is the frame nearest to the time asked for, without mixing neighbours: a trigger
//! that is up for one frame comes out at its full height. Where a cook passes over several kept
//! frames (a late frame, a time that gets shorter) each channel gives the value farthest from
//! where it was, so such a trigger still shows.

use std::collections::VecDeque;

use penumbra_core::{Channel, Chans, Curve, Error, ParamSpec, Tick, Unit};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};

use super::out;

/// Longest `delay`, in seconds.
const MAX_DELAY: f64 = 3600.0;
/// Most the kept frames hold together, in numbers of 8 bytes (64 MiB), counted by [`size`].
const MAX_KEPT: usize = 1 << 23;
/// A cook looks for passed frames as far back as the time since the last cook, at least and at
/// most this far, in seconds. The upper end leaves out what is long over when the node was not
/// read for a while, the lower one keeps a jump of `delay` from showing old values.
const PASSED: [f64; 2] = [0.1, 0.5];

/// Registers `chan.delay`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.delay",
            "Gives the channels back some seconds later. Let a second light follow the first, or line up a \
             fast sensor with a slow picture.",
        )
        .stateful()
        .param(
            ParamSpec::float("delay", 1.0)
                .clamp(0.0, MAX_DELAY)
                .range(0.0, 10.0)
                .curve(Curve::Power(2.0))
                .unit(Unit::Seconds)
                .doc(
                    "How much later the input comes out, to the nearest frame. It may change while the node \
                     runs: a time that gets shorter plays faster, one that gets longer plays slower, and a \
                     jump of the time makes the output jump. The node keeps up to 64 MB. That is over an hour \
                     of one channel or 10 minutes of 16; a warning says when `delay` is cut short",
                ),
        )
        .input("in", DataKind::Chan)
        .output("out", DataKind::Chan)
        .describe_output(
            "out",
            "The input as it was, with all its channels and samples. Until `delay` has passed for the first \
             time (also after a reset or a seek back) it holds the first value the node got. It works \
             only while something reads it: what the input did meanwhile is missing, and after a pause \
             longer than `delay` it starts over",
        )
        .time_dependent(),
        || Box::new(Delay::default()) as Box<dyn Operator>,
    ))
}

/// What a frame of channels takes, in numbers: its samples, and about a dozen for a channel's
/// name and lists.
fn size(chans: &Chans) -> usize {
    chans.channels().len().saturating_mul(chans.len().saturating_add(12)).saturating_add(16)
}

/// The input from the time `at` until the next one kept.
struct Kept {
    at: Tick,
    data: Data,
    size: usize,
}

#[derive(Default)]
struct Delay {
    kept: VecDeque<Kept>,
    /// The sizes of all kept frames.
    size: usize,
    /// The longest delay so far: that much stays, so a time that swings finds its way back.
    longest: Tick,
    /// Frames went before their time, for `MAX_KEPT`.
    cut: bool,
    last: Option<Tick>,
    /// The time the last cook read at.
    read: Option<Tick>,
    /// From which time on this frame's cook looks for passed frames, whatever `delay` is.
    since: Option<Tick>,
    /// How long before this frame the last cook was.
    gap: f64,
}

impl Delay {
    /// Keeps what came in at `now`.
    fn keep(&mut self, now: Tick, data: &Data, size: usize) {
        if let Some(newest) = self.kept.back()
            && newest.data.same(data)
        {
            return;
        }
        // Cooked again within a frame, the later result counts.
        if let Some(newest) = self.kept.pop_back_if(|k| k.at == now) {
            self.size = self.size.saturating_sub(newest.size);
        }
        self.kept.push_back(Kept { at: now, data: data.clone(), size });
        self.size = self.size.saturating_add(size);
    }

    fn drop_oldest(&mut self) {
        if let Some(k) = self.kept.pop_front() {
            self.size = self.size.saturating_sub(k.size);
        }
    }

    /// Drops what no time up to the longest delay reads any more.
    fn tidy(&mut self, now: Tick) {
        let oldest =
            Tick(now.0.saturating_sub(self.longest.0).saturating_sub(Tick::from_seconds(PASSED[1]).0));
        while self.kept.get(1).is_some_and(|next| next.at <= oldest) {
            self.drop_oldest();
        }
        while self.size > MAX_KEPT && self.kept.len() > 1 {
            self.drop_oldest();
            self.cut = true;
        }
    }

    /// The kept frames a cook at time `target` passes since time `from`: the first of them (or
    /// the one that held then) and the one that holds at `target`.
    fn passed(&self, from: Option<Tick>, target: Tick) -> (usize, usize) {
        let holds = |t: Tick| self.kept.partition_point(|k| k.at <= t).saturating_sub(1);
        let newest = holds(target);
        (from.filter(|f| *f < target).map_or(newest, holds), newest)
    }
}

/// Of the values in `passed` the one farthest from `before`, the newest of equals.
fn farthest(before: f64, passed: impl Iterator<Item = f64>) -> Option<f64> {
    passed.reduce(|best, v| if (v - before).abs() >= (best - before).abs() { v } else { best })
}

/// The value of channel `name` in `c`, looked for at place `i` first.
fn value(c: &Chans, i: usize, name: &str) -> Option<f64> {
    c.channels().get(i).filter(|ch| ch.name.as_str() == name).or_else(|| c.get(name)).map(Channel::value)
}

impl Operator for Delay {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let now = cx.time().tick;
        let input = cx.input(0).and_then(|data| Some((data, data.get::<Chans>()?)));
        let Some((data, chans)) = input else {
            *self = Self::default();
            return out(Chans::empty(cx.rate().as_f64())?);
        };
        // `from_seconds` maps NaN to 0.
        let delay = Tick::from_seconds(cx.float("delay")?.clamp(0.0, MAX_DELAY));
        // Going back in time (a seek) starts over, like a new node. So does a rest after which all
        // that was kept is long over.
        let rest = delay.max(Tick::from_seconds(PASSED[1]));
        if self.last.is_some_and(|last| now < last || now.0.saturating_sub(last.0) > rest.0) {
            *self = Self::default();
        }
        if let Some(last) = self.last.replace(now)
            && now > last
        {
            self.since = self.read;
            self.gap = Tick(now.0.saturating_sub(last.0)).seconds();
        }
        self.longest = self.longest.max(delay);
        self.keep(now, data, size(chans));
        self.tidy(now);

        // Half a frame later, so the nearest frame holds there.
        let half = Tick::from_seconds(0.5 / cx.rate().as_f64());
        let target = Tick(now.0.saturating_sub(delay.0).saturating_add(half.0));
        self.read = Some(target);
        if let Some(oldest) = self.kept.front()
            && self.cut
            && oldest.at > target
        {
            cx.warn(format!(
                "the input is too large to keep for {:.1} s; it comes out {:.1} s late",
                delay.seconds(),
                Tick(now.0.saturating_sub(oldest.at.0)).seconds()
            ));
        }
        let reach = Tick::from_seconds(self.gap.clamp(PASSED[0], PASSED[1]));
        let from = self.since.map(|since| since.max(Tick(target.0.saturating_sub(reach.0))));
        let (before, newest) = self.passed(from, target);
        let frame = |i: usize| self.kept.get(i).and_then(|k| k.data.get::<Chans>());
        let (Some(kept), Some(layout)) = (self.kept.get(newest), frame(newest)) else {
            return out(Chans::empty(cx.rate().as_f64())?);
        };
        if newest <= before + 1 || layout.len() > 1 {
            return Ok(Cooked::Outputs(vec![kept.data.clone()]));
        }
        let passed: Vec<&Chans> = (before + 1..=newest).filter_map(frame).collect();
        let channels = layout
            .channels()
            .iter()
            .enumerate()
            .map(|(i, ch)| {
                let name = ch.name.as_str();
                let values = passed.iter().filter_map(|c| value(c, i, name));
                // A channel that was not there before comes from 0.
                let was = frame(before).and_then(|c| value(c, i, name)).unwrap_or(0.0);
                Channel { name: ch.name.clone(), samples: vec![farthest(was, values).unwrap_or(ch.value())] }
            })
            .collect();
        out(Chans::new(layout.rate(), channels)?.shaped_like(layout))
    }
}
