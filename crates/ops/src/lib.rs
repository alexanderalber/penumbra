//! Built-in node types: `chan`, `audio` and `table` nodes on the CPU, `tex` nodes on the GPU, the projector
//! DMX and movie outputs and the Python script node.

pub mod audio;
pub mod chan;
pub mod comp;
pub mod data_io;
pub mod dmx;
mod expression;
mod file_place;
pub mod freeview;
pub mod geo;
mod geo_parts;
pub mod geo_subdivide;
pub mod geo_text;
pub mod http;
pub mod keyboard;
pub mod light;
pub mod mapping;
pub mod mat;
pub mod meters;
pub mod midi;
pub mod mouse;
pub mod note;
pub mod osc;
pub mod out;
pub mod palette;
pub mod prolink;
pub mod pts;
mod pulse;
pub mod readback;
pub mod res;
pub mod rigid;
pub mod screen_mapper;
pub mod script;
pub mod seek;
pub mod sequence;
pub mod shapes;
mod show;
pub mod spacemouse;
pub mod surfaces;
pub mod table;
pub mod tex;
pub mod trace;
pub mod view;
pub mod vol;
pub mod web;

use std::any::Any;

use penumbra_core::Error;
use penumbra_gpu::Gpu;
use penumbra_graph::{CookContext, CookError, Cooked, NodeTypes, Operator};

/// Registers every built-in node type.
pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    // What a node of a project file that does not load becomes.
    types.register(penumbra_graph::broken::node_type())?;
    audio::register(types)?;
    chan::register(types)?;
    comp::register(types)?;
    data_io::register(types)?;
    dmx::register(types)?;
    geo::register(types)?;
    geo_parts::register(types)?;
    geo_subdivide::register(types)?;
    geo_text::register(types)?;
    http::register(types)?;
    keyboard::register(types)?;
    light::register(types)?;
    mat::register(types)?;
    midi::register(types)?;
    mouse::register(types)?;
    note::register(types)?;
    osc::register(types)?;
    prolink::register(types)?;
    rigid::register(types)?;
    out::register(types)?;
    pts::register(types)?;
    script::register(types)?;
    sequence::register(types)?;
    spacemouse::register(types)?;
    table::register(types)?;
    tex::register(types)?;
    view::register(types)?;
    screen_mapper::register(types)?;
    vol::register(types)?;
    web::register(types)?;
    for (old, new) in RENAMED_KINDS {
        types.renamed_kind(old, new)?;
    }
    for (kind, words) in TAGS {
        types.tag(kind, words)?;
    }
    Ok(())
}

/// What `mat.constant` is found by for its height map.
const RELIEF_TAGS: &[&str] = &["displacement", "height map", "bump map", "relief", "emboss"];
/// ... `mat.phong` for its maps too.
const LIT_TAGS: &[&str] = &[
    "displacement",
    "height map",
    "bump map",
    "relief",
    "emboss",
    "normal map",
    "ambient occlusion",
    "occlusion map",
    "emission map",
    "emissive",
    "emit map",
];
/// ... and `mat.pbr`.
const PBR_TAGS: &[&str] = &[
    "displacement",
    "height map",
    "bump map",
    "relief",
    "emboss",
    "normal map",
    "ambient occlusion",
    "occlusion map",
    "emission map",
    "emissive",
    "emit map",
    "roughness map",
    "metallic map",
    "metalness map",
];

