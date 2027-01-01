//! `tex.lookup`: colours picked from a gradient, a palette or a `.cube` file. The gradient and
//! the palette are the built-in pass `lookup.wgsl`. A file takes the place of both: it is read
//! and uploaded off the cook thread ([`super::cube`]), reloaded when it changes on disk, and
//! applied by `lookup_cube.wgsl`.

use std::sync::{Arc, LazyLock};

use penumbra_core::{Error, ParamSpec, Value};
use penumbra_gpu::image::{FloatImage, Picture};
use penumbra_gpu::{Gpu, PassInput, Tex, TexRing};
use penumbra_graph::{
    AsyncSlot, CookContext, CookError, Cooked, Data, DataKind, Density, FileWatch, FnNodeType, JobStatus,
    NodeDef, NodeDesc, NodeTypes, Operator,
};

use super::cube::{self, Stage};
use super::format::FormatPass;
use super::{Builtin, BuiltinOp, Size, gpu, waiting};
use crate::on_gpu;

const KIND: &str = "tex.lookup";
const LABEL: &str = "tex.lookup cube";
const SOURCE: &str = include_str!("lookup_cube.wgsl");

/// Width of the texture a file's entries lie in, which every GPU allows.
const WIDTH: usize = 2048;

fn space() -> ParamSpec {
    ParamSpec::choice("space", &["srgb", "linear"])
        .doc("The values the `.cube` file was made for. The wrong choice shifts the colours, most of all in the dark parts")
        .choice_doc(
            "srgb",
            "values as a screen or a video file has them, which nearly every file expects. Also right for a file that turns a camera's log recording into a normal picture, directly after the tex.video_file",
        )
        .choice_doc("linear", "linear light, as pictures are between nodes: for files made for that, such as ones for 3D renders")
}

/// The pass that reads `lut` or `palette`.
fn builtin() -> Builtin {
    Builtin {
        desc: NodeDesc::new(KIND, "Recolours a picture using a gradient, a palette or a colour look from a `.cube` file. Use brightness to pick a colour or apply a separate curve to each channel.")
            .param(
                ParamSpec::choice("index", &["luminance", "channels"])
                    .doc("Which input values pick the place in the lookup row (0 its left end, 1 its right)")
                    .choice_doc("luminance", "the brightness picks one colour of the row (a gradient map)")
                    .choice_doc("channels", "red, green and blue each through the row's own channel (a curve per channel)"),
            )
            .param(
                ParamSpec::float("row", 0.5)
                    .range(0.0, 1.0)
                    .doc("Height in the lookup texture that is read; 0 is the top"),
            )
            .param(ParamSpec::palette("palette", "").doc(
                "A palette or colormap to read instead of the lut (a name, hex colours, or a number from a channel); empty reads the lut",
            ))
            .param(ParamSpec::bool("steps", false).doc(
                "With a palette: equal bands, one per colour, instead of blending between them",
            ))
            .param(ParamSpec::file("file", &["cube"]).doc(
                "A `.cube` file with a colour look, as DaVinci Resolve, Photoshop and others write them, 1D or 3D. Relative to the project directory; saving it again reloads the node. While a file is set, it replaces `lut` and `palette`. Values outside the file's range, mostly 0 to 1, count as its nearest end: highlights above 1 are clipped. A tex.limit with mode `soft` in front keeps their shading. For a weaker look, mix with the original in tex.cross",
            ))
            .param(space())
            .input("in", DataKind::Tex)
            .input("lut", DataKind::Tex)
            .output("out", DataKind::Tex),
        source: include_str!("lookup.wgsl"),
        size: Size::Input,
        animated: None,
        // The lookup texture is read along a row by value, not shown.
        density: |_, _, input, _| if input == 1 { Density::Unrelated } else { Density::SAME },
        fold: false,
    }
}

/// The params of the pass that applies a file: `space`, and for each of the two tables its
/// size (0: none) and range.
static PARAMS: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
    vec![
        space(),
        ParamSpec::int("curve", 0),
        ParamSpec::vec3("curve_low", [0.0; 3]),
        ParamSpec::vec3("curve_scale", [1.0; 3]),
        ParamSpec::int("cube", 0),
        ParamSpec::vec3("cube_low", [0.0; 3]),
        ParamSpec::vec3("cube_scale", [1.0; 3]),
    ]
});

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let node = Arc::new(builtin());
    let warm = node.clone();
    let desc = node.desc.clone().param(super::format::param(super::format::DOC));
    types.register(
        FnNodeType::new(desc, move || {
            Box::new(Lookup {
                plain: BuiltinOp::new(node.clone()),
                pass: FormatPass::default(),
                ring: TexRing::new(),
                slot: AsyncSlot::default(),
                watch: None,
            }) as Box<dyn Operator>
        })
        .inactive(inactive)
        .warm_up(on_gpu(move |gpu| {
            gpu.cached_pass(KIND, warm.source, &warm.desc.params)?;
            gpu.cached_pass(LABEL, SOURCE, &PARAMS).map(|_| ())
        })),
    )
}

/// Whether a file or a palette is chosen. A palette may also be a number.
fn set(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.as_str().is_none_or(|t| !t.trim().is_empty()))
}

