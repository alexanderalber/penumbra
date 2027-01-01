//! `audio.compressor`: turns a sound down while it, or a second sound, is loud.
//!
//! - **Level:** of every sample the largest amplitude over all channels, of the sound itself or
//!   of the one on `sidechain`. One level gives one gain for all channels, so a stereo picture
//!   does not wander.
//! - **Curve** ([`reduction_of`]): above `threshold` the output rises by 1 dB where the level
//!   rises by `ratio` dB. A soft knee [`KNEE_DB`] wide rounds the corner.
//! - **Time:** the reduction in dB, not the level, goes through [`Envelope`]'s peak follower. So
//!   `attack` and `release` are the times of the gain whatever `threshold` is, and between two
//!   crests of a wave the gain holds instead of following the wave.
//! - **No clicks:** the reduction never moves faster than [`MIN_ATTACK_SECONDS`], also when
//!   `threshold` or `ratio` jump, and `gain` glides ([`super::filter::GLIDE_SECONDS`]).
//! - **Blocks:** as in [`super::filter`]. `in` sets the pace; the sidechain follows it as a
//!   further input of `audio.mix` does ([`super::mix::lane`]), at any rate and block length.

use std::f64::consts::LN_10;

use penumbra_audio::Envelope;
use penumbra_audio::envelope::coefficient;
use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, Tick, Unit};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};

use super::envelope::time_param;
use super::filter::{CLIP, GLIDE_SECONDS};
use super::mix::lane::{self, Lane};
use super::synth::glide;

/// Kind of the compressor.
pub const COMPRESSOR: &str = "audio.compressor";
/// The soft knee: the curve bends within half of this below and above the threshold.
pub const KNEE_DB: f64 = 6.0;
/// The shortest attack: a gain that jumps clicks.
pub const MIN_ATTACK_SECONDS: f64 = 0.001;
/// The highest ratio.
pub const MAX_RATIO: f64 = 100.0;
/// The input the sound is steered by.
const SIDECHAIN: usize = 1;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let desc = NodeDesc::new(
        COMPRESSOR,
        "Turns a sound down while it is loud, so loud and quiet passages come closer together. With a kick on `sidechain` the music dips at every kick and swells back. With a voice there, the music makes room for the voice.",
    )
    .param(
        ParamSpec::float("threshold", -24.0)
            .clamp(-100.0, 0.0)
            .range(-60.0, 0.0)
            .unit(Unit::Decibels)
            .doc("Peaks louder than this turn the sound down. Lower acts more often and more strongly. Compare it with the peak meters in the viewer of the sound that steers. The effect sets in softly from 3 dB below"),
    )
    .param(
        ParamSpec::float("ratio", 4.0)
            .clamp(1.0, MAX_RATIO)
            .range(1.0, 20.0)
            .doc("How strongly it acts above threshold. At 4 a peak 12 dB above threshold comes out 3 dB above it. 1 does nothing, 2 to 4 is gentle, 20 nearly stops the sound at threshold"),
    )
    .param(time_param(
        "attack",
        0.01,
        "Seconds the sound takes to get about two thirds of the way down when it is too loud. Longer lets the start of a drum hit through. Below 0.001 counts as 0.001, a faster change would click",
    ))
    .param(time_param(
        "release",
        0.2,
        "Seconds until about a third of the reduction is left when the loud part is over. With a kick on sidechain this is how slowly the music swells back. Very short sounds rough",
    ))
    .param(
        ParamSpec::float("gain", 0.0)
            .clamp(-24.0, 24.0)
            .unit(Unit::Decibels)
            .doc("Turns the result up or down, in dB. Raise it to win back the loudness the compressor takes away. It also lifts quiet passages and noise"),
    )
    .input("in", DataKind::Audio)
    .describe_input("in", "The sound to turn down, at any sample rate and with any channels")
    .input("sidechain", DataKind::Audio)
    .describe_input("sidechain", "The sound whose loudness steers, e.g. a kick or a voice. It is not heard in out. Any sample rate and channels. Not connected: `in` steers itself. Silent: in passes with only gain applied")
    .output("out", DataKind::Audio)
    .describe_output("out", "The sound turned down, with the channels and the rate of in")
    .output("reduction", DataKind::Chan)
    .describe_output(
        "reduction",
        "How far the sound is turned down now, without gain. factor: 1 is untouched, 0.5 half the amplitude; bind a light's brightness to it and it dips with the music. reduction: the same in dB, 0 is untouched, 6 is half",
    )
    .sampled()
    .time_dependent();
    types.register(FnNodeType::new(desc, || Box::new(Compressor::default()) as Box<dyn Operator>))
}

