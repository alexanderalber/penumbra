//! `tex.erode` and `tex.dilate`: a minimum or maximum over a rectangle or an ellipse. The
//! rectangle is separable, so two passes of `erode_dilate.wgsl` through an intermediate texture
//! (one pass when one side of the size is 0). The ellipse is not: one pass of
//! `erode_dilate_round.wgsl`, and one before it from [`RUNS_FROM`] on that gathers runs of pixels.
//! The pass between stays half floats; only the last one writes the `format` asked for.

use std::sync::{Arc, LazyLock};

use penumbra_core::{Error, ParamSpec, Unit, Value};
use penumbra_gpu::{Gpu, Pass, PassInput, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, JobStatus, NodeDesc, NodeTypes, Operator,
};

use super::format::FormatPass;
use super::{PassCell, gpu, inputs, waiting};
use crate::on_gpu;

const ERODE: &str = "tex.erode";
const DILATE: &str = "tex.dilate";
const SOURCE: &str = include_str!("erode_dilate.wgsl");

const ROUND: &str = include_str!("erode_dilate_round.wgsl");

/// Largest radius in pixels, on either axis.
const MAX_RADIUS: f64 = 256.0;

/// Largest radius of the round shape. Its cost grows with the radius and is several times the box's,
/// and a pass that runs for seconds loses the GPU: this stays far from it at 4K on a GPU ten
/// times slower than a fast desktop one.
const MAX_ROUND: f64 = 64.0;

/// Radius from which the round shape gathers runs of pixels first. A smaller circle has few enough
/// pixels to read one by one.
const RUNS_FROM: f64 = 8.0;

/// How many pixels a run of the round shape has, 1 for no runs, at `size` in a picture `w` wide.
/// Half the radius balances the reads per row against the rows too short for a run. An ellipse
/// narrower than [`RUNS_FROM`] gets runs once it is so high that it has as many pixels as that
/// circle: it has many rows.
fn run(size: [f64; 2], w: u32) -> u32 {
    let [across, down] = size;
    let many = across >= 2.0 && across * down >= RUNS_FROM * RUNS_FROM;
    if across < RUNS_FROM && !many {
        return 1;
    }
    // Nothing wider than the picture: a run has to fit into it.
    ((across / 2.0) as u32).max(2).min(w.max(1))
}

fn desc(kind: &str) -> NodeDesc {
    let (summary, size_doc, extend_doc) = if kind == DILATE {
        (
            "Expands bright areas in a picture. Use it to thicken lines or fill small holes in a mask. Each channel takes the highest value among nearby pixels.",
            "How far bright parts grow, in pixels across and down, at most 256 (64 when round): each pixel takes the largest value within this distance. 0 on one side leaves that direction as it is. A fraction such as 1.5 takes the outermost pixel in by half",
            "What the dilate reads beyond the input's edges; hold keeps the edges as they are",
        )
    } else {
        (
            "Shrinks bright areas in a picture. Use it to thin lines or remove specks from a mask. Each channel takes the lowest value among nearby pixels.",
            "How far bright parts shrink, in pixels across and down, at most 256 (64 when round): each pixel takes the smallest value within this distance. 0 on one side leaves that direction as it is. A fraction such as 1.5 takes the outermost pixel in by half",
            "What the erode reads beyond the input's edges; hold keeps shapes that touch the edge from shrinking away from it",
        )
    };
    NodeDesc::new(kind, summary)
        .param(
            ParamSpec::vec2("size", [2.0, 2.0])
                .clamp(0.0, MAX_RADIUS)
                .range(0.0, 32.0)
                .unit(Unit::Pixels)
                .doc(size_doc),
        )
        .param(
            ParamSpec::choice("shape", &["box", "round"])
                .doc("The form of the area each pixel looks at. It shows at corners and around small dots")
                .choice_doc("box", "a rectangle: corners stay square, a dot becomes a square. The fastest")
                .choice_doc("round", "a circle, or an ellipse with two different values in `size`: equally far in every direction. At most 64 pixels, and slower the larger the size. For more, put two nodes in a row: their sizes add up"),
        )
        .param(super::extend("hold").more().doc(extend_doc))
        .input("in", DataKind::Tex)
        .output("out", DataKind::Tex)
}

