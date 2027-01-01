//! `tex` nodes: 2D textures on the GPU.
//!
//! Every node renders one fullscreen pass ([`penumbra_gpu::Pass`]); the built-ins are WGSL
//! files in this directory with their parameters declared here, the shader node reads both from
//! a file in the project. The data on a `tex` connection is a [`Tex`]: linear light,
//! premultiplied alpha, origin top left. Without a GPU (headless tools, tests of other crates)
//! these nodes fail with a clear error instead of producing anything.

mod blend_weight;
pub mod blob_track;
mod bloom;
mod blur;
mod cache;
mod contour;
mod convert;
mod cube;
mod denoise;
mod erode_dilate;
pub mod face_content;
mod filters;
mod flow;
pub(crate) mod fluid;
pub(crate) mod format;
mod image_file;
mod layer;
pub(crate) mod liquid;
pub(crate) mod liquid_emitter;
mod lookup;
pub mod mapper;
mod math;
pub(crate) mod meters_picture;
pub mod ndi_in;
mod optical_flow;
mod primitive;
mod ramp;
pub mod render;
mod render_volume;
pub mod scan;
mod scan_pattern;
mod scatter;
pub mod screen_in;
mod sequence;
mod shader;
mod shape_content;
pub mod shapes;
pub mod spout_in;
pub mod surface_mapper;
mod text;
mod time_machine;
pub mod video_file;
pub mod video_in;

pub(crate) use flow::switch_position;
pub use ndi_in::NDI_IN;
pub use screen_in::SCREEN_IN;
pub use spout_in::SPOUT_IN;
pub use text::{DEFAULT_FONT, TEXT, families as font_families};
pub use video_file::VIDEO_FILE;
pub use video_in::VIDEO_IN;

use std::sync::Arc;

use penumbra_core::{Curve, Error, ParamSpec, Unit, Value};
use penumbra_gpu::{Gpu, Pass, PassInput, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, Density, FnNodeType, JobStatus, NodeDef, NodeDesc,
    NodeTypes, Operator,
};

use crate::{gpu, on_gpu, waiting};

/// Largest width or height a resolution parameter accepts; the device may allow less.
pub const MAX_SIDE: f64 = 16384.0;

/// How a built-in node picks its resolution (fixed).
#[derive(Clone, Copy)]
enum Size {
    /// The `width` and `height` parameters.
    Params,
    /// The first connected input's.
    Input,
    /// The `width` and `height` parameters, once an input is there (a fit).
    Own,
    /// From the params and the first connected input's size (a flop, a resize).
    Custom(SizeFn),
}

