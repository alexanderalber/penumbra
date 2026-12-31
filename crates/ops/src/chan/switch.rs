//! `chan.switch`: one of several inputs, or a crossfade between two neighbours.

use std::collections::HashMap;

use penumbra_core::chan::{MAX_CHANNELS, MAX_SAMPLES};
use penumbra_core::{Channel, Chans, Error, ParamSpec};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};

use super::out;
use crate::tex::switch_position;
use crate::waiting;

/// A share of the next input below this counts as none.
const NO_SHARE: f64 = 1e-6;

/// Registers `chan.switch`.
pub(super) fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "chan.switch",
            "Switches or crossfades between sets of channels. Set `index` to select an input. Turn on `blend` \
             to mix adjacent inputs with a fractional index.",
        )
        .param(ParamSpec::float("index", 0.0).range(0.0, 7.0).doc(
            "Which input goes out: the wired inputs counted from 0, gaps skipped. Past the last: the last",
        ))
        .param(ParamSpec::bool("blend", false).doc(
            "Crossfade: a fractional index mixes the inputs either side (1.25: a quarter of the next). Off: \
             it rounds down",
        ))
        .input_run("in", DataKind::Chan, 2, "The channels to choose from. All inputs keep running")
        .output("out", DataKind::Chan)
        .describe_output(
            "out",
            "The chosen input as it is. In a crossfade channels of the same name mix; when the two inputs \
             share no name, the first mixes with the first, the second with the second. A channel without \
             a partner keeps its value. Names, rate and number of samples are those of the lower input",
        ),
        || Box::new(Switch) as Box<dyn Operator>,
    ))
}

struct Switch;

impl Operator for Switch {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        // By their wires: an input whose source has nothing yet still has its number.
        let wired: Vec<usize> = (0..cx.def().inputs.len())
            .filter(|i| cx.def().inputs.get(*i).is_some_and(Option::is_some))
            .collect();
        let Some((lower, t)) = switch_position(cx.float("index")?, wired.len()) else {
            return Err(waiting(cx));
        };
        let pick = |i: usize| wired.get(i).and_then(|i| cx.input(*i)).ok_or_else(|| waiting(cx));
        let a = pick(lower)?;
        let pass_on = |data: &Data| Ok(Cooked::Outputs(vec![data.clone()]));
        if !cx.bool("blend")? || t < NO_SHARE {
            return pass_on(a);
        }
        let b = pick(lower + 1)?;
        if a.same(b) {
            return pass_on(a);
        }
        let (Some(a), Some(b)) = (a.get::<Chans>(), b.get::<Chans>()) else {
            return Err(CookError::failed("not channels"));
        };
        let (mixed, left_out) = mix(a, b, t)?;
        if left_out > 0 {
            cx.warn(format!(
                "{left_out} channels of the next input do not fit and wait for the end of the fade"
            ));
        }
        out(mixed)
    }
}

/// `a` with the share `t` of `b`, laid out like `a`, and how many channels of `b` found no room.
/// The samples of `b` are read stretched to the length of `a`, the first at the first and the
/// last, the value now, at the last.
fn mix(a: &Chans, b: &Chans, t: f64) -> Result<(Chans, usize), Error> {
    let by_name: HashMap<&str, usize> =
        b.channels().iter().enumerate().map(|(i, c)| (c.name.as_str(), i)).collect();
    let partner = |name: &str| by_name.get(name).copied();
    let named = a.channels().iter().any(|c| partner(c.name.as_str()).is_some());
    let len = a.len();
    let mut alone = vec![true; b.channels().len()];
    let mut channels = Vec::with_capacity(a.channels().len().max(b.channels().len()));
    for (i, ch) in a.channels().iter().enumerate() {
        let j = if named { partner(ch.name.as_str()) } else { Some(i) };
        let Some((j, other)) = j.and_then(|j| Some((j, b.channels().get(j)?))) else {
            channels.push(ch.clone());
            continue;
        };
        if let Some(alone) = alone.get_mut(j) {
            *alone = false;
        }
        let samples = ch
            .samples
            .iter()
            .enumerate()
            .map(|(k, x)| x * (1.0 - t) + stretched(other, k, len) * t)
            .collect();
        channels.push(Channel { name: ch.name.clone(), samples });
    }
    let room = MAX_CHANNELS.min(MAX_SAMPLES / len.max(1)).saturating_sub(channels.len());
    let rest = b.channels().iter().zip(&alone).filter(|(_, alone)| **alone).map(|(c, _)| c);
    let left_out = rest.clone().count().saturating_sub(room);
    channels.extend(rest.take(room).map(|c| Channel {
        name: c.name.clone(),
        samples: (0..len).map(|k| stretched(c, k, len)).collect(),
    }));
    Ok((Chans::new(a.rate(), channels)?.shaped_like(a), left_out))
}

