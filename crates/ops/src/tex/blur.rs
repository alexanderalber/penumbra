//! `tex.blur`: a separable Gaussian, two passes of `blur.wgsl` through an intermediate texture
//! (one pass for a single direction). The pass between stays half floats; only the last one
//! writes the `format` asked for. With a map wired, `blur_map.wgsl` takes their place, a Gaussian
//! whose radius changes from pixel to pixel.

use std::sync::{Arc, LazyLock};

use penumbra_core::{Error, ParamSpec, Unit, Value};
use penumbra_gpu::{Gpu, Pass, PassInput, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, JobStatus, NodeDesc, NodeTypes, Operator,
};

use super::format::FormatPass;
use super::{PassCell, gpu, inputs, waiting};
use crate::on_gpu;

const KIND: &str = "tex.blur";
const SOURCE: &str = include_str!("blur.wgsl");

const MAPPED: &str = "tex.blur map";
const MAPPED_SOURCE: &str = include_str!("blur_map.wgsl");

/// Largest radius in pixels.
const MAX_RADIUS: f64 = 512.0;

/// Distance up to which `blur_map.wgsl` reads pixel by pixel (its `NEAR`). Beyond it reads the
/// picture shrunk along the axis to cells of up to [`CELL`] pixels. So a pixel costs at most about
/// 250 reads of the picture and as many of the radii per direction, and a large blur at 4K stays
/// far from the seconds after which a GPU gives up.
const NEAR: f64 = 64.0;
const CELL: u32 = 8;

const RADII: i64 = 0;
const SHORT: i64 = 1;
const SHORT_RADII: i64 = 2;
const BLUR: i64 = 3;

/// The input with the map.
const MAP: usize = 1;

/// The params that count only with a map.
const MAP_PARAMS: [&str; 2] = ["black_size", "channel"];

fn radius(name: &str, default: f64) -> ParamSpec {
    ParamSpec::float(name, default)
        .clamp(0.0, MAX_RADIUS)
        .range(0.0, 100.0)
        .curve(penumbra_core::Curve::Power(2.0))
        .unit(Unit::Pixels)
}

fn desc() -> NodeDesc {
    NodeDesc::new(KIND, "Softens a picture with a Gaussian blur. Blur in both directions or choose just the horizontal or vertical axis. Wire a `map` to blur some parts more than others, for depth of field or a tilt shift.")
        .param(radius("size", 8.0).doc("Blur radius in pixels (three standard deviations of the Gaussian); below 0.5 leaves the input as it is. With a `map`, the radius where the map is white"))
        .param(radius("black_size", 0.0).applies_when_wired("map").doc("Blur radius where the map is black. A grey map value gives a radius in between"))
        .param(
            super::filters::channel("Channel of the map that sets the radius; colour is read on black (premultiplied)")
                .applies_when_wired("map"),
        )
        .param(
            ParamSpec::choice("direction", &["both", "horizontal", "vertical"])
                .doc("Which way the picture is smeared")
                .choice_doc("both", "in every direction, a round blur")
                .choice_doc("horizontal", "only left and right, as motion across")
                .choice_doc("vertical", "only up and down"),
        )
        .param(
            super::extend("hold")
                .more()
                .doc("What the blur reads beyond the input's edges; hold keeps the edges from darkening"),
        )
        .input("in", DataKind::Tex)
        .input("map", DataKind::Tex)
        .describe_input("map", "How far each part is blurred: black by `black_size`, white by `size`. Any size. Sharp parts do not bleed into blurred ones around them, and where the map jumps the blur ends at a hard edge. A soft map gives a soft change")
        .output("out", DataKind::Tex)
}

/// The pass's params: the node's without `format` (the pipeline's) and those of the map, plus
/// the axis the node sets per pass.
static PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
    let mut params = desc().params;
    params.retain(|p| !MAP_PARAMS.contains(&p.name.as_str()));
    params.push(ParamSpec::vec2("axis", [1.0, 0.0]));
    params
});

/// The params of the passes with a map: besides the node's, the stage, the axis, the radius for
/// black and for white, and the pixels across a cell.
static MAPPED_PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
    let mut params = desc().params;
    params.push(ParamSpec::int("stage", 0));
    params.push(ParamSpec::vec2("axis", [1.0, 0.0]));
    params.push(ParamSpec::vec2("radii", [0.0; 2]));
    params.push(ParamSpec::float("cell", 1.0));
    params
});

fn mapped_pass(gpu: &Gpu) -> Result<Arc<Pass>, Error> {
    gpu.cached_pass(MAPPED, MAPPED_SOURCE, &MAPPED_PARAMS)
}

/// The half-float pass.
pub(super) fn pass(gpu: &Gpu) -> Result<Arc<Pass>, Error> {
    gpu.cached_pass(KIND, SOURCE, &PARAMS)
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(
        FnNodeType::new(desc().param(super::format::param(super::format::DOC)), || {
            Box::new(Blur {
                pass: PassCell::default(),
                last: FormatPass::default(),
                mapped: PassCell::default(),
                mapped_last: FormatPass::default(),
                middle: TexRing::new(),
                out: TexRing::new(),
                radii: TexRing::new(),
                short: Default::default(),
            }) as Box<dyn Operator>
        })
        .warm_up(on_gpu(warm_up)),
    )
}

fn warm_up(gpu: &Gpu) -> Result<(), Error> {
    pass(gpu)?;
    mapped_pass(gpu).map(|_| ())
}

struct Blur {
    /// The half-float pass, for the first of two directions.
    pass: PassCell,
    /// The pass in the format asked for, for the last direction.
    last: FormatPass,
    /// The same two with a map.
    mapped: PassCell,
    mapped_last: FormatPass,
    middle: TexRing,
    out: TexRing,
    /// With a map: the radius per pixel, and per axis the picture and the radii shrunk along it.
    radii: TexRing,
    short: [[TexRing; 2]; 2],
}

