//! Material programs: WGSL a user writes that hooks into the render shader instead of replacing
//! it, so shadows, copies (instances), see-through sorting and the data output stay what they
//! are for built-in materials.
//!
//! A program is the render shader with the user's code in front of it (line numbers in compiler
//! messages count the user's lines) and up to two hooks, both optional:
//!
//! ```wgsl
//! // Moves a vertex of the model in its own space, before its placement and before a copy is
//! // turned, scaled and moved. Every pass draws the moved shape: colour, shadows, data.
//! fn pn_vertex(v: PnModelVertex) -> PnModelVertex
//!
//! // How the surface looks at a pixel: its colour (premultiplied; alpha cuts it out, also in
//! // shadows and the data output) and how it answers the lights.
//! fn pn_surface(s: PnSurfaceIn) -> PnSurface
//! ```
//!
//! `PnModelVertex { position: vec3f, normal: vec3f, uv: vec2f, instance: u32 }`;
//! `PnSurfaceIn { uv: vec2f, position: vec3f, normal: vec3f, view: vec3f, texture: vec4f,
//! part: u32, glow: f32 }` (world position, unit normal turned to the viewer, unit direction to the
//! viewer, the material's texture there, the copy's factor for the light given off); `PnSurface { color: vec4f, lighting: u32, normal: vec3f, emit:
//! vec3f, specular: vec3f, shininess: f32, metallic: f32, roughness: f32 }` with `lighting` one
//! of `PN_UNLIT`, `PN_PHONG`, `PN_PBR`. `pn_material(s)` is the surface the draw's [`Material`]
//! makes, the usual start of a `pn_surface`. A program without either hook draws exactly as its
//! material.
//!
//! Besides: `params.<name>` for every `// @param` (as in `tex.shader`, at most [`PARAM_BYTES`]
//! bytes, no palettes), `pn_time.seconds` and `pn_time.frame`, pictures `pic0` to `pic3`
//! (sampled with `pn_repeat` or `pn_clamp`; `textureSampleLevel` in `pn_vertex`), and the noise
//! and hash functions of the `tex.shader` prelude. The data output's content is the renderer's;
//! a program changes it only through the shape and through alpha.
//!
//! Compiling ([`MaterialProgram::compile`]) checks the WGSL with naga and builds the pipelines a
//! default render uses; it blocks for as long as the GPU's shader compiler takes, so run it off
//! the cook thread. Any other pipeline a render asks for later is built on a thread of its own;
//! until a program has every pipeline a render needs, its draws there use the built-in pipelines
//! with the material's own shading (the fallback).
//!
//! [`Material`]: crate::geo::Material

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use penumbra_core::{Error, ParamKind, ParamSpec, Value, lock};

use super::{Pass, PipelineKey, Pipelines, Shape, Stage};
use crate::pass::{Field, SHARED, ascii_frame, layout, pack, params_wgsl, pipeline_error, time_words};
use crate::{Gpu, Tex};

/// Pictures a program samples (`pic0` to `pic3`).
pub const PICTURES: usize = 4;
/// Bytes of a program's `params`: 16 `vec4f`.
pub const PARAM_BYTES: u64 = 256;
/// Bytes of `pn_time`.
pub(super) const TIME_BYTES: u64 = 16;

/// The render shader after the shared helpers, without the built-in hooks.
const BODY: &str = concat!(include_str!("../common.wgsl"), include_str!("../render.wgsl"));
const VERTEX_STUB: &str = "fn pn_vertex(v: PnModelVertex) -> PnModelVertex { return v; }\n";
/// A program has its own pictures in the slots of the built-in materials' maps.
const MAP_STUBS: &str =
    "fn pn_height_change(tile: u32, uv: vec2f, dx: vec2f, dy: vec2f) -> vec2f { return vec2f(0.0); }
fn pn_map(which: u32, tile: u32, uv: vec2f, dx: vec2f, dy: vec2f) -> vec4f { return vec4f(0.0); }
";
const SURFACE_STUB: &str = "fn pn_surface(s: PnSurfaceIn) -> PnSurface { return pn_material(s); }\n";

/// What a program gets besides the render shader: its time, params and pictures.
const PRELUDE: &str = r#"
// ---- penumbra material prelude ----
const PN_PROGRAM: bool = true;
struct PnTime { seconds: f32, frame: f32, rest: f32, _pn0: f32 }
@group(1) @binding(1) var<uniform> pn_time: PnTime;
@group(1) @binding(2) var<uniform> params: Params;
@group(2) @binding(5) var pic0: texture_2d<f32>;
@group(2) @binding(6) var pic1: texture_2d<f32>;
@group(2) @binding(7) var pic2: texture_2d<f32>;
@group(2) @binding(8) var pic3: texture_2d<f32>;
@group(2) @binding(9) var pn_repeat: sampler;
@group(2) @binding(10) var pn_clamp: sampler;
"#;