/// A resolution from the params and the input's resolution.
type SizeFn = fn(&CookContext<'_>, (u32, u32)) -> Result<(u32, u32), CookError>;

/// Edge modes of `extend` params, in the order `pn_extend` numbers them.
const EXTEND: [&str; 4] = ["hold", "zero", "repeat", "mirror"];

/// An `extend` param ([`EXTEND`]) with `default` chosen: what a node fetches from beyond its
/// input's edges.
fn extend(default: &str) -> ParamSpec {
    let mut spec = ParamSpec::choice("extend", &EXTEND)
        .doc("What shows where the picture is fetched from beyond the input's edges")
        .choice_doc("hold", "the edge pixels continue outwards")
        .choice_doc("zero", "transparent black")
        .choice_doc("repeat", "the input again, tiled")
        .choice_doc("mirror", "the input again, mirrored, so the copies meet at the edges");
    spec.default = Value::Text(default.to_string());
    spec
}

/// How a scaling node fetches the input, in the order `pn_resample` numbers its modes.
fn sampling() -> ParamSpec {
    ParamSpec::choice("sampling", &["linear", "cubic", "nearest"])
        .doc("How pixels are computed from the input when it is scaled")
        .choice_doc("linear", "soft and even: blends neighbours growing, averages shrinking")
        .choice_doc(
            "cubic",
            "sharper: edges stay crisp growing and shrinking, with a faint halo at hard ones",
        )
        .choice_doc("nearest", "each pixel takes one input pixel: blocky growing, flickers shrinking")
}

/// A built-in pass node.
struct Builtin {
    desc: NodeDesc,
    source: &'static str,
    size: Size,
    /// Whether an instance reads the clock, from its parameters (`None`: never).
    animated: Option<fn(&CookContext<'_>) -> bool>,
    /// How the inputs relate to the output ([`Operator::density`]).
    density: DensityFn,
    /// A fold: the first two inputs go through the shader, then the result and each further
    /// connected input in turn (`tex.composite`'s layers).
    fold: bool,
}

/// [`Operator::density`] of a built-in: from the params, the input's index and the sizes of
/// the last cook.
type DensityFn = fn(&NodeDef, &NodeDesc, usize, Option<Sizes>) -> Density;

/// The first input's size and the output's, as last cooked.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sizes {
    input: (u32, u32),
    output: (u32, u32),
}

/// The same frame for every input.
fn same(_: &NodeDef, _: &NodeDesc, _: usize, _: Option<Sizes>) -> Density {
    Density::SAME
}

fn builtins() -> Vec<Builtin> {
    let mut all = core_builtins();
    all.extend(filters::builtins());
    all.push(shape_content::builtin());
    all.push(primitive::builtin());
    all.push(scan_pattern::builtin());
    all
}

fn core_builtins() -> Vec<Builtin> {
    vec![
        Builtin {
            desc: sized(NodeDesc::new("tex.constant", "Fills a picture with one solid colour. Use it as a background or start with a black frame."))
                .param(
                    ParamSpec::color("color", [0.0, 0.0, 0.0, 1.0])
                        .doc("The colour, linear RGBA with straight alpha; above 1 is brighter than white"),
                ),
            source: include_str!("constant.wgsl"),
            size: Size::Params,
            animated: None,
            density: same,
            fold: false,
        },
        Builtin {
            desc: sized(NodeDesc::new(
                "tex.noise",
                "Generates still or animated noise. Use cloudy or grainy patterns as textures, masks or displacement maps.",
            ))
            .param(
                ParamSpec::choice("basis", &["gradient", "value", "random"])
                    .doc("The kind of noise")
                    .choice_doc("gradient", "smooth, round blobs (Perlin-like)")
                    .choice_doc("value", "blockier, with a visible grid of cells")
                    .choice_doc("random", "every pixel on its own, like the static of an old TV"),
            )
            .param(
                ParamSpec::bool("every_frame", false)
                    .applies_when("basis", &["random"])
                    .doc("Draws a new picture every frame; off keeps one still picture"),
            )
            .param(
                ParamSpec::int("seed", 0)
                    .range(0.0, 100.0)
                    .doc("Picks another noise of the same look; each number gives the same picture every time"),
            )
            .param(
                ParamSpec::float("frequency", 4.0)
                    .range(0.1, 100.0)
                    .curve(Curve::Log)
                    .applies_when("basis", &["gradient", "value"])
                    .doc("Size of the pattern: noise cells per image height; higher is finer"),
            )
            .param(
                ParamSpec::int("octaves", 3)
                    .clamp(1.0, 8.0)
                    .applies_when("basis", &["gradient", "value"])
                    .doc("Layers of ever finer noise added up (fractal detail); 1 is smooth blobs only"),
            )
            .param(
                ParamSpec::float("roughness", 0.5)
                    .range(0.0, 1.0)
                    .applies_when("basis", &["gradient", "value"])
                    .doc("Strength of each octave relative to the one before; higher gives more fine grain"),
            )
            .param(
                ParamSpec::float("lacunarity", 2.0)
                    .range(1.0, 4.0)
                    .more()
                    .applies_when("basis", &["gradient", "value"])
                    .doc("How much finer each octave is than the one before (2: twice the cells)"),
            )
            .param(
                ParamSpec::float("amplitude", 0.5)
                    .range(0.0, 2.0)
                    .doc("Contrast: the noise (about -1 to 1) is multiplied by this, then offset is added"),
            )
            .param(
                ParamSpec::float("offset", 0.5)
                    .range(-1.0, 1.0)
                    .doc("Added after amplitude: the mean grey. With 0.5 and 0.5 the values span about 0 to 1"),
            )
            .param(
                ParamSpec::float("speed", 0.0)
                    .range(0.0, 4.0)
                    .applies_when("basis", &["gradient", "value"])
                    .doc("How fast the pattern morphs, in cells per second; 0 is still. The noise moves through a third dimension, so the picture does not slide"),
            )
            .param(
                ParamSpec::vec3("translate", [0.0; 3])
                    .more()
                    .applies_when("basis", &["gradient", "value"])
                    .doc("Position in the noise, in cells: x and y slide the picture, z morphs it as speed does"),
            )
            .param(ParamSpec::bool("color", false).doc("Three independent channels instead of grey"))
            .param(
                ParamSpec::float("alpha", 1.0)
                    .clamp(0.0, 1.0)
                    .more()
                    .doc("Opacity of the whole picture; below 1, what lies under it in a composite shows through"),
            ),
            source: include_str!("noise.wgsl"),
            size: Size::Params,
            animated: Some(|cx| {
                if cx.text("basis").is_ok_and(|b| b == "random") {
                    cx.bool("every_frame").unwrap_or(false)
                } else {
                    cx.float("speed").is_ok_and(|s| s != 0.0)
                }
            }),
            density: same,
            fold: false,
        },
        Builtin {
            desc: NodeDesc::new(
                "tex.transform",
                "Moves, turns and scales a picture within its own frame",
            )
            .param(
                ParamSpec::vec2("translate", [0.0; 2])
                    .range(-1.0, 1.0)
                    .doc("Shift in image sizes: 1 moves by the whole width or height; positive y moves down"),
            )
            .param(
                ParamSpec::float("rotate", 0.0)
                    .range(-180.0, 180.0)
                    .unit(Unit::Degrees)
                    .doc("Turn around the pivot, counter-clockwise on screen"),
            )
            .param(
                ParamSpec::vec2("scale", [1.0; 2])
                    .range(0.0, 4.0)
                    .doc("Size across and down, around the pivot: 1 keeps it, 2 doubles it, negative mirrors"),
            )
            .param(
                ParamSpec::vec2("pivot", [0.5; 2])
                    .range(0.0, 1.0)
                    .more()
                    .doc("The point rotate and scale turn and grow around, in image sizes: 0, 0 is the top left, 0.5, 0.5 the centre"),
            )
            .param(crate::geo::order_param("picture", "the pivot", "screen"))
            .param(extend("hold"))
            .input("in", DataKind::Tex)
            .output("out", DataKind::Tex),
            source: include_str!("transform.wgsl"),
            size: Size::Input,
            animated: None,
            density: transform_density,
            fold: false,
        },
        Builtin {
            desc: NodeDesc::new("tex.level", "Adjusts brightness, contrast and gamma. Set the black and white points, invert the colours or lower `opacity` to fade the picture out.")
                .param(
                    ParamSpec::choice("mode", &["channels", "luminance"])
                        .doc("What the steps work on, from black to invert")
                        .choice_doc("channels", "red, green and blue each by itself: contrast also raises the saturation, and a strong change shifts the hue")
                        .choice_doc("luminance", "the brightness, and the colour is scaled with it: hue and saturation stay. invert makes bright parts dark and keeps their colour. A strong colour made bright can go above 1, and negative values count as 0"),
                )
                .param(
                    ParamSpec::float("black", 0.0)
                        .range(0.0, 1.0)
                        .doc("Input value that becomes 0; darker becomes 0 too. The first step"),
                )
                .param(
                    ParamSpec::float("white", 1.0)
                        .range(0.0, 1.0)
                        .doc("Input value that becomes 1; brighter goes above 1 (not clipped)"),
                )
                .param(
                    ParamSpec::float("gamma", 1.0)
                        .clamp(0.01, 10.0)
                        .curve(Curve::Log)
                        .doc("Bends the midtones after black and white: above 1 brightens them, below 1 darkens; 0 and 1 stay"),
                )
                .param(
                    ParamSpec::float("contrast", 1.0)
                        .range(0.0, 4.0)
                        .doc("Spreads values away from mid grey (0.5) after gamma: 0 is flat grey, 2 doubles the distance"),
                )
                .param(
                    ParamSpec::float("brightness", 1.0)
                        .range(0.0, 4.0)
                        .doc("Multiplies the colour after contrast: 0 is black, 2 twice as bright"),
                )
                .param(
                    ParamSpec::bool("invert", false)
                        .doc("1 minus the value, after all the steps above; alpha stays"),
                )
                .param(
                    ParamSpec::float("opacity", 1.0)
                        .range(0.0, 1.0)
                        .doc("Multiplies alpha: 0 transparent, 1 as the input; fades a layer in a composite"),
                )
                .input("in", DataKind::Tex)
                .output("out", DataKind::Tex),
            source: include_str!("level.wgsl"),
            size: Size::Input,
            animated: None,
            density: same,
            fold: false,
        },
        Builtin {
            desc: NodeDesc::new(
                "tex.quantize",
                "Reduces the number of colours or enlarges pixels. Use it for bands of colour or a pixelated look.",
            )
            .param(
                ParamSpec::int("levels", 4)
                    .clamp(2.0, 256.0)
                    .range(2.0, 32.0)
                    .doc("Values per channel, black and white included"),
            )
            .param(
                ParamSpec::int("block", 1)
                    .clamp(1.0, 1024.0)
                    .range(1.0, 64.0)
                    .unit(Unit::Pixels)
                    .doc("Side of the square blocks that take one colour; 1 keeps every pixel"),
            )
            .param(
                ParamSpec::choice("dither", &["none", "ordered"])
                    .doc("How values between two levels are shown")
                    .choice_doc("none", "each snaps to the nearest level: hard bands")
                    .choice_doc(
                        "ordered",
                        "a 4 x 4 Bayer pattern per block mixes the two levels, so gradients survive few levels",
                    ),
            )
            .param(
                ParamSpec::choice("space", &["perceptual", "linear"])
                    .more()
                    .doc("Where the levels are evenly spaced")
                    .choice_doc("perceptual", "to the eye (on the sRGB curve): even steps from black to white")
                    .choice_doc("linear", "in linear light: most levels look bright, few dark"),
            )
            .param(
                ParamSpec::bool("alpha", false)
                    .more()
                    .doc("Snap alpha to the levels too; off keeps the input's alpha, so soft edges stay soft"),
            )
            .input("in", DataKind::Tex)
            .output("out", DataKind::Tex),
            source: include_str!("quantize.wgsl"),
            size: Size::Input,
            animated: None,
            density: same,
            fold: false,
        },
        Builtin {
            desc: NodeDesc::new(
                "tex.composite",
                "Lays pictures on top of each other: over, add, multiply, screen and other blend modes",
            )
            .param(ParamSpec::choice(
                "op",
                &[
                    "over",
                    "add",
                    "multiply",
                    "screen",
                    "subtract",
                    "difference",
                    "maximum",
                    "minimum",
                    "average",
                    "inside",
                    "outside",
                    "atop",
                    "xor",
                    "exclude",
                    "divide",
                    "overlay",
                    "soft_light",
                    "dodge",
                    "burn",
                    "hue",
                    "saturation",
                    "color",
                    "luminosity",
                    "darker_color",
                    "lighter_color",
                ],
            )
            .doc("How each layer goes onto what lies below it: in1 onto in0, then in2 onto that, ...")
            .choice_doc("over", "the layer in front, covering by its alpha")
            .choice_doc("add", "both summed: brighter, black adds nothing")
            .choice_doc("multiply", "both multiplied: darker, white changes nothing")
            .choice_doc("screen", "the opposite of multiply: lighter, black changes nothing")
            .choice_doc("subtract", "the picture below minus the layer's colour")
            .choice_doc("difference", "how far the colours differ, per channel")
            .choice_doc("maximum", "the brighter of both, per channel")
            .choice_doc("minimum", "the darker of both, per channel")
            .choice_doc("average", "half of each")
            .choice_doc("inside", "the layer only where the picture below is (its alpha)")
            .choice_doc("outside", "the layer only where the picture below is not")
            .choice_doc("atop", "the layer over the picture below, only where that is")
            .choice_doc("xor", "each picture only where the other is not: the overlap becomes a hole")
            .choice_doc("exclude", "like difference, softer: white inverts the picture below, black changes nothing")
            .choice_doc(
                "divide",
                "the picture below divided by the layer: undoes multiply, white changes nothing, black gives black",
            )
            .choice_doc(
                "overlay",
                "darkens the dark and brightens the bright parts of the picture below by the layer. Hard light is overlay with swap on",
            )
            .choice_doc("soft_light", "a gentler overlay: a layer lighter than mid grey brightens, a darker one darkens")
            .choice_doc("dodge", "the layer brightens the picture below until it burns out; black stays black")
            .choice_doc("burn", "the layer darkens the picture below and raises its contrast; white changes nothing")
            .choice_doc("hue", "the layer's hue with the saturation and brightness below; grey stays grey")
            .choice_doc("saturation", "the layer's saturation with the hue and brightness below; a grey layer removes the colour")
            .choice_doc("color", "the layer's hue and saturation at the brightness below (tinting a grey picture)")
            .choice_doc("luminosity", "the layer's brightness with the hue and saturation below")
            .choice_doc("darker_color", "the darker of both, whole pixels: no mixed colours")
            .choice_doc("lighter_color", "the brighter of both, whole pixels: no mixed colours"))
            .param(
                ParamSpec::bool("swap", false)
                    .doc("Swap the order of each step: the picture below onto the layer (TouchDesigner's Swap Operation Order)"),
            )
            .input_run(
                "in",
                DataKind::Tex,
                2,
                "The layers, in0 at the bottom. The output has the size of the first connected layer",
            )
            .renamed_input("layer1", "in0")
            .renamed_input("layer2", "in1")
            .renamed_input("layer3", "in2")
            .renamed_input("layer4", "in3")
            .input_steering("show")
            .describe_input("show", crate::show::SHOW_DOC)
            .output("out", DataKind::Tex),
            source: include_str!("composite.wgsl"),
            size: Size::Input,
            animated: None,
            density: same,
            fold: true,
        },
    ]
}

/// The transform's inverse mapping (transform.wgsl) differentiated: from output to input
/// texture coordinates through the aspect, the turn and the scale. Scaled up by 2, the input
/// moves half as far per output pixel, so it needs twice the resolution.
fn transform_density(def: &NodeDef, desc: &NodeDesc, _: usize, sizes: Option<Sizes>) -> Density {
    let [sx, sy] = match def.param(desc, "scale").and_then(|v| v.components()) {
        Some(&[x, y]) => [x, y],
        _ => [1.0, 1.0],
    };
    if sx.abs() < 1e-6 || sy.abs() < 1e-6 {
        return Density::Unrelated;
    }
    let a = sizes.map_or(1.0, |s| f64::from(s.output.0) / f64::from(s.output.1.max(1)));
    let angle = def.param(desc, "rotate").and_then(|v| v.as_f64()).unwrap_or(0.0).to_radians();
    let (c, s) = (angle.cos(), angle.sin());
    let order = def.param(desc, "order").and_then(|v| v.as_str()).unwrap_or("srt");
    if order.find('r') < order.find('s') {
        // Turned first, scaled along the screen: diag(1 / a, 1) * [[c, -s], [s, c]] *
        // diag(1 / sx, 1 / sy) * diag(a, 1)
        Density::Linear([[c / sx, -s / (sy * a)], [s * a / sx, c / sy]])
    } else {
        // diag(1 / (sx a), 1 / sy) * [[c, -s], [s, c]] * diag(a, 1)
        Density::Linear([[c / sx, -s / (sx * a)], [s * a / sy, c / sy]])
    }
}

/// Adds `width`, `height` and [`keep_size`].
fn sized(desc: NodeDesc) -> NodeDesc {
    sized_keeping(desc, false)
}

/// [`sized`] with `keep_size` on or off by default: on for a picture whose size must stay the
/// one set, such as a scan pattern that has to match its projector pixel for pixel.
fn sized_keeping(desc: NodeDesc, keep: bool) -> NodeDesc {
    desc.param(width_param())
        .param(height_param())
        .param(keep_size_default(keep))
        .output("out", DataKind::Tex)
}

/// The `width` of a node that makes a picture of its own size.
fn width_param() -> ParamSpec {
    ParamSpec::int("width", 1920).clamp(1.0, MAX_SIDE).curve(Curve::Log).unit(Unit::Pixels).doc(
        "Width of the picture made, in pixels; res.optimize may change it to what the projectors need, unless keep_size is on",
    )
}

/// The `height` of a node that makes a picture of its own size.
fn height_param() -> ParamSpec {
    ParamSpec::int("height", 1080).clamp(1.0, MAX_SIDE).curve(Curve::Log).unit(Unit::Pixels).doc(
        "Height of the picture made, in pixels; res.optimize may change it to what the projectors need, unless keep_size is on",
    )
}

/// The param that pins a node's `width` and `height` against `res.optimize`, on every node whose
/// size those params set.
pub const KEEP_SIZE: &str = "keep_size";

fn keep_size() -> ParamSpec {
    keep_size_default(false)
}

fn keep_size_default(on: bool) -> ParamSpec {
    ParamSpec::bool(KEEP_SIZE, on).more().doc(
        "res.optimize leaves width and height alone. For a deliberate resolution: a simulation, a pixel look",
    )
}

/// Registers every `tex` node type.
pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    for b in builtins() {
        let b = Arc::new(b);
        let desc = b.desc.clone();
        let warm = b.clone();
        let fold = b.fold;
        // The pass is compiled from `b.desc`, without `format`: the format is the pipeline's.
        let doc = format_doc(&desc.kind);
        let desc = desc.param(format::param(&doc));
        let ty = FnNodeType::new(desc, move || Box::new(BuiltinOp::new(b.clone())) as Box<dyn Operator>)
            .warm_up(on_gpu(move |gpu| {
                gpu.cached_pass(&warm.desc.kind, warm.source, &warm.desc.params).map(|_| ())
            }));
        // A fold's layers are what `show` picks from.
        types.register(if fold { ty.choose_inputs(crate::show::choose) } else { ty })?;
    }
    blob_track::register(types)?;
    blend_weight::register(types)?;
    bloom::register(types)?;
    blur::register(types)?;
    cache::register(types)?;
    contour::register(types)?;
    convert::register(types)?;
    denoise::register(types)?;
    erode_dilate::register(types)?;
    face_content::register(types)?;
    flow::register(types)?;
    sequence::register(types)?;
    fluid::register(types)?;
    liquid::register(types)?;
    render_volume::register(types)?;
    image_file::register(types)?;
    layer::register(types)?;
    lookup::register(types)?;
    mapper::register(types)?;
    math::register(types)?;
    ndi_in::register(types)?;
    optical_flow::register(types)?;
    ramp::register(types)?;
    render::register(types)?;
    scan::register(types)?;
    scatter::register(types)?;
    screen_in::register(types)?;
    shader::register(types)?;
    shapes::register(types)?;
    spout_in::register(types)?;
    surface_mapper::register(types)?;
    text::register(types)?;
    time_machine::register(types)?;
    video_file::register(types)?;
    video_in::register(types)?;
    Ok(())
}

