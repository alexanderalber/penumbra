//! `tex.bloom`: bright parts glow beyond their edges (`bloom.wgsl`). The bright parts are halved
//! again and again, each level a blur twice as wide as the one before, and the levels are summed
//! on the way back up. The glow's width sets the weight of every level, so it stays as wide as
//! asked for however many levels the picture's size needs.
//!
//! With `smooth` the glow follows the picture over time. Only then does the node keep a picture
//! from one frame to the next.

use std::sync::{Arc, LazyLock};

use penumbra_core::{Curve, Error, ParamSpec, Tick, Unit, Value};
use penumbra_gpu::{FLOAT_FORMAT, FORMAT, Gpu, Pass, PassInput, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, JobStatus, NodeDesc, NodeTypes, Operator,
};

use super::format::FormatPass;
use super::{PassCell, gpu, waiting};
use crate::on_gpu;

const KIND: &str = "tex.bloom";
const SOURCE: &str = concat!(include_str!("bloom.wgsl"), include_str!("soft_limit.wgsl"));

const BRIGHT: i64 = 0;
const DOWN: i64 = 1;
const UP: i64 = 2;
const SMOOTH: i64 = 3;
const RESULT: i64 = 4;

/// Most levels: enough for a glow as wide as the largest picture.
const MAX_LEVELS: usize = 14;
/// How many levels up to the widest make the glow: the narrowest is a 32nd as wide.
const OCTAVES: f64 = 6.0;
/// A gap in time longer than this, in seconds, is a seek or a node nobody looked at, and the glow
/// starts over.
const GAP: f64 = 1.0;

fn desc() -> NodeDesc {
    NodeDesc::new(
        KIND,
        "Makes bright parts of a picture glow beyond their edges, as lamps do in a camera. Use it on lights, neon, text and sparks.",
    )
    .stateful()
    .param(
        ParamSpec::float("threshold", 0.5)
            .range(0.0, 2.0)
            .doc("Brightness from which a pixel begins to glow, by its brightest channel. 1 is white. Lower it for a picture that hardly glows. Raise it above 1 to let only lamps brighter than white glow"),
    )
    .param(
        ParamSpec::float("soft", 0.5)
            .clamp(0.0, 1000.0)
            .range(0.0, 1.0)
            .doc("Width of a soft ramp above the threshold: a pixel this much brighter glows in full. A light that slowly gets brighter then starts to glow without a jump. 0 is a hard threshold"),
    )
    .param(
        ParamSpec::float("size", 0.2)
            .clamp(0.0, 1.0)
            .curve(Curve::Power(2.0))
            .doc("How far the glow reaches, as a share of the picture's longer side. It looks the same at any resolution. The smallest glow reaches about 5 pixels"),
    )
    .param(
        ParamSpec::float("strength", 1.0)
            .clamp(0.0, 1000.0)
            .range(0.0, 4.0)
            .doc("Brightness of the glow. 0 gives the picture back unchanged"),
    )
    .param(ParamSpec::color("color", [1.0; 4]).doc("Tint of the glow. White keeps the colours of the lights"))
    .param(
        ParamSpec::float("smooth", 0.0)
            .clamp(0.0, 60.0)
            .range(0.0, 2.0)
            .curve(Curve::Power(2.0))
            .unit(Unit::Seconds)
            .special(0.0, "off")
            .doc("Time in which the glow covers 63 % of a change. It calms a flickering glow, and moving lights leave a trail of light. A seek starts over"),
    )
    .param(
        ParamSpec::choice("mode", &["screen", "add", "glow"])
            .doc("How the glow goes onto the picture")
            .choice_doc("screen", "it brightens what is darker than white and adds nothing to white, so bright parts keep their drawing and the glow itself never passes 1")
            .choice_doc("add", "the light is summed, and bright parts can pass 1. A tex.limit with mode `soft` behind it brings them back")
            .choice_doc("glow", "the glow alone on transparent, to lay over something else"),
    )
    .input("in", DataKind::Tex)
    .output("out", DataKind::Tex)
}

/// The passes' params: those of the node that they read, plus what the node sets. `smooth` could
/// not be among them, it is a reserved word in WGSL.
static PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
    let mut params = desc().params;
    params.retain(|p| ["threshold", "soft", "mode"].contains(&p.name.as_str()));
    params.push(ParamSpec::int("stage", 0));
    params.push(ParamSpec::vec2("weights", [0.0; 2]));
    params.push(ParamSpec::float("keep", 0.0));
    params.push(ParamSpec::vec3("gain", [0.0; 3]));
    params
});

/// The half-float pass.
fn pass(gpu: &Gpu) -> Result<Arc<Pass>, Error> {
    gpu.cached_pass(KIND, SOURCE, &PARAMS)
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(
        FnNodeType::new(desc().param(super::format::param(super::format::DOC)), || {
            Box::new(Bloom::default()) as Box<dyn Operator>
        })
        .warm_up(on_gpu(|gpu| pass(gpu).map(|_| ()))),
    )
}