/// A compiled material program. Shared by every material that uses it (`Arc`); dropping the last
/// one frees its pipelines once no background build holds them.
pub struct MaterialProgram {
    label: String,
    params: Vec<ParamSpec>,
    fields: Vec<Field>,
    uses_time: bool,
    pictures: [bool; PICTURES],
    vertex: bool,
    surface: bool,
    state: Arc<State>,
    /// The warning about arrays read by a loop index ([`crate::loop_reads`]), when there is one.
    slow_reads: Option<String>,
}

/// What background builds share with the program.
struct State {
    module: wgpu::ShaderModule,
    built: Mutex<HashMap<PipelineKey, wgpu::RenderPipeline>>,
    building: Mutex<HashSet<PipelineKey>>,
    /// The first pipeline the GPU's compiler refused; nothing more is built then.
    failed: Mutex<Option<String>>,
}

impl State {
    fn build(
        &self,
        gpu: &Gpu,
        pipelines: &Pipelines,
        key: PipelineKey,
    ) -> Result<wgpu::RenderPipeline, Error> {
        let made = pipelines.build(gpu, &self.module, key)?;
        lock(&self.built).insert(key, made.clone());
        Ok(made)
    }
}

impl std::fmt::Debug for MaterialProgram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialProgram")
            .field("label", &self.label)
            .field("vertex", &self.vertex)
            .field("surface", &self.surface)
            .finish_non_exhaustive()
    }
}

/// The whole WGSL a material program compiles: `source` first, so naga's line numbers are its
/// lines, then stubs for the hooks it leaves out, the render shader, the prelude and the params.
pub(crate) fn full_source(source: &str, params: &[ParamSpec]) -> String {
    let mut full = String::with_capacity(source.len() + BODY.len() + PRELUDE.len() + SHARED.len() + 1024);
    full.push_str(source);
    full.push('\n');
    if !defines(source, "pn_vertex") {
        full.push_str(VERTEX_STUB);
    }
    if !defines(source, "pn_surface") {
        full.push_str(SURFACE_STUB);
    }
    full.push_str(MAP_STUBS);
    full.push_str(BODY);
    full.push_str(PRELUDE);
    full.push_str(SHARED);
    full.push_str(&params_wgsl(params));
    full
}

/// Whether `source` defines `fn <name>` outside comments.
fn defines(source: &str, name: &str) -> bool {
    let mut code = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find('/') {
        code.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("//") {
            rest = tail.find('\n').map_or("", |n| &tail[n..]);
        } else if tail.starts_with("/*") {
            rest = tail.find("*/").map_or("", |n| &tail[n + 2..]);
            code.push(' ');
        } else {
            code.push('/');
            rest = &tail[1..];
        }
    }
    code.push_str(rest);
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let words: Vec<&str> = code.split(|c: char| !ident(c)).filter(|w| !w.is_empty()).collect();
    words.windows(2).any(|w| matches!(w, [a, b] if *a == "fn" && *b == name))
}

/// The keys of the pipelines a render of whole surfaces (no wireframes) with both faces uses:
/// its colour and see-through pixels at `samples`, the data, shadow, tint and ambient occlusion
/// passes.
fn keys(samples: u32) -> Vec<PipelineKey> {
    vec![
        (samples, Pass::Solid, None, Shape::Whole, Stage::Draw),
        (samples, Pass::Blend, Some(wgpu::Face::Front), Shape::Whole, Stage::Draw),
        (samples, Pass::Blend, Some(wgpu::Face::Back), Shape::Whole, Stage::Draw),
        (1, Pass::Data, None, Shape::Whole, Stage::Draw),
        (1, Pass::Shadow, None, Shape::Whole, Stage::Draw),
        (1, Pass::Tint, None, Shape::Whole, Stage::Draw),
        (1, Pass::Prepass, None, Shape::Whole, Stage::Draw),
    ]
}

/// The samples per pixel of a render with `antialias`, as the renderer chooses them.
fn samples(pipelines: &Pipelines, antialias: bool) -> u32 {
    if antialias && pipelines.msaa { 4 } else { 1 }
}