fn inactive(node: &NodeDef, desc: &NodeDesc, name: &str) -> Option<&'static str> {
    let set = |name: &str| node.is_bound(name) || set(node.param(desc, name));
    match name {
        "index" | "row" | "palette" | "steps" if set("file") => {
            Some("`file` is set and takes the place of this")
        }
        "space" if !set("file") => Some("Only a `.cube` file in `file` has a space"),
        "row" if set("palette") => Some("`palette` is set and takes the place of the lut"),
        "steps" if !set("palette") => Some("Only a palette has steps"),
        _ => None,
    }
}

/// A file on the GPU.
struct Loaded {
    entries: Tex,
    curve: Option<Stage>,
    cube: Option<Stage>,
}

fn upload(gpu: &Gpu, mut file: cube::Cube) -> Result<Loaded, Error> {
    let width = file.rows.len().clamp(1, WIDTH);
    let height = file.rows.len().div_ceil(width).max(1);
    file.rows.resize(width * height, [0.0; 4]);
    let image =
        FloatImage { width: width as u32, height: height as u32, rgba: file.rows, source: String::new() };
    let entries = gpu.upload_picture(&Picture::Float(image), LABEL)?;
    Ok(Loaded { entries, curve: file.curve, cube: file.cube })
}

struct Lookup {
    /// The node without a file.
    plain: BuiltinOp,
    pass: FormatPass,
    ring: TexRing,
    slot: AsyncSlot<Loaded>,
    /// Set while `file` is.
    watch: Option<FileWatch>,
}

impl Operator for Lookup {
    fn gpu_bytes(&self) -> u64 {
        self.plain.gpu_bytes() + self.ring.bytes() + self.slot.latest().map_or(0, |l| l.entries.bytes())
    }

    fn trim(&mut self) {
        self.plain.trim();
        self.ring.trim();
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let file = cx.text("file")?;
        if file.trim().is_empty() {
            if self.watch.take().is_some() {
                self.slot = AsyncSlot::default();
                self.ring.trim();
                self.pass.rest();
            }
            return self.plain.cook(cx);
        }
        if self.slot.poll() {
            self.plain.trim();
        }
        // Before the file is remembered: a cook before the GPU arrives must not count as the
        // load started.
        let gpu = gpu(cx)?;
        let path = cx.resolve_path(file)?;
        let moved = self.watch.as_ref().is_none_or(|w| w.path() != path);
        let changed = self.watch.as_ref().is_some_and(FileWatch::take_changed);
        if moved || changed {
            if moved {
                self.watch = Some(cx.watch_file(&path));
            }
            let gpu = gpu.clone();
            self.slot.start(
                cx.spawn(move |_job| cube::load(&path).and_then(|file| upload(&gpu, file).map_err(|e| e.0))),
            );
        }
        if cx.exact_frames() {
            crate::pts::program::finish(&mut self.slot);
        }
        let input = cx.input(0).ok_or_else(|| waiting(cx))?;
        let src = input.get::<Tex>().ok_or_else(|| waiting(cx))?;
        // A filter that failed would hold its last picture and stop a running show, so a bad
        // file is a warning and the picture goes on.
        let Some(loaded) = self.slot.latest() else {
            if let Some(e) = self.slot.error() {
                cx.warn(format!("{e}\n(the picture passes unchanged)"));
            } else if cx.def().inputs.get(1).is_some_and(Option::is_some) || set(cx.param("palette")) {
                // The first file is still loading: the picture the node had without one goes on.
                return self.plain.cook(cx);
            }
            return Ok(Cooked::Outputs(vec![input.clone()]));
        };
        if let Some(e) = self.slot.error() {
            cx.warn(format!("{e}\n(showing the last file that loaded)"));
        }
        let format = super::format::asked(cx, gpu)?;
        let pass = self.pass.get(cx, gpu, LABEL, SOURCE, &PARAMS, format)?;
        let (w, h) = src.size();
        let target = self.ring.next_in(gpu, w, h, pass.format(), KIND)?;
        let size = |s: &Option<Stage>| Some(Value::Int(s.map_or(0, |s| s.size as i64)));
        let vec =
            |s: &Option<Stage>, get: fn(Stage) -> [f32; 3]| s.map(|s| Value::Vec3(get(s).map(f64::from)));
        let param = |name: &str| match name {
            "curve" => size(&loaded.curve),
            "curve_low" => vec(&loaded.curve, |s| s.low),
            "curve_scale" => vec(&loaded.curve, |s| s.scale),
            "cube" => size(&loaded.cube),
            "cube_low" => vec(&loaded.cube, |s| s.low),
            "cube_scale" => vec(&loaded.cube, |s| s.scale),
            _ => cx.param(name).cloned(),
        };
        let inputs = [Some(src), Some(&loaded.entries)];
        pass.render(gpu, &target, &PassInput { inputs: &inputs, seconds: 0.0, frame: 0, param: &param })?;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }

    fn job_status(&self) -> Option<JobStatus> {
        if self.watch.is_none() {
            return self.plain.job_status();
        }
        self.pass.job_status().or_else(|| Some(self.slot.status()))
    }

    fn density(&self, def: &NodeDef, desc: &NodeDesc, input: usize) -> Density {
        self.plain.density(def, desc, input)
    }
}