/// Words the add dialog's search also finds a kind by, from their start. Mostly the
/// TouchDesigner names of nodes that do the same under another name here, so someone who knows
/// TouchDesigner finds their way. A name that already contains the TouchDesigner name needs no
/// tag: the search ignores spaces, underscores and dots, so `lens distort` finds
/// `tex.lens_distort`. The file name extensions a node reads are tags of their own and need no
/// row.
pub const TAGS: &[(&str, &[&str])] = &[
    ("tex.blend_weight", &["edge blend", "soft edge", "projection mapping"]),
    ("tex.bloom", &["glow", "halo", "glare"]),
    ("tex.blur", &["luma blur", "depth of field", "tilt shift"]),
    ("tex.channel_mix", &["chanmix", "reorder"]),
    (
        "tex.composite",
        &[
            "over",
            "under",
            "add",
            "multiply",
            "screen",
            "subtract",
            "difference",
            "inside",
            "outside",
            "blend mode",
            "atop",
            "xor",
            "exclude",
            "divide",
            "overlay",
            "hard light",
            "soft light",
            "color dodge",
            "burn color",
            "color burn",
            "hue",
            "saturation",
            "luminosity",
            "darker color",
            "lighter color",
        ],
    ),
    ("tex.crop", &["cut out", "trim", "region"]),
    ("tex.dilate", &["grow", "expand", "thicken", "maximum", "morphology"]),
    ("tex.erode", &["shrink", "thin", "minimum", "morphology"]),
    ("tex.face_content", &["projection mapping"]),
    ("tex.feedback", &["substeps", "iterate", "passes", "repeat"]),
    ("tex.fluid", &["simulation", "physics", "smoke", "ink"]),
    ("tex.from_chan", &["chop to"]),
    ("tex.from_pts", &["pop to top", "points to texture", "position map", "attribute texture"]),
    ("tex.hsv", &["hsv adjust"]),
    ("tex.image_file", &["movie file in"]),
    ("tex.level", &["math"]),
    (
        "tex.liquid",
        &[
            "simulation",
            "physics",
            "water",
            "pour",
            "splash",
            "particles",
            "mpm",
            "material point",
            "flex solver",
            "nvidia flex",
            "fluid 2d",
            "sand",
            "snow",
            "granular",
        ],
    ),
    (
        "tex.liquid_emitter",
        &["simulation", "water", "pour", "tap", "nozzle", "source", "flex", "sand", "snow"],
    ),
    ("tex.lookup", &["lut", "cube", "opencolorio", "colour grading", "color grading"]),
    (
        "tex.mapper",
        &[
            "stoner",
            "corner pin",
            "keystone",
            "mesh warp",
            "edge blend",
            "soft edge",
            "projection mapping",
            "mapping",
            "uv map",
            "st map",
        ],
    ),
    (
        "tex.math",
        &[
            "function",
            "expression",
            "formula",
            "wgsl",
            "add",
            "subtract",
            "difference",
            "multiply",
            "vignette",
            "checker",
        ],
    ),
    ("tex.primitive", &["rectangle", "circle"]),
    ("tex.render", &["render select"]),
    ("tex.render_volume", &["simulation", "raymarch"]),
    ("tex.scan", &["structured light", "gray code", "calibration", "projection mapping", "projector camera"]),
    ("tex.scan_pattern", &["structured light", "gray code", "test pattern", "projection mapping"]),
    (
        "tex.scatter",
        &[
            "particles gpu",
            "point sprite",
            "splat",
            "deposit",
            "accumulate",
            "instancing additive",
            "histogram",
        ],
    ),
    ("tex.screen_in", &["screen grab", "capture", "desktop", "window capture"]),
    ("tex.shader", &["glsl", "glsl top", "compute shader"]),
    ("tex.shape_content", &["projection mapping"]),
    ("tex.shapes", &["projection mapping", "mask"]),
    ("tex.spout_in", &["syphon spout in"]),
    (
        "tex.surface_mapper",
        &[
            "kantan mapper",
            "projection mapping",
            "mapping",
            "corner pin",
            "keystone",
            "quad",
            "soft edge",
            "stoner",
        ],
    ),
    ("tex.video_file", &["movie file in"]),
    ("tex.video_in", &["video device in", "webcam"]),
    ("chan.audio_pitch", &["audio analysis", "tuner", "fundamental", "f0", "melody", "note detection"]),
    (
        "chan.analyze",
        &[
            "sum",
            "mean",
            "average",
            "minimum",
            "maximum",
            "smallest",
            "largest",
            "length",
            "magnitude",
            "argmax",
            "combine channels",
            "math",
        ],
    ),
    ("chan.audio_waveform", &["oscilloscope", "scope", "lissajous", "vectorscope", "samples"]),
    ("chan.beat_analysis", &["audio analysis"]),
    ("chan.clock", &["timer", "stopwatch", "countdown", "elapsed time"]),
    ("chan.count", &["counter", "tally", "clicks", "presses"]),
    ("chan.data_in", &["serial", "udp in", "tcp", "arduino", "com port", "socket", "json", "uart"]),
    (
        "chan.date_time",
        &[
            "clock",
            "time of day",
            "hour",
            "weekday",
            "calendar",
            "today",
            "evening",
            "wall clock",
            "local time",
        ],
    ),
    ("chan.delay", &["echo", "later", "latency", "offset in time"]),
    ("chan.derivative", &["slope"]),
    ("chan.dropdown", &["drop down menu", "menu", "combo box", "radio buttons", "preset"]),
    ("chan.envelope", &["trigger", "adsr", "release threshold", "re-trigger delay"]),
    ("chan.filter", &["lag", "overshoot", "spring", "median", "despike", "peak hold", "maximum", "minimum"]),
    ("chan.from_table", &["dat to", "lookup", "select dat"]),
    ("chan.feedback", &["delay", "previous frame"]),
    ("chan.from_tex", &["top to chop", "analyze", "pixel", "texel", "sample", "readback"]),
    (
        "chan.from_pts",
        &[
            "pop to chop",
            "analyze pop",
            "point count",
            "number of points",
            "attribute",
            "mean",
            "average",
            "bounds",
        ],
    ),
    ("chan.http_in", &["web server", "websocket"]),
    ("chan.integrator", &["speed", "ping-pong", "random walk"]),
    ("chan.lfo", &["wave", "wave chop", "pulse", "pulse width", "duty cycle", "bias"]),
    ("chan.noise", &["random", "white noise"]),
    ("chan.math", &["function", "limit", "quantize", "round", "ceil", "floor"]),
    (
        "chan.prolink_in",
        &[
            "pro dj link",
            "prodj",
            "pioneer",
            "alphatheta",
            "cdj",
            "xdj",
            "djm",
            "rekordbox",
            "beat link",
            "dj",
            "tempo master",
        ],
    ),
    (
        "chan.range",
        &[
            "math",
            "map",
            "remap",
            "rerange",
            "rescale",
            "scale",
            "limit",
            "clamp",
            "invert",
            "easing",
            "smoothstep",
        ],
    ),
    ("chan.spacemouse_in", &["joystick"]),
    ("chan.stagger", &["cascade", "one by one", "in turn", "domino", "sequence", "delay per item", "easing"]),
    ("chan.switch", &["cross", "blend", "crossfade", "select", "choose", "mix"]),
    (
        "chan.tap_tempo",
        &["beat", "bpm", "metronome", "tap", "manual tempo", "beat grid", "downbeat", "resync"],
    ),
    (
        "audio.compressor",
        &[
            "audio dynamics",
            "sidechain",
            "ducking",
            "pumping",
            "limiter",
            "dynamic range",
            "even out loudness",
        ],
    ),
    ("audio.file", &["audio file in"]),
    ("table.file", &["file in"]),
    (
        "table.web",
        &["web client", "url", "http", "https", "internet", "json", "api", "rest", "download", "fetch"],
    ),
    ("table.from_chan", &["chop to dat", "chop to", "chan to table", "channels to table"]),
    ("table.from_pts", &["pop to dat", "points to table", "attributes", "spreadsheet", "inspect"]),
    ("geo.assign_material", &["material"]),
    ("geo.delete", &["delete sop", "remove", "hide", "parts", "group", "isolate"]),
    ("geo.file", &["file in"]),
    (
        "geo.from_pts",
        &[
            "pop to sop",
            "point sprite",
            "point sprite mat",
            "sprites",
            "soft",
            "falloff",
            "glow",
            "additive",
            "instancing",
            "line mat",
            "lines",
            "ribbon",
            "line strip",
            "line width",
        ],
    ),
    ("geo.instance", &["instancing", "copy"]),
    (
        "geo.primitive",
        &[
            "box",
            "cube",
            "sphere",
            "plane",
            "grid",
            "rectangle",
            "tube",
            "cylinder",
            "cone",
            "torus",
            "circle",
            "disc",
        ],
    ),
    (
        "geo.subdivide",
        &[
            "divide",
            "subdivide sop",
            "tessellate",
            "tessellation",
            "refine",
            "remesh",
            "split",
            "displacement",
        ],
    ),
    ("geo.text", &["text 3d", "3d text", "lettering", "extrude"]),
    ("geo.tex_instance", &["instancing"]),
    (
        "geo.uv_project",
        &["texture sop", "texture coordinates", "uv map", "unwrap", "planar", "cylindrical", "triplanar"],
    ),
    ("light.ambient", &["ambient light"]),
    ("light.environment", &["environment light"]),
    ("light.projector", &["projection mapping", "projector light"]),
    ("mat.constant", RELIEF_TAGS),
    ("mat.pbr", PBR_TAGS),
    ("mat.phong", LIT_TAGS),
    ("mat.shader", &["glsl mat", "glsl", "material shader", "vertex shader", "custom"]),
    ("physics.bodies", &["actor", "simulation", "collision shape", "physics material"]),
    ("physics.field", &["force comp", "force", "wind", "attractor", "vortex", "impulse force", "simulation"]),
    (
        "physics.joint",
        &[
            "constraint",
            "constraint comp",
            "bullet constraint",
            "hinge",
            "ball joint",
            "point to point",
            "cone twist",
            "rope",
            "chain",
            "pendulum",
            "puppet",
            "marionette",
            "ragdoll",
            "simulation",
        ],
    ),
    (
        "physics.rigid_bodies",
        &[
            "bullet solver",
            "multi body",
            "multibody",
            "simulation",
            "collision",
            "rapier",
            "dynamics",
            "2d physics",
            "planar",
        ],
    ),
    ("pts.file", &["point file in pop", "point cloud", "scan", "lidar", "photogrammetry"]),
    ("pts.from_chan", &["chop to pop", "channels to points", "spectrum", "blobs"]),
    (
        "pts.from_geo",
        &[
            "sop to pop",
            "sprinkle pop",
            "sprinkle",
            "scatter",
            "point generator pop",
            "emit from surface",
            "emit from model",
            "mesh to points",
            "vertices",
        ],
    ),
    ("pts.from_table", &["dat to pop", "table to points", "csv", "coordinates"]),
    ("pts.from_tex", &["top to pop", "image to points", "point cloud", "depth", "relief", "pixels"]),
    (
        "pts.generate",
        &[
            "point generator pop",
            "grid pop",
            "sphere pop",
            "circle pop",
            "line pop",
            "box pop",
            "rectangle pop",
            "points",
            "point cloud",
        ],
    ),
    ("pts.delete", &["delete pop", "remove points", "filter", "cull", "mask", "active"]),
    ("pts.feedback", &["feedback pop", "loop", "previous frame", "accumulate", "simulation"]),
    (
        "pts.field",
        &[
            "field pop",
            "falloff",
            "mask",
            "weight",
            "soft edge",
            "region",
            "sphere",
            "box",
            "plane",
            "capsule",
        ],
    ),
    (
        "pts.force",
        &[
            "force radial pop",
            "force pop",
            "attractor",
            "attract",
            "repel",
            "gravity",
            "wind",
            "vortex",
            "swirl",
            "orbit",
            "push",
            "physics",
        ],
    ),
    ("pts.lookup_tex", &["lookup texture pop", "sample", "texture", "colour from image", "uv"]),
    (
        "pts.math",
        &[
            "math pop",
            "math mix pop",
            "math combine pop",
            "limit pop",
            "rerange pop",
            "normalize pop",
            "trig pop",
            "attribute pop",
            "pattern pop",
            "expression",
            "attribute",
        ],
    ),
    ("pts.merge", &["merge pop", "combine", "append", "join"]),
    (
        "pts.neighbor",
        &[
            "neighbor pop",
            "neighbour",
            "boids",
            "flocking",
            "flock",
            "swarm",
            "separation",
            "cohesion",
            "alignment",
            "blur attribute",
            "nearest",
        ],
    ),
    ("pts.noise", &["noise pop", "curl noise", "turbulence", "displace"]),
    ("pts.null", &["null pop"]),
    (
        "pts.particles",
        &[
            "particle pop",
            "particles",
            "particle system",
            "emitter",
            "emit",
            "spawn",
            "fountain",
            "sparks",
            "life",
            "lifespan",
            "kill",
            "death",
            "simulation",
            "physics",
        ],
    ),
    (
        "pts.proximity",
        &[
            "proximity pop",
            "plexus",
            "connect",
            "connect points",
            "lines between points",
            "network",
            "web",
            "nearest",
        ],
    ),
    ("pts.random", &["random pop", "jitter"]),
    (
        "pts.resample",
        &[
            "line resample pop",
            "resample pop",
            "even spacing",
            "subdivide",
            "points along a line",
            "arc length",
        ],
    ),
    ("pts.smooth", &["line smooth pop", "smooth pop", "smooth line", "relax", "laplacian", "round corners"]),
    ("pts.shader", &["glsl pop", "glsl", "compute shader", "custom"]),
    ("pts.switch", &["switch pop", "select", "choose"]),
    (
        "pts.trail",
        &["trail pop", "trails", "motion trail", "history", "ribbon", "line strip", "streak", "tail"],
    ),
    ("pts.transform", &["transform pop", "move", "rotate", "scale"]),
    (
        "view.screen_mapper",
        &[
            "quadreproject",
            "quad reproject",
            "reproject",
            "off-axis",
            "off axis",
            "window",
            "tv",
            "television",
            "monitor",
            "projection mapping",
            "mapping",
            "head tracking",
        ],
    ),
    ("vol.emitter", &["nvidia flow emitter", "simulation"]),
    ("vol.obstacle", &["simulation", "collision"]),
    ("vol.smoke", &["nvidia flow", "simulation", "physics", "fire", "fluid 3d"]),
    ("comp.base", &["container", "custom parameters", "customize component"]),
    ("out.audio", &["audio device out"]),
    ("out.audio_file", &["audio file out"]),
    ("out.data", &["data out", "serial", "udp out", "tcp", "arduino", "com port", "socket", "json", "uart"]),
    ("out.dmx", &["dmx out chop"]),
    ("out.midi", &["midi out chop", "midi clock", "sync", "drum machine", "start stop"]),
    ("out.ndi", &["ndi out"]),
    ("out.osc", &["osc out chop"]),
    ("out.projector", &["window", "projection mapping", "display"]),
    ("out.spout", &["syphon spout out"]),
    ("out.table", &["file out"]),
    ("out.video", &["movie file out"]),
    ("script.python", &["execute", "chop execute", "dat execute"]),
    ("ui.note", &["comment", "annotate", "sticky note"]),
];