/// The standard deviation of level `i` (from 1) in pixels of the picture: each halving adds a
/// variance of 5/4 of a pixel of the finer level, and so does each way back up.
fn deviation(i: usize) -> f64 {
    let i = i32::try_from(i).unwrap_or(i32::MAX);
    (2.5 / 3.0 * (4f64.powi(i) - 1.0)).sqrt()
}

/// The share of each level, the finest first, for a glow that reaches `radius` pixels (three
/// standard deviations of its widest level, as in `tex.blur`). They add up to 1, so the glow over
/// an even bright area is as bright as the area. Levels come and go gradually as the radius grows.
/// What belongs to levels finer than a pixel goes to the finest, so a small picture glows as a
/// large one does.
/// Every level gives the same light, and as that spreads over four times the area from one level
/// to the next, the glow falls off with the square of the distance, as glare does.
fn shares(radius: f64) -> Vec<f64> {
    let widest = (radius / 3.0).max(1e-6);
    let share = |deviation: f64| {
        let x = (widest / deviation).log2();
        (1.0 + x).clamp(0.0, 1.0) * (OCTAVES - x).clamp(0.0, 1.0)
    };
    let mut shares: Vec<f64> = (1..=MAX_LEVELS).map(|i| share(deviation(i))).collect();
    if let Some(finest) = shares.first_mut() {
        *finest += (1..=OCTAVES as i32).map(|i| share(deviation(1) * 0.5f64.powi(i))).sum::<f64>();
    }
    while shares.len() > 1 && shares.last().is_some_and(|w| *w <= 0.0) {
        shares.pop();
    }
    let sum: f64 = shares.iter().sum();
    if sum > 0.0 {
        shares.iter_mut().for_each(|w| *w /= sum);
        shares
    } else {
        vec![1.0]
    }
}

/// The size of the level after one of `side` pixels, and how many of its pixels count for the
/// next: all but the first two, which lie before the picture. Light from the edges reaches those
/// and the last, and none further.
fn halved(side: u32) -> (u32, u32) {
    let counted = side.saturating_sub(1) / 2 + 2;
    (counted + 2, counted)
}

/// The glow so far and when it was made.
#[derive(Clone)]
struct State {
    glow: Tex,
    at: Tick,
}

#[derive(Default)]
struct Bloom {
    /// The half-float pass, for all stages but the result.
    pass: PassCell,
    /// The pass in the format asked for, for the result.
    last: FormatPass,
    /// The pass in 32-bit floats, for the glow that is kept: half floats would stop short of a
    /// change slower than their steps.
    keeping: FormatPass,
    /// Per level: the halved picture, and the sum with the wider ones.
    levels: Vec<[TexRing; 2]>,
    kept: TexRing,
    out: TexRing,
    /// With `smooth`: the glow shown, and the one of the frame before, from which the same frame
    /// is worked out again.
    state: Option<State>,
    before: Option<State>,
}

impl Bloom {
    /// The glow of `src`, half its size with a border.
    fn glow(&mut self, cx: &CookContext<'_>, gpu: &Gpu, src: &Tex, shares: &[f64]) -> Result<Tex, CookError> {
        let pass = self.pass.get(gpu, pass)?;
        let render = |target: &Tex, stage: i64, weights: [f64; 2], inputs: &[Option<&Tex>]| {
            let param = move |name: &str| match name {
                "stage" => Some(Value::Int(stage)),
                "weights" => Some(Value::Vec2(weights)),
                "threshold" | "soft" => Some(Value::Float(finite(cx, name))),
                _ => cx.param(name).cloned(),
            };
            pass.render(gpu, target, &PassInput { inputs, seconds: 0.0, frame: 0, param: &param })
        };
        self.levels.resize_with(shares.len(), Default::default);
        let (mut w, mut h) = src.size();
        let mut halves: Vec<Tex> = Vec::with_capacity(shares.len());
        for [ring, _] in &mut self.levels {
            let (across, down);
            (across, w) = halved(w);
            (down, h) = halved(h);
            let target = ring.next(gpu, across, down, KIND)?;
            match halves.last() {
                None => render(&target, BRIGHT, [0.0; 2], &[Some(src)])?,
                Some(finer) => render(&target, DOWN, [0.0; 2], &[Some(finer)])?,
            }
            halves.push(target);
        }
        let mut sum: Option<(Tex, f64)> = None;
        for ((half, share), [_, ring]) in halves.iter().zip(shares).zip(&mut self.levels).rev() {
            sum = Some(match sum {
                None => (half.clone(), *share),
                Some((wider, weight)) => {
                    let (across, down) = half.size();
                    let target = ring.next(gpu, across, down, KIND)?;
                    render(&target, UP, [*share, weight], &[Some(half), Some(&wider)])?;
                    (target, 1.0)
                }
            });
        }
        sum.map(|(glow, _)| glow).ok_or_else(|| CookError::failed("no glow"))
    }