/// A built-in pass, kept by its operator once compiled: [`Gpu::cached_pass`] identifies a pass
/// by hashing its source and params, which is too much work for every cook.
#[derive(Default)]
pub(crate) struct PassCell(Option<Arc<Pass>>);

impl PassCell {
    /// The pass, from `make` the first time.
    pub(crate) fn get(
        &mut self,
        gpu: &Gpu,
        make: impl FnOnce(&Gpu) -> Result<Arc<Pass>, Error>,
    ) -> Result<Arc<Pass>, Error> {
        if let Some(p) = &self.0 {
            return Ok(p.clone());
        }
        let p = make(gpu)?;
        self.0 = Some(p.clone());
        Ok(p)
    }
}

/// The `format` doc of a built-in: [`format::DOC`], and what 8 bits cost where the output is
/// data more often than a picture.
fn format_doc(kind: &str) -> String {
    let note = match kind {
        "tex.slope" => {
            "As a map for tex.displace, keep 16f or 32f: 8 clips steep slopes and rounds the rest to coarse, uneven steps"
        }
        "tex.noise" => {
            "As a map for tex.displace or tex.remap, keep 16f or 32f: 8 rounds it to coarse, uneven steps and clips what amplitude and offset push below 0 or above 1"
        }
        "tex.constant" => "A colour below 0 or above 1 survives only in 16f and 32f",
        "tex.channel_mix" => "A mix that leaves 0 to 1 survives only in 16f and 32f",
        "tex.limit" => "A range beyond 0 to 1 survives only in 16f and 32f",
        _ => return format::DOC.to_string(),
    };
    format!("{}. {note}", format::DOC)
}

