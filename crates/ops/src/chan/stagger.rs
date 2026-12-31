//! `chan.stagger`: one value from 0 to 1 becomes many that rise one after the other.
//!
//! Every step takes the same share of the way, and the last one ends where the way ends. A pure
//! function of its params, so it can be scrubbed, run backwards and driven by any clock.

use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, SampleAxis};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

use super::out;
use super::range::{bend, curve_param};

/// Most steps, as many as channels fit on a wire.
const MAX_COUNT: usize = penumbra_core::chan::MAX_CHANNELS;

/// Registers `chan.stagger`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.stagger",
            "Turns one value into many that rise from 0 to 1 one after the other: ten surfaces open in turn. \
             Bind `position` to a slider or to `fraction` of a chan.clock.",
        )
        .param(ParamSpec::float("position", 0.0).range(0.0, 1.0).doc(
            "How far the whole run is: at 0 every value is 0, at 1 every value is 1. From 1 back to 0 the \
             last one closes first",
        ))
        .param(
            ParamSpec::int("count", 4)
                .clamp(1.0, MAX_COUNT as f64)
                .range(1.0, 32.0)
                .doc("How many values it makes"),
        )
        .param(ParamSpec::float("overlap", 0.0).clamp(0.0, 1.0).doc(
            "How much each value overlaps the one before. 0: a value starts when the one before has \
             arrived. 0.5: it starts when the one before is half way. 1: all rise together",
        ))
        .param(curve_param("How each value runs from 0 to 1"))
        .param(
            ParamSpec::choice("layout", &["channels", "samples"])
                .doc("How the values come out")
                .choice_doc("channels", "one channel each, `name` with a number from 0, to bind one by one")
                .choice_doc(
                    "samples",
                    "one channel `name` with a sample each, for pts.from_chan: named `scale` it sizes the \
                     points in turn",
                ),
        )
        .param(super::name_param())
        .output("out", DataKind::Chan)
        .describe_output(
            "out",
            "The values, 0 to 1. As channels value0, value1, ... they can be wired into `show` of a \
             tex.composite or geo.merge: an input shows as soon as its value leaves 0",
        ),
        || Box::new(Stagger) as Box<dyn Operator>,
    ))
}

/// The value of step `k` of `count` with the whole run at `position`.
fn step(position: f64, k: usize, count: usize, overlap: f64, curve: &str) -> f64 {
    // Both ends exactly, without the rounding of the shares.
    if position <= 0.0 {
        return 0.0;
    }
    if position >= 1.0 {
        return 1.0;
    }
    // In lengths of one step: each starts `apart` after the one before, the last ends at `whole`.
    let apart = 1.0 - overlap;
    let whole = 1.0 + count.saturating_sub(1) as f64 * apart;
    bend((position * whole - k as f64 * apart).clamp(0.0, 1.0), curve)
}

struct Stagger;

impl Operator for Stagger {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
        let position = finite(cx.float("position")?);
        let overlap = finite(cx.float("overlap")?).clamp(0.0, 1.0);
        let count = usize::try_from(cx.int("count")?).unwrap_or(1).clamp(1, MAX_COUNT);
        let curve = cx.text("curve")?;
        let name = cx.text("name")?.trim();
        let named = |n: &str| Name::new(n).map_err(|e| e.context("`name`"));
        let values = (0..count).map(|k| step(position, k, count, overlap, curve));
        let rate = cx.rate().as_f64();
        if cx.text("layout")? == "samples" {
            let channel = Channel { name: named(name)?, samples: values.collect() };
            return out(Chans::new(rate, vec![channel])?.with_axis(SampleAxis::Index));
        }
        let channels = values
            .enumerate()
            .map(|(k, v)| Ok(Channel { name: named(&format!("{name}{k}"))?, samples: vec![v] }))
            .collect::<Result<_, Error>>()?;
        out(Chans::new(rate, channels)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{F, connect, create, set};
    use super::*;

    #[test]
    fn steps_follow_one_another_and_all_arrive() {
        let at = |position: f64, overlap: f64| -> Vec<f64> {
            (0..4).map(|k| step(position, k, 4, overlap, "linear")).collect()
        };
        assert_eq!(at(0.0, 0.0), [0.0; 4]);
        assert_eq!(at(0.25, 0.0), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(at(0.375, 0.0), [1.0, 0.5, 0.0, 0.0]);
        // Half over the one before: starts at 0, 0.5, 1 and 1.5 of 2.5 lengths.
        assert_eq!(at(0.4, 0.5), [1.0, 0.5, 0.0, 0.0]);
        assert_eq!(at(0.3, 1.0), [0.3; 4]);
        for overlap in [0.0, 0.3, 1.0] {
            for position in [1.0, 7.0] {
                assert_eq!(at(position, overlap), [1.0; 4]);
            }
            // Just before the end only the last ones are on their way, and close to it.
            assert!(at(1.0 - 1e-9, overlap).iter().all(|v| *v > 1.0 - 1e-7));
            // Every value rises with the position, and none is ahead of the one before.
            let mut was = at(0.0, overlap);
            for i in 1..=500 {
                let now = at(f64::from(i) / 500.0, overlap);
                assert!(now.iter().zip(&was).all(|(n, w)| n >= w));
                assert!(now.iter().zip(now.iter().skip(1)).all(|(a, b)| a >= b));
                was = now;
            }
        }
        assert_eq!(step(0.4, 0, 1, 0.0, "linear"), 0.4);
    }

    #[test]
    fn it_gives_channels_or_samples_in_a_network() {
        let mut f = F::new(&[
            create("/s", "chan.stagger"),
            create("/n", "chan.null"),
            connect("/s", "/n", 0),
            set("/s.position", 0.375),
            set("/s.curve", "ease_in"),
            set("/s.name", "door"),
        ]);
        let c = f.chans("/n");
        let values: Vec<(&str, f64)> = c.channels().iter().map(|c| (c.name.as_str(), c.value())).collect();
        assert_eq!(values, [("door0", 1.0), ("door1", 0.25), ("door2", 0.0), ("door3", 0.0)]);
        f.edit(&[set("/s.layout", "samples")]);
        let c = f.chans("/n");
        assert_eq!(c.get("door").unwrap().samples, [1.0, 0.25, 0.0, 0.0]);
        assert_eq!((c.channels().len(), c.axis()), (1, SampleAxis::Index));
        f.edit(&[set("/s.layout", "channels"), set("/s.count", 1_000_000_i64)]);
        assert_eq!(f.chans("/n").channels().len(), MAX_COUNT);
        for far in [f64::INFINITY, 1e300, -1e300] {
            assert!((0..4).all(|k| (0.0..=1.0).contains(&step(far, k, 4, 0.5, "ease_out"))), "{far}");
        }
    }
}