/// The axes to blur along: 0 across, 1 down.
fn axes(direction: &str) -> &'static [usize] {
    match direction {
        "horizontal" => &[0],
        "vertical" => &[1],
        _ => &[0, 1],
    }
}

impl Blur {
    fn map_rings(&mut self) -> impl Iterator<Item = &mut TexRing> {
        self.short.iter_mut().flatten().chain([&mut self.radii])
    }

    /// The blur with a map, `None` for one whose source failed: it counts as black.
    fn cook_mapped(
        &mut self,
        cx: &CookContext<'_>,
        gpu: &Gpu,
        src: &Tex,
        map: Option<&Tex>,
    ) -> Result<Tex, CookError> {
        let format = super::format::asked(cx, gpu)?;
        let last = self.mapped_last.get(cx, gpu, MAPPED, MAPPED_SOURCE, &MAPPED_PARAMS, format)?;
        let half = self.mapped.get(gpu, mapped_pass)?;
        let size = |name: &str| -> Result<f64, CookError> {
            let r = cx.float(name)?;
            Ok(if r.is_nan() { 0.0 } else { r.clamp(0.0, MAX_RADIUS) })
        };
        let radii = [size("black_size")?, size("size")?];
        let (w, h) = src.size();
        let render =
            |pass: &Pass, target: &Tex, inputs: &[Option<&Tex>], stage: i64, axis: usize, cell: f64| {
                let param = move |name: &str| match name {
                    "stage" => Some(Value::Int(stage)),
                    "axis" => Some(Value::Vec2(if axis == 0 { [1.0, 0.0] } else { [0.0, 1.0] })),
                    "radii" => Some(Value::Vec2(radii)),
                    "cell" => Some(Value::Float(cell)),
                    _ => cx.param(name).cloned(),
                };
                pass.render(gpu, target, &PassInput { inputs, seconds: 0.0, frame: 0, param: &param })
            };
        let radius = self.radii.next(gpu, w, h, KIND)?;
        render(&half, &radius, &[map], RADII, 0, 1.0)?;
        let wide = radii.iter().any(|r| *r > NEAR);
        let mut current = src.clone();
        let axes = axes(cx.text("direction")?);
        for (axis, rings) in self.short.iter_mut().enumerate() {
            if !axes.contains(&axis) {
                continue;
            }
            let mut short = [None, None];
            let mut cell = 1.0;
            if wide {
                let (sw, sh) = if axis == 0 { (w.div_ceil(CELL), h) } else { (w, h.div_ceil(CELL)) };
                cell = if axis == 0 { f64::from(w) / f64::from(sw) } else { f64::from(h) / f64::from(sh) };
                for ((slot, ring), stage) in short.iter_mut().zip(rings).zip([SHORT, SHORT_RADII]) {
                    let target = ring.next(gpu, sw, sh, KIND)?;
                    render(&half, &target, &[Some(&current), Some(&radius)], stage, axis, cell)?;
                    *slot = Some(target);
                }
            }
            let (pass, ring) =
                if axes.last() == Some(&axis) { (&last, &mut self.out) } else { (&half, &mut self.middle) };
            let target = ring.next_in(gpu, w, h, pass.format(), KIND)?;
            let [picture, radii] = &short;
            let inputs = [Some(&current), Some(&radius), picture.as_ref(), radii.as_ref()];
            render(pass, &target, &inputs, BLUR, axis, cell)?;
            current = target;
        }
        if !wide {
            self.short.iter_mut().flatten().for_each(TexRing::trim);
        }
        Ok(current)
    }
}

impl Operator for Blur {
    fn gpu_bytes(&self) -> u64 {
        let mapped = self.short.iter().flatten().chain([&self.radii]);
        mapped.map(TexRing::bytes).sum::<u64>() + self.middle.bytes() + self.out.bytes()
    }

    fn trim(&mut self) {
        self.middle.trim();
        self.out.trim();
        self.map_rings().for_each(TexRing::trim);
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        if cx.def().inputs.get(MAP).is_some_and(Option::is_some) {
            let src = cx.input_as::<Tex>(0).ok_or_else(|| waiting(cx))?;
            let map = cx.input_as::<Tex>(MAP);
            if map.is_none() && !cx.input_stuck(MAP) {
                return Err(CookError::Pending);
            }
            self.last.rest();
            let out = self.cook_mapped(cx, gpu, src, map)?;
            return Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, out)]));
        }
        self.map_rings().for_each(TexRing::trim);
        self.mapped_last.rest();
        let format = super::format::asked(cx, gpu)?;
        let last = self.last.get(cx, gpu, KIND, SOURCE, &PARAMS, format)?;
        let inputs = inputs(cx);
        let src = inputs.first().copied().flatten().ok_or_else(|| waiting(cx))?;
        let (w, h) = src.size();
        let axes = axes(cx.text("direction")?);
        let mut current = src.clone();
        for (i, axis) in axes.iter().enumerate() {
            let (pass, ring) = if i + 1 == axes.len() {
                (last.clone(), &mut self.out)
            } else {
                (self.pass.get(gpu, pass)?, &mut self.middle)
            };
            let target = ring.next_in(gpu, w, h, pass.format(), KIND)?;
            let axis = if *axis == 0 { [1.0, 0.0] } else { [0.0, 1.0] };
            let param = move |name: &str| {
                if name == "axis" { Some(Value::Vec2(axis)) } else { cx.param(name).cloned() }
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
        self.last.job_status().or_else(|| self.mapped_last.job_status())
    }
}