/// Hints for a compiler message about the full program, which the user sees only in part: the
/// render shader follows `lines` lines of theirs.
fn hints(message: String, label: &str, lines: usize) -> String {
    let mut out = message;
    // naga names the place as `label:line:column`.
    let line = out.find(&format!("{label}:")).and_then(|at| {
        let rest = out.get(at + label.len() + 1..)?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<usize>().ok()
    });
    if line.is_some_and(|l| l > lines) && !out.contains("pn_vertex") && !out.contains("pn_surface") {
        out.push_str(
            "
The error lies in the render shader, where it calls your code.",
        );
    }
    if out.contains("redefinition") || out.contains("redefined") {
        out.push_str(
            "\nThe render shader uses that name itself: give yours another, for example with a prefix of your own.",
        );
    }
    if out.contains("pn_vertex") || out.contains("pn_surface") || line.is_some_and(|l| l > lines) {
        out.push_str(
            "\nThe hooks are `fn pn_vertex(v: PnModelVertex) -> PnModelVertex` and `fn pn_surface(s: PnSurfaceIn) -> PnSurface`.",
        );
    }
    out
}

impl MaterialProgram {
    /// Compiles `source` (see the module docs) with the `// @param`s `params` (from
    /// [`crate::header::parse`]). `label` names it in messages, usually the file name. Builds the
    /// pipelines a default render uses before it returns, which may take seconds on Direct3D's
    /// compilers: call it off the cook thread. The error is meant for the person who wrote the
    /// program: naga's message with their line, or the GPU compiler's.
    pub fn compile(gpu: &Gpu, label: &str, source: &str, params: &[ParamSpec]) -> Result<Self, Error> {
        if let Some(p) = params.iter().find(|p| matches!(p.kind, ParamKind::Palette)) {
            return Err(Error::new(format!(
                "{label}: param `{}` is a palette; a material program takes numbers, colours and choices only",
                p.name
            )));
        }
        let vertex = defines(source, "pn_vertex");
        let surface = defines(source, "pn_surface");
        let full = full_source(source, params);
        let lines = source.lines().count();
        let message = |text: String| Error::new(hints(ascii_frame(&text), label, lines));
        let module = naga::front::wgsl::parse_str(&full)
            .map_err(|e| message(e.emit_to_string_with_path(&full, label)))?;
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default())
            .validate(&module)
            .map_err(|e| message(e.emit_to_string_with_path(&full, label)))?;
        let (fields, size) = layout(&module, params)?;
        let slow_reads = crate::loop_reads::check(&module, &info, &full, source.len());
        if size > PARAM_BYTES {
            return Err(Error::new(format!(
                "{label}: the params take {size} bytes; a material program has {PARAM_BYTES} (16 vec4f)"
            )));
        }
        let uses = |name: &str| {
            module.global_variables.iter().any(|(h, g)| {
                g.name.as_deref() == Some(name)
                    && (0..module.entry_points.len()).any(|e| !info.get_entry_point(e)[h].is_empty())
            })
        };
        let (shader, error) = gpu.scoped(|| {
            gpu.device().create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(full.as_str().into()),
            })
        });
        if let Some(e) = error {
            return Err(Error::new(pipeline_error(label, &e)));
        }
        let program = Self {
            label: label.to_string(),
            params: params.to_vec(),
            fields,
            uses_time: uses("pn_time"),
            pictures: std::array::from_fn(|k| uses(&format!("pic{k}"))),
            vertex,
            surface,
            slow_reads,
            state: Arc::new(State {
                module: shader,
                built: Mutex::new(HashMap::new()),
                building: Mutex::new(HashSet::new()),
                failed: Mutex::new(None),
            }),
        };
        program.prepare(gpu, true)?;
        Ok(program)
    }

    /// Builds, here and now, what a render with `antialias` on or off draws whole surfaces with
    /// (no wireframes, no culling); [`MaterialProgram::compile`] did so for `antialias` on.
    /// Another look's pipelines are built in the background when a render first asks for them.
    pub fn prepare(&self, gpu: &Gpu, antialias: bool) -> Result<(), Error> {
        let pipelines = gpu.render_pipelines()?;
        for key in keys(samples(&pipelines, antialias)) {
            if lock(&self.state.built).contains_key(&key) {
                continue;
            }
            self.state
                .build(gpu, &pipelines, key)
                .map_err(|e| Error::new(pipeline_error(&self.label, &e.0)))?;
        }
        Ok(())
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// The `// @param`s it was compiled with.
    pub fn params(&self) -> &[ParamSpec] {
        &self.params
    }

    /// A warning for the person who wrote the shader when its loops read several `var<private>`
    /// or function arrays by a changing index: Direct3D's DXC compiler makes that slow.
    pub fn slow_reads(&self) -> Option<&str> {
        self.slow_reads.as_deref()
    }

    /// Whether it reads `pn_time`: a material using it changes every frame.
    pub fn uses_time(&self) -> bool {
        self.uses_time
    }

    /// Whether it samples `pic<index>`.
    pub fn uses_picture(&self, index: usize) -> bool {
        self.pictures.get(index).copied().unwrap_or(false)
    }

    /// Whether it has its own `pn_vertex`.
    pub fn moves_vertices(&self) -> bool {
        self.vertex
    }

    /// Whether it has its own `pn_surface`. Its draws then count as see-through, since any pixel
    /// may be, and are drawn a second time, sorted, after the opaque ones.
    pub fn has_surface(&self) -> bool {
        self.surface
    }

    /// The GPU compiler's message for a pipeline built after [`MaterialProgram::compile`] that it
    /// refused. Draws then keep the fallback.
    pub fn error(&self) -> Option<String> {
        lock(&self.state.failed).clone()
    }

    /// Whether pipelines are being built in the background.
    pub fn building(&self) -> bool {
        !lock(&self.state.building).is_empty()
    }

    /// The `params` uniform for these values: `param` gives a value by name, `None` (or a value
    /// the spec refuses) means the default. [`PARAM_BYTES`] long.
    pub fn pack(&self, param: &dyn Fn(&str) -> Option<Value>) -> Vec<u8> {
        pack(&self.fields, PARAM_BYTES, param)
    }

    /// The pipeline of `key`, or `None` while it is not built: then its build starts on a thread
    /// of its own, unless it runs already or a build failed.
    pub(super) fn pipeline(
        &self,
        gpu: &Gpu,
        pipelines: &Arc<Pipelines>,
        key: PipelineKey,
    ) -> Option<wgpu::RenderPipeline> {
        if let Some(p) = lock(&self.state.built).get(&key) {
            return Some(p.clone());
        }
        if lock(&self.state.failed).is_some() || !lock(&self.state.building).insert(key) {
            return None;
        }
        let (gpu, pipelines, state) = (gpu.clone(), pipelines.clone(), self.state.clone());
        let label = self.label.clone();
        let started = std::thread::Builder::new().name("material program".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                state.build(&gpu, &pipelines, key).map(|_| ())
            }));
            let error = match result {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(pipeline_error(&label, &e.0)),
                Err(_) => Some(format!("{label}: building a pipeline panicked")),
            };
            if let Some(e) = error {
                lock(&state.failed).get_or_insert(e);
            }
            lock(&state.building).remove(&key);
        });
        if started.is_err() {
            lock(&self.state.building).remove(&key);
        }
        None
    }
}