struct BuiltinOp {
    palettes: crate::palette::Palettes,
    pass: format::FormatPass,
    /// The half-float pass for the steps between a fold's layers when the output is 8 bits:
    /// a sum of layers may leave 0 to 1 on the way and come back.
    half: PassCell,
    node: Arc<Builtin>,
    ring: TexRing,
    /// A fold's 16f steps before its last when the output is 8 bits.
    middle: TexRing,
    animated: bool,
    sizes: Option<Sizes>,
}

impl BuiltinOp {
    fn new(node: Arc<Builtin>) -> Self {
        Self {
            palettes: Default::default(),
            pass: format::FormatPass::default(),
            half: PassCell::default(),
            node,
            ring: TexRing::new(),
            middle: TexRing::new(),
            animated: false,
            sizes: None,
        }
    }
}

impl Operator for BuiltinOp {
    fn gpu_bytes(&self) -> u64 {
        self.ring.bytes() + self.middle.bytes()
    }

    fn trim(&mut self) {
        self.ring.trim();
        self.middle.trim();
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let b = &*self.node;
        let gpu = gpu(cx)?;
        let format = format::asked(cx, gpu)?;
        let pass = self.pass.get(cx, gpu, &b.desc.kind, b.source, &b.desc.params, format)?;
        let inputs = inputs(cx);
        // Every layer hidden by `show`: nothing at the size of the last result, not that result.
        let hidden = b.fold && crate::show::all_hidden(cx);
        let last = self.sizes.map(|s| s.output).filter(|_| hidden);
        // A fold takes its size from the first layer there, past the first four too: `show`
        // may leave out the ones before.
        let layers = (0..cx.def().inputs.len()).take(if b.fold { usize::MAX } else { inputs.len() });
        let first = || {
            layers
                .clone()
                .find_map(|k| cx.input_as::<Tex>(k))
                .map(|t| t.size())
                .or(last)
                .ok_or_else(|| waiting(cx))
        };
        let (w, h) = match b.size {
            Size::Params => (side(cx, "width")?, side(cx, "height")?),
            Size::Input => first()?,
            Size::Own => {
                first()?;
                (side(cx, "width")?, side(cx, "height")?)
            }
            Size::Custom(f) => f(cx, first()?)?,
        };
        self.sizes = first().ok().map(|input| Sizes { input, output: (w, h) });
        self.animated = b.animated.is_some_and(|f| f(cx));
        let (seconds, frame) = if self.animated {
            let t = cx.time();
            (t.seconds(), t.frame)
        } else {
            (0.0, 0)
        };
        let palettes = self.palettes.pass_values(cx, &b.desc.params);
        let param = |name: &str| palettes.get(name).cloned().or_else(|| cx.param(name).cloned());
        let fold = b.fold;
        // A fold's further layers, each one more step after the first.
        let layers: Vec<&Tex> = if fold {
            (2..cx.def().inputs.len()).filter_map(|k| cx.input_as::<Tex>(k)).collect()
        } else {
            Vec::new()
        };
        // Every step but the last renders 16f where the output is 8 bits.
        let middle = if layers.is_empty() || pass.format() != penumbra_gpu::BYTE_FORMAT {
            pass.clone()
        } else {
            self.half.get(gpu, |gpu| gpu.cached_pass(&b.desc.kind, b.source, &b.desc.params))?
        };
        let step = |i: usize| if i == layers.len() { &pass } else { &middle };
        // A ring holds textures of one format, so the 16f steps take their own.
        let apart = middle.format() != pass.format();
        let to_middle = |i: usize| i < layers.len() && apart;
        let ring = if to_middle(0) { &mut self.middle } else { &mut self.ring };
        let mut target = ring.next_in(gpu, w, h, step(0).format(), &b.desc.kind)?;
        let first = if fold { inputs.get(..2).unwrap_or(&inputs) } else { &inputs };
        step(0).render(gpu, &target, &PassInput { inputs: first, seconds, frame, param: &param })?;
        for (i, layer) in layers.iter().enumerate() {
            let ring = if to_middle(i + 1) { &mut self.middle } else { &mut self.ring };
            let next = ring.next_in(gpu, w, h, step(i + 1).format(), &b.desc.kind)?;
            let pair = [Some(&target), Some(*layer)];
            step(i + 1).render(gpu, &next, &PassInput { inputs: &pair, seconds, frame, param: &param })?;
            target = next;
        }
        if !apart {
            self.middle.trim();
        }
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }

