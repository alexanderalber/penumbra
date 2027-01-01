//! `chan.range`: brings channel values from one range into another.

use penumbra_core::{Channel, Chans, Error, ParamSpec};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

use super::out;
use crate::waiting;

/// Registers `chan.range`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.range",
            "Converts channel values from one range to another: a level from 0 to 1 becomes an angle from 20 \
             to 80. Use `curve` for a soft start or a soft end.",
        )
        .param(ParamSpec::vec2("from", [0.0, 1.0]).range(-1.0, 1.0).doc(
            "The range the input runs through: its low end, then its high end. With both ends equal the \
             output jumps there, from the low to the high end of `to`",
        ))
        .param(ParamSpec::vec2("to", [0.0, 1.0]).range(-1.0, 1.0).doc(
            "The range that comes out. With 1, 0 the direction turns round: the lowest input gives the \
             highest output",
        ))
        .param(ParamSpec::bool("clamp", false).doc(
            "Keeps the output within `to`. Off: an input past the end of `from` gives an output past the \
             end of `to`. At an end where `curve` is slow, the output stays at the end",
        ))
        .param(curve_param(
            "How the output runs from the low to the high end. Past an end it goes straight on, as steep \
             as the curve is there",
        ))
        .input("in", DataKind::Chan)
        .describe_input("in", "The channels to convert, all by the same range")
        .output("out", DataKind::Chan)
        .describe_output("out", "The input's channels by name, sample by sample"),
        || Box::new(Range) as Box<dyn Operator>,
    ))
}

/// The choice of a curve for [`bend`].
pub(super) fn curve_param(doc: &str) -> ParamSpec {
    ParamSpec::choice("curve", &["linear", "ease_in", "ease_out", "ease_in_out"])
        .doc(doc)
        .choice_doc("linear", "evenly")
        .choice_doc("ease_in", "slow at the low end, fast at the high end")
        .choice_doc("ease_out", "fast at the low end, slow at the high end")
        .choice_doc("ease_in_out", "slow at both ends, fast in the middle")
}

/// Where `x` lies between `lo` (0) and `hi` (1). Of a range without width everything from `lo`
/// up is at its end.
fn place(x: f64, lo: f64, hi: f64) -> f64 {
    if lo == hi {
        return if x < lo { 0.0 } else { 1.0 };
    }
    // By halves, so the width of a range as wide as the numbers go stays a number.
    (x / 2.0 - lo / 2.0) / (hi / 2.0 - lo / 2.0)
}

/// The curve at `t`. Outside 0 to 1 it goes on straight in the direction it has at that end.
pub(super) fn bend(t: f64, curve: &str) -> f64 {
    let (inside, start, end): (fn(f64) -> f64, f64, f64) = match curve {
        "ease_in" => (|t| t * t, 0.0, 2.0),
        "ease_out" => (|t| t * (2.0 - t), 2.0, 0.0),
        "ease_in_out" => (|t| t * t * (3.0 - 2.0 * t), 0.0, 0.0),
        _ => return t,
    };
    if t < 0.0 {
        t * start
    } else if t > 1.0 {
        1.0 + (t - 1.0) * end
    } else {
        inside(t)
    }
}

/// `x` brought from the range `from` into the range `to`.
fn convert(x: f64, from: [f64; 2], to: [f64; 2], clamp: bool, curve: &str) -> f64 {
    let t = place(x, from[0], from[1]);
    let t = bend(if clamp { t.clamp(0.0, 1.0) } else { t }, curve);
    // Both ends come out exactly.
    if t == 1.0 { to[1] } else { to[0] + (to[1] - to[0]) * t }
}

/// The two ends of the range in param `name`.
fn ends(cx: &CookContext<'_>, name: &str) -> Result<[f64; 2], CookError> {
    match cx.param(name).and_then(|v| v.components()) {
        Some(&[lo, hi]) => Ok([lo, hi]),
        _ => Err(CookError::failed(format!("`{name}` must be two numbers"))),
    }
}

struct Range;

impl Operator for Range {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let input = cx.input_as::<Chans>(0).ok_or_else(|| waiting(cx))?;
        let (from, to) = (ends(cx, "from")?, ends(cx, "to")?);
        let (clamp, curve) = (cx.bool("clamp")?, cx.text("curve")?);
        let channels = input
            .channels()
            .iter()
            .map(|ch| Channel {
                name: ch.name.clone(),
                samples: ch.samples.iter().map(|&x| convert(x, from, to, clamp, curve)).collect(),
            })
            .collect();
        out(Chans::new(input.rate(), channels)?.shaped_like(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURVES: [&str; 4] = ["linear", "ease_in", "ease_out", "ease_in_out"];

    #[test]
    fn both_ends_are_met_and_ranges_may_be_reversed() {
        for curve in CURVES {
            assert_eq!(convert(-1.0, [-1.0, 1.0], [20.0, 80.0], false, curve), 20.0, "{curve}");
            assert_eq!(convert(1.0, [-1.0, 1.0], [20.0, 80.0], false, curve), 80.0, "{curve}");
            assert_eq!(convert(1.0, [1.0, -1.0], [20.0, 80.0], false, curve), 20.0, "{curve}");
            assert_eq!(convert(-1.0, [-1.0, 1.0], [80.0, 20.0], false, curve), 80.0, "{curve}");
        }
        assert_eq!(convert(0.25, [0.0, 1.0], [1.0, 0.0], false, "linear"), 0.75);
        // Past the ends, with and without clamp.
        assert_eq!(convert(2.0, [0.0, 1.0], [0.0, 10.0], false, "linear"), 20.0);
        assert_eq!(convert(2.0, [0.0, 1.0], [0.0, 10.0], true, "linear"), 10.0);
        assert_eq!(convert(-2.0, [0.0, 1.0], [10.0, 0.0], true, "linear"), 10.0);
    }

    #[test]
    fn curves_rise_all_the_way_without_a_kink() {
        for curve in CURVES {
            let at = |i: i32| bend(f64::from(i) / 1000.0, curve);
            for i in -1000..2000 {
                let (a, b, c) = (at(i - 1), at(i), at(i + 1));
                assert!(c >= b, "{curve} falls at {i}");
                assert!((a + c - 2.0 * b).abs() < 1e-5, "{curve} has a kink at {i}");
            }
        }
        assert!(bend(0.1, "ease_in") < 0.05 && bend(0.9, "ease_in") < 0.85);
        assert!(bend(0.1, "ease_out") > 0.15 && bend(0.9, "ease_out") > 0.95);
        assert!(bend(0.1, "ease_in_out") < 0.05 && bend(0.9, "ease_in_out") > 0.95);
    }

    #[test]
    fn an_empty_range_is_a_step() {
        for curve in CURVES {
            let at = |x| convert(x, [0.5, 0.5], [2.0, 4.0], false, curve);
            assert_eq!([at(0.4), at(0.5), at(0.6)], [2.0, 4.0, 4.0], "{curve}");
        }
        assert_eq!(convert(0.0, [-f64::MAX, f64::MAX], [0.0, 1.0], false, "linear"), 0.5);
    }
}
