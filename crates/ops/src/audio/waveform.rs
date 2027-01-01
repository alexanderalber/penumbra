//! `chan.audio_waveform`: the newest samples of a sound as channel samples, to draw as an
//! oscilloscope line or a picture.
//!
//! The node keeps a history of every sound channel: the samples it gives out and
//! [`SEARCH_SECONDS`] more. With `steady` on, the picture starts at the newest rising zero
//! crossing that still leaves a full picture after it, so a steady tone stands still although
//! blocks and waves have different lengths. Without such a crossing it shows the newest
//! samples. The picture is always full: silence stands where no sound has come yet.
//!
//! Blocks: a new input block goes on the end of the history. The same input again (a param
//! changed, or a device that delivered nothing) only draws the history anew, so no block counts
//! twice. Another sound on the wire, another rate or other channels start over.

use std::collections::VecDeque;

use penumbra_core::chan::MAX_SAMPLES;
use penumbra_core::{Channel, Chans, Curve, Error, Name, ParamSpec};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};

use super::Signal;

/// Kind of the waveform.
pub const WAVEFORM: &str = "chan.audio_waveform";
/// Most samples per channel.
pub const MAX_LENGTH: usize = 16_384;
/// How far back the zero crossing is looked for: a whole wave of a 20 Hz tone.
pub const SEARCH_SECONDS: f64 = 0.05;
/// Most samples of that search, whatever the rate.
const MAX_SEARCH: usize = 16_384;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let desc = NodeDesc::new(
        WAVEFORM,
        "Gives the newest samples of a sound, to draw its wave. For an oscilloscope line set `layout` to line, then connect pts.from_chan, geo.from_pts with `mode` lines, and tex.render with a view.camera at [0, -3, 0]. For a picture connect tex.from_chan with `low` -1.",
    )
    .stateful()
    .sampled()
    .param(ParamSpec::text("channel", "").doc(
        "The sound channel to show, e.g. `ch1`. Empty: every channel in layout channels, all mixed in layout line",
    ).applies_when("layout", &["channels", "line"]))
    .param(
        ParamSpec::int("length", 1024)
            // `as`: a small count to a param range.
            .clamp(2.0, MAX_LENGTH as f64)
            .range(128.0, 8192.0)
            .curve(Curve::Log)
            .doc("How many samples of the sound it gives. 1024 are 21 ms at 48000 samples per second: about nine waves of a 440 Hz tone"),
    )
    .param(ParamSpec::bool("steady", true).doc(
        "Starts at a point where the wave rises through 0, so a steady tone stands still. Off: always the newest samples, and a tone runs through the picture",
    ))
    .param(
        ParamSpec::choice("layout", &["channels", "line", "figure"])
            .doc("Which channels come out")
            .choice_doc("channels", "one per sound channel, with its name: for tex.from_chan or a graph")
            .choice_doc("line", "x from -1 to 1 and z with the wave: for pts.from_chan, a line that stands upright")
            .choice_doc(
                "figure",
                "x with the first sound channel and z with the second: left against right draws a Lissajous figure",
            ),
    )
    .input("audio", DataKind::Audio)
    .describe_input("audio", "The sound to draw, e.g. from an audio.device_in, at any sample rate and with any channels")
    .output("out", DataKind::Chan)
    .describe_output(
        "out",
        "`length` samples per channel, oldest first, at the sound's sample rate. Full scale is -1 to 1. A param bound to it reads only the last sample: bind chan.audio_envelope for the loudness",
    );
    types.register(FnNodeType::new(desc, || Box::new(Waveform::default()) as Box<dyn Operator>))
}

#[derive(Default)]
struct Waveform {
    rate: f64,
    names: Vec<Name>,
    /// The newest samples of every channel, all equally long.
    history: Vec<VecDeque<f64>>,
    signal: Signal,
    /// The last input block.
    last: Option<Data>,
}

/// Where a picture of `length` samples starts in `wave`: at the last rising zero crossing within
/// `search` samples that leaves `length` samples after it, else at the newest `length`.
fn start_of(wave: &dyn Fn(usize) -> f64, len: usize, length: usize, search: usize) -> usize {
    let newest = len.saturating_sub(length);
    (newest.saturating_sub(search).max(1)..=newest)
        .rev()
        .find(|&i| wave(i - 1) < 0.0 && wave(i) >= 0.0)
        .unwrap_or(newest)
}

