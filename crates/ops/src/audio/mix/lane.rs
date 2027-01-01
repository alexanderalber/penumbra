//! One further input of a node whose first input sets the pace (`audio.mix`,
//! `audio.compressor`): what it gives to each block of the first input, in step or through a
//! [`Queue`].

use penumbra_core::{Chans, Name, Tick};
use penumbra_graph::Data;

use super::queue::Queue;

/// How long a gap or a drop stays shown as a warning, seconds of sound.
pub const WARN_SECONDS: f64 = 2.0;

pub(crate) struct Lane {
    pub(crate) rate: f64,
    pub(crate) names: Vec<Name>,
    /// None: in step, taken as it comes.
    queue: Option<Queue>,
    seen: Option<Data>,
    /// The tick its last block came at.
    tick: Option<Tick>,
    /// Gaps and drops counted so far, and the samples of sound the warning stays.
    counted: (u64, u64),
    warn_left: usize,
}

pub(crate) fn names(c: &Chans) -> Vec<Name> {
    c.channels().iter().map(|c| c.name.clone()).collect()
}

pub(crate) fn slices(c: &Chans) -> Vec<&[f64]> {
    c.channels().iter().map(|c| c.samples.as_slice()).collect()
}

fn copied(c: &Chans) -> Vec<Vec<f64>> {
    c.channels().iter().map(|ch| ch.samples.clone()).collect()
}

/// What the input `name` gives to a new block of `len` samples of the first input at `rate`:
/// `len` samples for each of its channels. `slot` is its lane, made here when it has none yet
/// or its sound changed. `None` when it cannot be converted, said in `warnings`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn next(
    slot: &mut Option<Lane>,
    name: &str,
    c: &Chans,
    d: &Data,
    rate: f64,
    len: usize,
    tick: Tick,
    warnings: &mut Vec<String>,
) -> Option<Vec<Vec<f64>>> {
    if slot.as_ref().is_some_and(|l| l.rate != c.rate() || l.names != names(c)) {
        *slot = None;
    }
    let is_new = slot.as_ref().is_none_or(|l| l.seen.as_ref().is_none_or(|s| !s.same(d)));
    let lane = match slot {
        Some(l) => l,
        None => {
            let in_step = c.rate() == rate && c.len() == len;
            let queue = if in_step {
                None
            } else {
                match new_queue(name, c, rate, Some(len)) {
                    Ok(q) => Some(q),
                    Err(e) => {
                        warnings.push(format!("{e}: left out"));
                        return None;
                    }
                }
            };
            slot.insert(Lane {
                rate: c.rate(),
                names: names(c),
                queue,
                seen: None,
                tick: None,
                counted: (0, 0),
                warn_left: 0,
            })
        }
    };
    // At the tick of its last block a source of the first input changed while the show is paused: the
    // same block goes along once more.
    let in_step = c.len() == len && (is_new || lane.tick == Some(tick));
    if lane.queue.is_none() && !in_step {
        // Out of step from now on.
        match new_queue(name, c, rate, Some(len)) {
            Ok(q) => lane.queue = Some(q),
            Err(e) => {
                warnings.push(format!("{e}: left out"));
                return None;
            }
        }
    }
    lane.seen = Some(d.clone());
    lane.tick = Some(tick);
    let Some(q) = lane.queue.as_mut() else { return Some(copied(c)) };
    if is_new && let Err(e) = q.push(&slices(c)) {
        warnings.push(format!("{name}: {e}"));
    }
    let take = q.take(len);
    let counted = (q.underruns, q.overruns);
    if counted != lane.counted {
        // `as`: a count of samples.
        lane.warn_left = (WARN_SECONDS * rate) as usize;
        lane.counted = counted;
    }
    if lane.warn_left > 0 {
        warnings.push(format!(
            "{name}: {} gaps, {} drops so far (queue {:.0} ms)",
            counted.0,
            counted.1,
            q.latency_seconds() * 1000.0
        ));
    }
    lane.warn_left = lane.warn_left.saturating_sub(len);
    Some(take)
}

impl Lane {
    /// Takes in a block that came while the first input brought none: queued for later. In step
    /// and at the tick of its last block (a param of its source changed while the show is
    /// paused) it replaces that one: returned, to go into the first input's block again.
    pub(crate) fn late(
        &mut self,
        name: &str,
        c: &Chans,
        d: &Data,
        rate: f64,
        tick: Tick,
    ) -> Option<Vec<Vec<f64>>> {
        if self.rate != c.rate() || self.names != names(c) || self.seen.as_ref().is_some_and(|s| s.same(d)) {
            return None;
        }
        if self.tick == Some(tick) {
            self.seen = Some(d.clone());
            return self.queue.is_none().then(|| copied(c));
        }
        if self.queue.is_none() {
            match new_queue(name, c, rate, None) {
                Ok(q) => self.queue = Some(q),
                Err(e) => {
                    log::warn!("a second sound: {e}");
                    return None;
                }
            }
        }
        self.seen = Some(d.clone());
        self.tick = Some(tick);
        if let Some(q) = self.queue.as_mut()
            && let Err(e) = q.push(&slices(c))
        {
            log::warn!("a second sound: {name}: {e}");
        }
        None
    }
}

/// A queue for input `name`, whose first block came with one of `len` samples of the first input
/// (or alone). Its first guess of the swing: a sample or two when both blocks match in
/// length after the conversion (two sources on the show clock), else the longer block.
fn new_queue(name: &str, c: &Chans, rate: f64, len: Option<usize>) -> Result<Queue, String> {
    // `as`: a block's length in samples at the first input's rate.
    let arriving = c.len() as f64 * rate / c.rate();
    let swing = match len {
        Some(l) if (arriving - l as f64).abs() <= 2.0 => 2.0,
        Some(l) => arriving.max(l as f64),
        None => arriving,
    };
    Queue::new(c.rate(), rate, c.channels().len().max(1), swing).map_err(|e| format!("{name}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::Channel;
    use penumbra_graph::DataKind;

    fn block(x: f64) -> Data {
        let samples = vec![x; 800];
        let channel = Channel { name: Name::new("ch1").unwrap(), samples };
        Data::new(DataKind::Audio, Chans::new(48_000.0, vec![channel]).unwrap())
    }

    #[test]
    fn a_first_input_cooked_again_at_the_same_tick_leaves_the_lane_in_step() {
        let mut slot = None;
        let mut take = |d: &Data, tick: i64| {
            let mut warnings = Vec::new();
            let c = d.get::<Chans>().unwrap();
            let out = next(&mut slot, "in1", c, d, 48_000.0, 800, Tick(tick), &mut warnings);
            assert_eq!(warnings, Vec::<String>::new());
            out.unwrap()[0][799]
        };
        let (a, b, c) = (block(0.1), block(0.2), block(0.3));
        assert_eq!([take(&a, 1), take(&b, 2)], [0.1, 0.2]);
        // The show is paused, and the first input gives another block at the tick it stands at.
        assert_eq!([take(&b, 2), take(&b, 2)], [0.2, 0.2]);
        assert_eq!(take(&c, 3), 0.3, "still in step, so it comes without the queue's delay");
    }
}