/// What the params ask for.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub threshold: f64,
    pub ratio: f64,
    pub attack: f64,
    pub release: f64,
    pub gain: f64,
}

/// A level in dB as an amplitude.
fn amplitude(db: f64) -> f64 {
    (db * LN_10 / 20.0).exp()
}

/// How many dB a steady level of `amplitude` is turned down.
pub fn reduction_of(amplitude: f64, threshold: f64, ratio: f64) -> f64 {
    if amplitude <= 0.0 {
        return 0.0;
    }
    let slope = 1.0 - 1.0 / ratio;
    let over = 20.0 * amplitude.log10() - threshold;
    if over <= -KNEE_DB / 2.0 {
        0.0
    } else if over < KNEE_DB / 2.0 {
        slope * (over + KNEE_DB / 2.0).powi(2) / (2.0 * KNEE_DB)
    } else {
        slope * over
    }
}

/// The largest amplitude over all channels, per sample.
pub fn levels<'a>(channels: impl Iterator<Item = &'a [f64]>, len: usize) -> Vec<f64> {
    let mut out = vec![0.0_f64; len];
    for c in channels {
        for (o, x) in out.iter_mut().zip(c) {
            // A comparison with NaN is false: it counts as silence.
            let a = x.abs().min(CLIP);
            if a > *o {
                *o = a;
            }
        }
    }
    out
}

/// What goes on from block to block.
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    rate: f64,
    /// The reduction in dB, smoothed.
    down: Envelope,
    /// The `gain` in dB as it glides.
    gain: Option<f64>,
}

impl State {
    /// Turns `input` down by its `levels`, one per sample. Returns it with the reduction in dB at
    /// the last sample.
    pub fn run(&mut self, input: &Chans, levels: &[f64], s: &Settings) -> Result<(Chans, f64), Error> {
        let rate = input.rate();
        if rate != self.rate {
            *self = Self { rate, ..Self::default() };
        }
        let or = |v: f64, lo: f64, hi: f64, other: f64| if v.is_finite() { v.clamp(lo, hi) } else { other };
        let threshold = or(s.threshold, -100.0, 0.0, 0.0);
        let ratio = or(s.ratio, 1.0, MAX_RATIO, 1.0);
        let target = or(s.gain, -24.0, 24.0, 0.0);
        let rise = coefficient(or(s.attack, MIN_ATTACK_SECONDS, 60.0, 0.01), rate);
        let fall = coefficient(or(s.release, 0.0, 60.0, 0.2), rate);
        let speed = glide(GLIDE_SECONDS, rate);
        let mut gain = self.gain.unwrap_or(target);
        let mut down = self.down.level();
        let factors: Vec<f64> = levels
            .iter()
            .map(|&level| {
                gain += (target - gain) * speed;
                down = self.down.peak_step(reduction_of(level, threshold, ratio), rise, fall);
                amplitude(gain - down)
            })
            .collect();
        self.gain = Some(gain);
        let out = input
            .channels()
            .iter()
            .map(|c| Channel {
                name: c.name.clone(),
                samples: c.samples.iter().zip(&factors).map(|(x, f)| x.clamp(-CLIP, CLIP) * f).collect(),
            })
            .collect();
        Ok((Chans::new(rate, out)?, down))
    }
}

/// The last block made.
struct Last {
    input: Data,
    outs: Vec<Data>,
    tick: Tick,
    levels: Vec<f64>,
    /// The state at the start of the block.
    start: State,
}