/// Kinds that were renamed, old name first. A project, component or copied node that still
/// names the old kind loads as the new one, and the next save writes the new name. A row stays
/// as long as files with the old name may be around; a further rename of a kind updates its
/// rows here.
pub const RENAMED_KINDS: &[(&str, &str)] = &[
    // Named for what it does, so the name reads in the list of kinds.
    ("tex.raymarch", "tex.render_volume"),
    // The analysis is named for what it is there for: the beat.
    ("chan.audio_analysis", "chan.beat_analysis"),
    // Compound names got an underscore.
    ("chan.audioanalysis", "chan.beat_analysis"),
    ("chan.audioin", "audio.device_in"),
    ("chan.fromtex", "chan.from_tex"),
    ("chan.oscin", "chan.osc_in"),
    ("chan.oscout", "out.osc"),
    ("geo.texinstance", "geo.tex_instance"),
    ("tex.blobtrack", "tex.blob_track"),
    ("tex.channelmix", "tex.channel_mix"),
    ("tex.chromakey", "tex.chroma_key"),
    ("tex.fromchan", "tex.from_chan"),
    ("tex.lensdistort", "tex.lens_distort"),
    ("tex.opticalflow", "tex.optical_flow"),
    ("tex.timemachine", "tex.time_machine"),
    ("tex.videoin", "tex.video_in"),
    // Names that say what the node does.
    ("geo.material", "geo.assign_material"),
    ("chan.speed", "chan.integrator"),
    // Sending is an output, as for DMX.
    ("chan.osc_out", "out.osc"),
    ("chan.midi_out", "out.midi"),
    ("chan.data_out", "out.data"),
    // Sound got a family of its own.
    ("chan.audio_in", "audio.device_in"),
    // Files, set apart from the live sources.
    ("tex.image", "tex.image_file"),
    ("tex.video", "tex.video_file"),
];