/// Sample `k` of `len` from `ch` stretched to `len` samples.
fn stretched(ch: &Channel, k: usize, len: usize) -> f64 {
    let last = ch.samples.len().saturating_sub(1);
    let at = |i: usize| ch.samples.get(i.min(last)).copied().unwrap_or(0.0);
    if len == ch.samples.len() || k + 1 >= len {
        return if k + 1 >= len { at(last) } else { at(k) };
    }
    let place = k as f64 * last as f64 / (len - 1) as f64;
    let i = place.floor();
    let (lo, share) = (at(i as usize), place - i);
    lo * (1.0 - share) + at(i as usize + 1) * share
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::Name;

    fn chans(rate: f64, list: &[(&str, &[f64])]) -> Chans {
        let channel = |(n, s): &(&str, &[f64])| Channel { name: Name::new(n).unwrap(), samples: s.to_vec() };
        Chans::new(rate, list.iter().map(channel).collect()).unwrap()
    }

    #[test]
    fn channels_mix_by_name_or_else_by_place() {
        let a = chans(60.0, &[("x", &[0.0]), ("y", &[10.0])]);
        let (m, _) = mix(&a, &chans(30.0, &[("z", &[7.0]), ("x", &[4.0])]), 0.25).unwrap();
        assert_eq!(m, chans(60.0, &[("x", &[1.0]), ("y", &[10.0]), ("z", &[7.0])]));
        let (m, _) = mix(&a, &chans(60.0, &[("u", &[4.0]), ("v", &[2.0]), ("w", &[5.0])]), 0.5).unwrap();
        assert_eq!(m, chans(60.0, &[("x", &[2.0]), ("y", &[6.0]), ("w", &[5.0])]));
        let (m, _) = mix(&a, &Chans::empty(60.0).unwrap(), 0.5).unwrap();
        assert_eq!(m, a);
    }

    #[test]
    fn other_lengths_are_stretched_and_the_value_now_stays_now() {
        let five = chans(60.0, &[("x", &[0.0; 5])]);
        let (m, _) = mix(&five, &chans(9.0, &[("x", &[0.0, 4.0, 8.0])]), 0.5).unwrap();
        assert_eq!(m, chans(60.0, &[("x", &[0.0, 1.0, 2.0, 3.0, 4.0])]));
        let one = chans(60.0, &[("x", &[2.0])]);
        assert_eq!(mix(&five, &one, 0.5).unwrap().0, chans(60.0, &[("x", &[1.0; 5])]));
        assert_eq!(mix(&one, &chans(9.0, &[("x", &[9.0, 9.0, 4.0])]), 0.5).unwrap().0.value(None), Some(3.0));
    }

    #[test]
    fn a_mix_stays_within_the_most_channels() {
        let many = |prefix: &str| {
            let channel =
                |i| Channel { name: Name::new(&format!("{prefix}{i}")).unwrap(), samples: vec![1.0] };
            let same = Channel { name: Name::new("same").unwrap(), samples: vec![1.0] };
            Chans::new(60.0, std::iter::once(same).chain((1..MAX_CHANNELS).map(channel)).collect()).unwrap()
        };
        let (m, left_out) = mix(&many("a"), &many("b"), 0.5).unwrap();
        assert_eq!((m.channels().len(), left_out), (MAX_CHANNELS, MAX_CHANNELS - 1));
    }
}