/// A material's use of a program: the program and what it reads, as a [`crate::geo::Material`]
/// carries it.
#[derive(Clone)]
pub struct ProgramUse {
    pub program: Arc<MaterialProgram>,
    /// The `params` uniform, from [`MaterialProgram::pack`].
    pub params: Arc<[u8]>,
    /// `pic0` to `pic3`, linear premultiplied; a free one reads white. Sampled through mip
    /// chains, as material textures are.
    pub pictures: [Option<Tex>; PICTURES],
    /// `pn_time.seconds` and `pn_time.frame`.
    pub seconds: f64,
    pub frame: i64,
}

impl ProgramUse {
    /// `program` with the values `param` gives (see [`MaterialProgram::pack`]).
    pub fn new(
        program: Arc<MaterialProgram>,
        param: &dyn Fn(&str) -> Option<Value>,
        pictures: [Option<Tex>; PICTURES],
        seconds: f64,
        frame: i64,
    ) -> Self {
        let params = program.pack(param).into();
        Self { program, params, pictures, seconds, frame }
    }

    /// `pn_time`'s bytes.
    pub(super) fn time_bytes(&self) -> [u8; TIME_BYTES as usize] {
        let words = time_words(self.seconds, self.frame);
        let mut b = [0u8; TIME_BYTES as usize];
        for (chunk, w) in b.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            chunk.copy_from_slice(&w.to_le_bytes());
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::defines;

    #[test]
    fn hooks_are_found_outside_comments() {
        assert!(defines("fn pn_vertex(v: PnModelVertex) -> PnModelVertex { return v; }", "pn_vertex"));
        assert!(defines("fn\n  pn_surface (s: PnSurfaceIn)", "pn_surface"));
        assert!(!defines("// fn pn_surface(s: PnSurfaceIn)\nfn other() {}", "pn_surface"));
        assert!(!defines("/* fn pn_vertex() */ fn pn_vertex2() {}", "pn_vertex"));
        assert!(!defines("let x = pn_vertex(v);", "pn_vertex"));
    }
}