#[derive(Default)]
struct Compressor {
    /// The state at the end of the last block.
    end: State,
    last: Option<Last>,
    side: Option<Lane>,
    /// The rate the sidechain is converted to.
    side_rate: f64,
    names: Option<[Name; 2]>,
}

impl Compressor {
    /// The levels for a new block of `len` samples of `in`: from the sidechain where wired.
    fn new_levels(&mut self, cx: &CookContext<'_>, input: &Chans, len: usize) -> Vec<f64> {
        if cx.def().inputs.get(SIDECHAIN).copied().flatten().is_none() {
            self.side = None;
            return levels(input.channels().iter().map(|c| c.samples.as_slice()), len);
        }
        if self.side_rate != input.rate() {
            self.side = None;
            self.side_rate = input.rate();
        }
        // Wired but without sound yet (or failed): silence, so the music is not steered by
        // itself all of a sudden.
        let Some(data) = cx.input(SIDECHAIN) else { return vec![0.0; len] };
        let Some(side) = data.get::<Chans>() else { return vec![0.0; len] };
        let mut warnings = Vec::new();
        let tick = cx.time().tick;
        let take =
            lane::next(&mut self.side, "sidechain", side, data, input.rate(), len, tick, &mut warnings);
        for w in warnings {
            cx.warn(w);
        }
        levels(take.iter().flatten().map(Vec::as_slice), len)
    }

    /// Takes in what the sidechain brought while `in` brought nothing. Whether it changed the
    /// levels of the last block.
    fn late_levels(&mut self, cx: &CookContext<'_>, rate: f64) -> bool {
        let Some(data) = cx.input(SIDECHAIN) else { return false };
        let (Some(side), Some(lane)) = (data.get::<Chans>(), self.side.as_mut()) else { return false };
        let Some(take) = lane.late("sidechain", side, data, rate, cx.time().tick) else { return false };
        match self.last.as_mut() {
            Some(last) if last.levels.len() == side.len() => {
                last.levels = levels(take.iter().map(Vec::as_slice), side.len());
                true
            }
            _ => false,
        }
    }
}

impl Operator for Compressor {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let Some(data) = cx.input(0) else {
            let wired = cx.def().inputs.first().copied().flatten().is_some();
            return Err(if wired { CookError::Pending } else { CookError::failed("connect sound to in") });
        };
        let Some(input) = data.get::<Chans>() else {
            return Err(CookError::failed("in carries no sound"));
        };
        let settings = Settings {
            threshold: cx.float("threshold")?,
            ratio: cx.float("ratio")?,
            attack: cx.float("attack")?,
            release: cx.float("release")?,
            gain: cx.float("gain")?,
        };
        let now = cx.time().tick;
        let repeat = self.last.as_ref().is_some_and(|l| l.input.same(data));
        let (mut state, tick, levels) = if repeat {
            let replaced = self.late_levels(cx, input.rate());
            let Some(last) = self.last.take() else { return Err(CookError::Pending) };
            if last.tick != now || !(cx.params_changed() || replaced) {
                // Already done: a device that delivered nothing, or nothing changed.
                let outs = last.outs.clone();
                self.last = Some(last);
                return Ok(Cooked::Outputs(outs));
            }
            (last.start, last.tick, last.levels)
        } else {
            let len = input.channels().first().map_or(0, |c| c.samples.len());
            (self.end, now, self.new_levels(cx, input, len))
        };
        let start = state;
        let (out, down) = state.run(input, &levels, &settings)?;
        let names = match &self.names {
            Some(n) => n.clone(),
            None => self.names.insert([Name::new("factor")?, Name::new("reduction")?]).clone(),
        };
        let [factor, reduction] = names;
        let meter = Chans::new(
            cx.rate().as_f64(),
            vec![
                Channel { name: factor, samples: vec![amplitude(-down)] },
                Channel { name: reduction, samples: vec![down] },
            ],
        )?;
        let outs = vec![Data::new(DataKind::Audio, out), Data::new(DataKind::Chan, meter)];
        self.end = state;
        self.last = Some(Last { input: data.clone(), outs: outs.clone(), tick, levels, start });
        Ok(Cooked::Outputs(outs))
    }
}