/// The pass's params: the node's without `format` (the pipeline's), plus the axis and the
/// direction the node sets per pass. Both kinds share one pass.
static PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
    let mut params = desc(ERODE).params;
    params.push(ParamSpec::vec2("axis", [1.0, 0.0]));
    params.push(ParamSpec::float("radius", 0.0));
    params.push(ParamSpec::float("grow", 0.0));
    params
});

/// The params of the round shape's passes.
static ROUND_PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
    let mut params = desc(ERODE).params;
    params.push(ParamSpec::int("stage", 1));
    params.push(ParamSpec::vec2("radius", [0.0; 2]));
    params.push(ParamSpec::int("run", 1));
    params.push(ParamSpec::float("grow", 0.0));
    params
});

/// The half-float pass of the round shape.
fn round_pass(gpu: &Gpu) -> Result<Arc<Pass>, Error> {
    gpu.cached_pass("tex.erode round", ROUND, &ROUND_PARAMS)
}

/// The half-float pass of the box.
fn pass(gpu: &Gpu) -> Result<Arc<Pass>, Error> {
    gpu.cached_pass(ERODE, SOURCE, &PARAMS)
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    for kind in [ERODE, DILATE] {
        types.register(
            FnNodeType::new(desc(kind).param(super::format::param(super::format::DOC)), move || {
                Box::new(Morph {
                    kind,
                    pass: PassCell::default(),
                    last: FormatPass::default(),
                    round: PassCell::default(),
                    round_last: FormatPass::default(),
                    middle: TexRing::new(),
                    out: TexRing::new(),
                }) as Box<dyn Operator>
            })
            .warm_up(on_gpu(warm_up)),
        )?;
    }
    Ok(())
}

fn warm_up(gpu: &Gpu) -> Result<(), Error> {
    pass(gpu)?;
    round_pass(gpu).map(|_| ())
}

struct Morph {
    /// [`ERODE`] or [`DILATE`].
    kind: &'static str,
    /// The half-float pass, for the first of two directions.
    pass: PassCell,
    /// The pass in the format asked for, for the last direction.
    last: FormatPass,
    /// The same two for the round shape.
    round: PassCell,
    round_last: FormatPass,
    middle: TexRing,
    out: TexRing,
}

impl Morph {
    /// The round shape: `size` still as the param gives it.
    fn cook_round(
        &mut self,
        cx: &CookContext<'_>,
        gpu: &Gpu,
        src: &Tex,
        size: [f64; 2],
    ) -> Result<Tex, CookError> {
        if size.iter().any(|r| *r > MAX_ROUND) {
            cx.warn(format!(
                "shape round goes up to size {MAX_ROUND} and is held there; two nodes in a row add up, and shape box goes up to {MAX_RADIUS}"
            ));
        }
        let size = size.map(|r| r.min(MAX_ROUND));
        let format = super::format::asked(cx, gpu)?;
        let last = self.round_last.get(cx, gpu, "tex.erode round", ROUND, &ROUND_PARAMS, format)?;
        let (w, h) = src.size();
        let run = run(size, w);
        let grow = if self.kind == DILATE { 1.0 } else { 0.0 };
        let param = |stage: i64| {
            move |name: &str| match name {
                "stage" => Some(Value::Int(stage)),
                "radius" => Some(Value::Vec2(size)),
                "run" => Some(Value::Int(i64::from(run))),
                "grow" => Some(Value::Float(grow)),
                _ => cx.param(name).cloned(),
            }
        };
        let mut runs = src.clone();
        if run > 1 {
            let pass = self.round.get(gpu, round_pass)?;
            runs = self.middle.next_in(gpu, w, h, pass.format(), self.kind)?;
            let inputs = [Some(src)];
            pass.render(
                gpu,
                &runs,
                &PassInput { inputs: &inputs, seconds: 0.0, frame: 0, param: &param(0) },
            )?;
        }
        let target = self.out.next_in(gpu, w, h, last.format(), self.kind)?;
        let inputs = [Some(src), Some(&runs)];
        last.render(gpu, &target, &PassInput { inputs: &inputs, seconds: 0.0, frame: 0, param: &param(1) })?;
        Ok(target)
    }
}