impl Waveform {
    /// Puts a new block on the end of the history, which keeps `keep` samples.
    fn push(&mut self, input: &Chans, keep: usize) {
        for (h, c) in self.history.iter_mut().zip(input.channels()) {
            let new = c.samples.get(c.samples.len().saturating_sub(keep)..).unwrap_or(&[]);
            h.extend(new.iter().copied());
        }
    }

    /// Brings every history to `keep` samples: the oldest go, silence stands before the first.
    fn fit(&mut self, keep: usize) {
        for h in &mut self.history {
            h.drain(..h.len().saturating_sub(keep));
            while h.len() < keep {
                h.push_front(0.0);
            }
        }
    }
}

impl Operator for Waveform {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let Some(data) = cx.input(0) else {
            return Err(crate::waiting_for(cx, "connect sound to audio"));
        };
        let Some(input) = data.get::<Chans>() else {
            return Err(CookError::failed("audio carries no sound"));
        };
        let rate = input.rate();
        let count = input.channels().len();
        if count == 0 {
            return Ok(Cooked::Outputs(vec![Data::new(DataKind::Chan, Chans::empty(rate)?)]));
        }
        let asked = usize::try_from(cx.int("length")?).unwrap_or(0).clamp(2, MAX_LENGTH);
        // What fits on a wire for the most channels a sound can have.
        let most = (MAX_SAMPLES / count).max(2);
        let length = asked.min(most);
        // `as`: a rate to a count, held within MAX_SEARCH.
        let search = ((rate * SEARCH_SECONDS) as usize).min(MAX_SEARCH).min(most);
        let keep = length + search + 1;

        let same_names = self.names.iter().eq(input.names());
        if self.signal.changed(cx, "") || self.rate != rate || !same_names {
            self.rate = rate;
            self.names = input.names().cloned().collect();
            self.history = vec![VecDeque::new(); count];
            self.last = None;
        }
        if !self.last.as_ref().is_some_and(|l| l.same(data)) {
            self.push(input, keep);
            self.last = Some(data.clone());
        }
        self.fit(keep);

        let channel = cx.text("channel")?.trim();
        let layout = cx.text("layout")?;
        let of = |k: usize, i: usize| self.history.get(k).and_then(|h| h.get(i)).copied().unwrap_or(0.0);
        // The sound channels shown: the named one or all.
        let shown: Vec<usize> = if channel.is_empty() || layout == "figure" {
            (0..count).collect()
        } else {
            match self.names.iter().position(|n| n.as_str() == channel) {
                Some(k) => vec![k],
                None => {
                    let names: Vec<&str> = self.names.iter().map(Name::as_str).collect();
                    return Err(CookError::failed(format!(
                        "no channel `{channel}`; the input has {}",
                        names.join(", ")
                    )));
                }
            }
        };
        let first = shown.first().copied().unwrap_or(0);
        let mix = |i: usize| shown.iter().map(|&k| of(k, i)).sum::<f64>() / shown.len().max(1) as f64;
        let wave: &dyn Fn(usize) -> f64 = if layout == "line" { &mix } else { &|i| of(first, i) };
        let start = if cx.bool("steady")? { start_of(wave, keep, length, search) } else { keep - length };
        let part = |k: usize| (start..start + length).map(|i| of(k, i)).collect::<Vec<f64>>();
        let named = |name: &str, samples: Vec<f64>| Name::new(name).map(|name| Channel { name, samples });
        let channels = match layout {
            "line" => {
                let along = |i: usize| i as f64 / (length - 1) as f64 * 2.0 - 1.0;
                vec![
                    named("x", (0..length).map(along).collect())?,
                    named("z", (start..start + length).map(wave).collect())?,
                ]
            }
            "figure" => {
                if count < 2 {
                    cx.warn("the figure needs two sound channels; one draws a slanted line".to_string());
                }
                vec![named("x", part(0))?, named("z", part(1.min(count - 1)))?]
            }
            _ => shown
                .iter()
                .filter_map(|&k| self.names.get(k).map(|n| Channel { name: n.clone(), samples: part(k) }))
                .collect(),
        };
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Chan, Chans::new(rate, channels)?)]))
    }
}