    fn time_dependent(&self) -> Option<bool> {
        self.node.animated.map(|_| self.animated)
    }

    fn job_status(&self) -> Option<JobStatus> {
        self.pass.job_status()
    }

    fn density(&self, def: &NodeDef, desc: &NodeDesc, input: usize) -> Density {
        (self.node.density)(def, desc, input, self.sizes)
    }

    fn sets_size(&self, def: &NodeDef, desc: &NodeDesc) -> bool {
        match self.node.size {
            Size::Params | Size::Own => true,
            Size::Input => false,
            // A resize: only while its `mode` says so.
            Size::Custom(_) => def.param(desc, "mode").and_then(|v| v.as_str()) == Some("custom"),
        }
    }
}

/// The texture inputs, `None` where unconnected.
fn inputs<'a>(cx: &'a CookContext<'_>) -> Vec<Option<&'a Tex>> {
    (0..cx.def().inputs.len().min(penumbra_gpu::pass::INPUTS)).map(|i| cx.input_as::<Tex>(i)).collect()
}

pub(crate) fn side(cx: &CookContext<'_>, name: &str) -> Result<u32, CookError> {
    u32::try_from(cx.int(name)?).map_err(|_| CookError::failed(format!("`{name}` must be positive")))
}

#[cfg(test)]
mod tests;