impl Operator for Morph {
    fn gpu_bytes(&self) -> u64 {
        self.middle.bytes() + self.out.bytes()
    }

    fn trim(&mut self) {
        self.middle.trim();
        self.out.trim();
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        let inputs = inputs(cx);
        let src = inputs.first().copied().flatten().ok_or_else(|| waiting(cx))?;
        let (w, h) = src.size();
        let size = match cx.param("size") {
            Some(Value::Vec2(s)) => *s,
            _ => [0.0; 2],
        };
        let radius = |r: f64| if r.is_nan() { 0.0 } else { r.clamp(0.0, MAX_RADIUS) };
        if cx.text("shape")? == "round" {
            self.last.rest();
            let out = self.cook_round(cx, gpu, src, size.map(radius))?;
            return Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, out)]));
        }
        self.round_last.rest();
        let format = super::format::asked(cx, gpu)?;
        let last = self.last.get(cx, gpu, ERODE, SOURCE, &PARAMS, format)?;
        let mut passes: Vec<([f64; 2], f64)> = Vec::with_capacity(2);
        for (axis, r) in [([1.0, 0.0], radius(size[0])), ([0.0, 1.0], radius(size[1]))] {
            if r > 0.0 {
                passes.push((axis, r));
            }
        }
        // A size of 0 still renders once, a copy, so the output is a texture of this node.
        if passes.is_empty() {
            passes.push(([0.0, 0.0], 0.0));
        }
        let grow = if self.kind == DILATE { 1.0 } else { 0.0 };
        let mut current = src.clone();
        for (i, &(axis, radius)) in passes.iter().enumerate() {
            let (pass, ring) = if i + 1 == passes.len() {
                (last.clone(), &mut self.out)
            } else {
                (self.pass.get(gpu, pass)?, &mut self.middle)
            };
            let target = ring.next_in(gpu, w, h, pass.format(), self.kind)?;
            let param = move |name: &str| match name {
                "axis" => Some(Value::Vec2(axis)),
                "radius" => Some(Value::Float(radius)),
                "grow" => Some(Value::Float(grow)),
                _ => cx.param(name).cloned(),
            };
            pass.render(
                gpu,
                &target,
                &PassInput { inputs: &[Some(&current)], seconds: 0.0, frame: 0, param: &param },
            )?;
            current = target;
        }
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, current)]))
    }

    fn job_status(&self) -> Option<JobStatus> {
        self.last.job_status().or_else(|| self.round_last.job_status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reads of a pixel in the middle of a large picture, as `erode_dilate_round.wgsl` makes them.
    fn reads(size: [f64; 2]) -> f64 {
        let run = f64::from(run(size, 1920));
        let row = |half: f64| {
            let pixels = 2.0 * half.floor() + 1.0;
            let whole = if pixels >= run { (pixels / run).ceil() } else { pixels };
            whole + if half > half.floor() { 2.0 } else { 0.0 }
        };
        let [rx, ry] = size;
        let rows: f64 = (1..=ry.ceil() as i64)
            .map(|k| ((rx + 0.5) * (1.0 - (k as f64 / (ry + 0.5)).powi(2)).max(0.0).sqrt() - 0.5).max(0.0))
            .map(|half| 2.0 * row(half))
            .sum();
        rows + row(rx) + if run > 1.0 { run } else { 0.0 }
    }

    #[test]
    fn no_round_size_costs_much_more_than_the_largest_circle() {
        let circle = reads([MAX_ROUND; 2]);
        for across in 0..=256 {
            for down in 0..=64 {
                let size = [f64::from(across) / 4.0 - 0.01, f64::from(down)].map(|v| v.max(0.0));
                assert!(reads(size) < 1.25 * circle, "{size:?}: {}, the circle {circle}", reads(size));
            }
        }
    }
}