/// The error of a node whose input has nothing (yet): still pending while one is wired,
/// otherwise a hint to wire one.
pub(crate) fn waiting(cx: &CookContext<'_>) -> CookError {
    waiting_for(cx, "connect an input")
}

/// [`waiting`] with `hint` for the unwired case.
pub(crate) fn waiting_for(cx: &CookContext<'_>, hint: &'static str) -> CookError {
    if cx.def().inputs.iter().any(Option::is_some) { CookError::Pending } else { CookError::failed(hint) }
}

/// The GPU, for nodes that need one; pending until it arrives, since the first passes of every
/// start cook without one.
pub(crate) fn gpu<'a>(cx: &'a CookContext<'_>) -> Result<&'a Gpu, CookError> {
    cx.resource::<Gpu>().ok_or(CookError::Pending)
}

/// A warm-up hook ([`penumbra_graph::WarmUp`]) that runs `f` with the GPU.
pub(crate) fn on_gpu(
    f: impl Fn(&Gpu) -> Result<(), Error> + Send + Sync + 'static,
) -> impl Fn(&dyn Any) -> Result<(), Error> + Send + Sync + 'static {
    move |resource| resource.downcast_ref::<Gpu>().map_or(Ok(()), &f)
}

/// Compiles the shaders and pipelines of every node type in `types` ([`penumbra_graph::NodeType::warm_up`]), so
/// the first node of each kind does not stall the cook thread (a pipeline takes up to about a
/// hundred milliseconds on some backends). Call it on a background thread when the GPU appears.
///
/// The kinds are shared out over `threads` threads, the calling one included: wgpu's device
/// compiles on several threads at once. A helper thread that cannot start leaves its share to
/// the others.
pub fn warm_up(types: &NodeTypes, gpu: &Gpu, threads: usize) {
    let start = std::time::Instant::now();
    let kinds: Vec<&str> = types.kinds().collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let times = std::sync::Mutex::new(Vec::with_capacity(kinds.len()));
    let work = || {
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(&kind) = kinds.get(i) else { break };
            let Some(t) = types.get(kind) else { continue };
            let began = std::time::Instant::now();
            if let Err(e) = t.warm_up(gpu) {
                log::error!("the shaders of {kind} do not compile: {e}");
            }
            if let Ok(mut times) = times.lock() {
                times.push((began.elapsed(), kind));
            }
        }
    };
    let mut running = 1;
    std::thread::scope(|s| {
        for n in 1..threads.max(1) {
            let helper =
                std::thread::Builder::new().name(format!("shader-warm-up-{n}")).spawn_scoped(s, work);
            match helper {
                Ok(_) => running += 1,
                Err(e) => log::warn!("shader warm-up: no helper thread: {e}"),
            }
        }
        work();
    });
    let mut times = times.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    times.sort_by_key(|t| std::cmp::Reverse(t.0));
    let slowest: Vec<String> =
        times.iter().take(5).map(|(d, kind)| format!("{kind} {:.0} ms", d.as_secs_f64() * 1000.0)).collect();
    log::info!(
        "built-in shaders of {} kinds compiled in {:.2} s on {running} thread{}; slowest: {}",
        kinds.len(),
        start.elapsed().as_secs_f64(),
        if running == 1 { "" } else { "s" },
        slowest.join(", ")
    );
}