    /// `glow` after the glow so far, which fades by 63 % in `time` seconds.
    fn smoothed(&mut self, cx: &CookContext<'_>, gpu: &Gpu, glow: Tex, time: f64) -> Result<Tex, CookError> {
        let now = cx.time().tick;
        // The same frame again starts from the frame before it, so it counts once.
        let from = match self.state.take() {
            Some(s) if s.at == now => self.before.take(),
            s => s,
        };
        let gap = GAP.max(4.0 / cx.rate().as_f64());
        let since = |s: &State| Tick(now.0.saturating_sub(s.at.0)).seconds();
        self.before = from.filter(|s| s.glow.size() == glow.size() && since(s) > 0.0 && since(s) <= gap);
        let glow = match &self.before {
            None => {
                self.keeping.rest();
                glow
            }
            Some(before) => {
                let keep = (-since(before) / time).exp();
                let format = if gpu.float_targets() { FLOAT_FORMAT } else { FORMAT };
                let pass = self.keeping.get(cx, gpu, KIND, SOURCE, &PARAMS, format)?;
                let (w, h) = glow.size();
                let target = self.kept.next_in(gpu, w, h, pass.format(), KIND)?;
                let param = |name: &str| match name {
                    "stage" => Some(Value::Int(SMOOTH)),
                    "keep" => Some(Value::Float(keep)),
                    _ => cx.param(name).cloned(),
                };
                let inputs = [Some(&glow), Some(&before.glow)];
                pass.render(
                    gpu,
                    &target,
                    &PassInput { inputs: &inputs, seconds: 0.0, frame: 0, param: &param },
                )?;
                target
            }
        };
        self.state = Some(State { glow: glow.clone(), at: now });
        Ok(glow)
    }

    fn forget(&mut self) {
        self.state = None;
        self.before = None;
        self.kept.trim();
        self.keeping.rest();
    }
}

/// The param, 0 where it is no finite number.
fn finite(cx: &CookContext<'_>, name: &str) -> f64 {
    cx.float(name).ok().filter(|v| v.is_finite()).unwrap_or(0.0)
}

impl Operator for Bloom {
    fn gpu_bytes(&self) -> u64 {
        let states = [&self.state, &self.before].into_iter().flatten().map(|s| &s.glow);
        let rings = self.levels.iter().flatten().chain([&self.kept, &self.out]);
        penumbra_gpu::unique_bytes(rings.flat_map(TexRing::iter).chain(states))
    }

    fn trim(&mut self) {
        self.levels.iter_mut().flatten().chain([&mut self.kept, &mut self.out]).for_each(TexRing::trim);
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        let src = cx.input_as::<Tex>(0).ok_or_else(|| waiting(cx))?;
        let (w, h) = src.size();
        let strength = finite(cx, "strength");
        let gain = match cx.param("color") {
            Some(Value::Vec4([r, g, b, a])) => [r, g, b].map(|c| {
                let gain = c * a * strength;
                if gain.is_finite() { gain.clamp(0.0, 1e6) } else { 0.0 }
            }),
            _ => [strength; 3],
        };
        let time = finite(cx, "smooth");
        // The glow goes on over time while it does not show, to be right when it does again.
        let glow = if gain == [0.0; 3] && time <= 0.0 {
            None
        } else {
            let shares = shares(finite(cx, "size") * f64::from(w.max(h)));
            Some(self.glow(cx, gpu, src, &shares)?)
        };
        let glow = match glow {
            Some(glow) if time > 0.0 => Some(self.smoothed(cx, gpu, glow, time)?),
            glow => {
                self.forget();
                glow
            }
        };
        let format = super::format::asked(cx, gpu)?;
        let pass = self.last.get(cx, gpu, KIND, SOURCE, &PARAMS, format)?;
        let target = self.out.next_in(gpu, w, h, pass.format(), KIND)?;
        let param = |name: &str| match name {
            "stage" => Some(Value::Int(RESULT)),
            "gain" => Some(Value::Vec3(gain)),
            _ => cx.param(name).cloned(),
        };
        let inputs = [Some(src), glow.as_ref()];
        pass.render(gpu, &target, &PassInput { inputs: &inputs, seconds: 0.0, frame: 0, param: &param })?;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }

    fn time_dependent(&self) -> Option<bool> {
        Some(self.state.is_some())
    }

    fn job_status(&self) -> Option<JobStatus> {
        self.last.job_status().or_else(|| self.keeping.job_status())
    }
}
