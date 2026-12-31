//! `chan.analyze`: one number out of many, over the channels or over the samples of each.

use penumbra_core::{Channel, Chans, Error, Name, ParamSpec};
use penumbra_graph::{CookContext, CookError, Cooked, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator};

use super::out;
use crate::waiting;

/// Registers `chan.analyze`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.analyze",
            "Reduces many channel values to one: their sum, mean, smallest or largest value, their length as \
             a vector, or which of them is the largest.",
        )
        .param(
            ParamSpec::choice("measure", &["mean", "sum", "min", "max", "length", "max_index"])
                .doc("What the output says about the values")
                .choice_doc("mean", "the average value")
                .choice_doc("sum", "all values added up")
                .choice_doc("min", "the smallest value")
                .choice_doc("max", "the largest value")
                .choice_doc(
                    "length",
                    "the square root of the sum of the squares. Of a speed in x and y: how fast it goes, \
                     whatever the direction",
                )
                .choice_doc(
                    "max_index",
                    "which value is the largest, counted from 0; of several equal ones the first. Bind it to \
                     `index` of a switch to show the picture whose channel is the largest",
                ),
        )
        .param(
            ParamSpec::choice("over", &["channels", "samples"])
                .doc("Which values are measured together")
                .choice_doc("channels", "all channels at the same moment: one channel `value` comes out")
                .choice_doc(
                    "samples",
                    "the samples of each channel, such as the last seconds in a chan.trail or the bands of a \
                     spectrum: every channel keeps its name and has one value",
                ),
        )
        .input("in", DataKind::Chan)
        .describe_input(
            "in",
            "The values to measure. Put channels from several nodes together with a chan.merge",
        )
        .output("out", DataKind::Chan)
        .describe_output("out", "The measure. An input without channels gives 0 over `channels`"),
        || Box::new(Analyze) as Box<dyn Operator>,
    ))
}

/// The measure of `values`; 0 of none.
fn measured(values: impl Iterator<Item = f64> + Clone, measure: &str) -> f64 {
    match measure {
        "sum" => values.sum(),
        "min" => values.reduce(f64::min).unwrap_or(0.0),
        "max" => values.reduce(f64::max).unwrap_or(0.0),
        "length" => {
            // In shares of the largest, whose square may not fit a number.
            let most = values.clone().fold(0.0, |m: f64, v| m.max(v.abs()));
            if most > 0.0 { most * values.map(|v| (v / most).powi(2)).sum::<f64>().sqrt() } else { 0.0 }
        }
        "max_index" => {
            let mut best: Option<(usize, f64)> = None;
            for (i, v) in values.enumerate() {
                if best.is_none_or(|(_, b)| v > b) {
                    best = Some((i, v));
                }
            }
            best.map_or(0.0, |(i, _)| i as f64)
        }
        _ => {
            let (sum, n) = values.fold((0.0, 0.0), |(sum, n), v| (sum + v, n + 1.0));
            if n > 0.0 { sum / n } else { 0.0 }
        }
    }
}

struct Analyze;

impl Operator for Analyze {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let input = cx.input_as::<Chans>(0).ok_or_else(|| waiting(cx))?;
        let measure = cx.text("measure")?;
        if cx.text("over")? == "samples" {
            let channels = input
                .channels()
                .iter()
                .map(|ch| Channel {
                    name: ch.name.clone(),
                    samples: vec![measured(ch.samples.iter().copied(), measure)],
                })
                .collect();
            return out(Chans::new(cx.rate().as_f64(), channels)?);
        }
        let samples = (0..input.len())
            .map(|i| measured(input.channels().iter().filter_map(|c| c.samples.get(i).copied()), measure))
            .collect();
        let channel = Channel { name: Name::new("value")?, samples };
        out(Chans::new(input.rate(), vec![channel])?.shaped_like(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures() {
        let of = |v: &[f64], measure: &str| measured(v.iter().copied(), measure);
        let v = [3.0, -4.0, 0.0, 3.0];
        let want = [("mean", 0.5), ("sum", 2.0), ("min", -4.0), ("max", 3.0), ("max_index", 0.0)];
        for (measure, want) in want {
            assert_eq!(of(&v, measure), want, "{measure}");
        }
        assert!((of(&v, "length") - 34.0f64.sqrt()).abs() < 1e-12);
        assert_eq!(of(&[-3.0, -1.0, -2.0], "max_index"), 1.0);
        assert!((of(&[3e200, 4e200], "length") / 5e200 - 1.0).abs() < 1e-12);
        for measure in ["mean", "sum", "min", "max", "length", "max_index"] {
            assert_eq!(of(&[], measure), 0.0, "{measure} of nothing");
            assert_eq!(of(&[0.0], measure), 0.0, "{measure} of 0");
        }
    }
}