/// How many threads [`warm_up`] gets on `gpu`: half the processor's threads, at most 4, so the
/// cook thread and the editor keep cores of their own while it runs. One on a software adapter:
/// two software devices compiling at once can crash it, and several threads on one were not tried.
pub fn warm_up_threads(gpu: &Gpu) -> usize {
    if gpu.software() {
        return 1;
    }
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
}

/// Passes its input on as it is, without a copy: the nulls of every family but `tex`
/// (`chan.null`, `audio.null`, `table.null`, `geo.null`, `mat.null`, `light.null`, `view.null`, `vol.null`,
/// `physics.null`, `pts.null`).
pub(crate) struct Null;

impl Operator for Null {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        match cx.input(0) {
            Some(data) => Ok(Cooked::Outputs(vec![data.clone()])),
            None => Err(waiting(cx)),
        }
    }
}

/// All built-in node types.
pub fn builtin_types() -> Result<NodeTypes, Error> {
    let mut types = NodeTypes::new();
    register(&mut types)?;
    Ok(types)
}

#[cfg(test)]
mod port_docs {
    /// Wiring the wrong one of several outputs is easy (the editor names them, but `tex.render`'s
    /// `data` looks like a picture of its own), so each says what it holds.
    #[test]
    fn every_output_of_a_node_with_several_is_described() {
        let types = super::builtin_types().unwrap();
        for kind in types.kinds() {
            let desc = types.desc(kind).unwrap();
            if desc.outputs.len() > 1 {
                for o in &desc.outputs {
                    assert!(!o.doc.is_empty(), "{kind} output `{}` has no description", o.name);
                }
            }
        }
    }

    /// The param panel's help overlay and the reference show these texts; a param nobody
    /// explained leaves its user guessing. A text of three words or fewer ("Wave form", "In
    /// tiles") says too little to count, and each value of a choice says what it does.
    #[test]
    fn every_param_is_described() {
        let types = super::builtin_types().unwrap();
        let mut missing = Vec::new();
        let mut total = 0;
        for kind in types.kinds() {
            for p in &types.desc(kind).unwrap().params {
                total += 1;
                if p.full_doc().split_whitespace().count() <= 3 {
                    missing.push(format!("{kind}.{} ({:?})", p.name, p.full_doc()));
                }
                if let penumbra_core::ParamKind::Choice(values) = &p.kind {
                    let bare: Vec<&str> =
                        values.iter().filter(|v| p.doc_of_choice(v).is_none()).map(String::as_str).collect();
                    if !bare.is_empty() {
                        missing.push(format!("{kind}.{}: no text for {}", p.name, bare.join(", ")));
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "{} problems in the descriptions of {total} params (four words or more, every choice):
{}",
            missing.len(),
            missing.join(
                "
"
            )
        );
    }
}
