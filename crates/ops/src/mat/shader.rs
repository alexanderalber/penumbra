//! `mat.shader`: a material whose look comes from a WGSL file in the project, hot reloaded,
//! TouchDesigner's GLSL MAT. The file holds the hooks of a material program
//! ([`penumbra_gpu::render::program`]): `pn_vertex` moves the vertices, `pn_surface` says how
//! the surface looks; its `// @param` lines become params as in `tex.shader`. Shadows, copies
//! and the render's data output follow the program, since it hooks into the render shader.
//!
//! The node's own params are the material `pn_material(s)` starts from. They are also how the
//! geometry looks before the first version has compiled; until then it draws as that plain
//! material.
//!
//! Reading and compiling run off the cook thread. A version that does not compile leaves the
//! last good one running, with the compiler's message as the node's warning.

use std::sync::Arc;

use penumbra_core::{Curve, Error, ParamSpec};
use penumbra_gpu::Tex;
use penumbra_gpu::geo::{Material, Shading};
use penumbra_gpu::header::{self, Dispatch};
use penumbra_gpu::render::{MaterialProgram, PICTURES, ProgramUse};
use penumbra_graph::{
    AsyncSlot, CookContext, CookError, Cooked, DataKind, FileWatch, FnNodeType, JobStatus, NodeDesc,
    NodeTypes, Operator,
};

use super::{COLUMNS_DOC, MatNode, ROWS_DOC, color, emit, rgba, sheet, sheet_side, texture};

pub const KIND: &str = "mat.shader";

/// Largest shader file read.
const MAX_SOURCE_BYTES: u64 = 1 << 20;

/// Params of the node itself; the file's header adds its own.
const FIXED: &[&str] =
    &["file", "color", "lighting", "specular", "shininess", "metallic", "roughness", "emit"];

/// The `lighting` choices and the shading each stands for.
const LIGHTING: &[(&str, Shading)] =
    &[("unlit", Shading::Constant), ("phong", Shading::Phong), ("pbr", Shading::Pbr)];

/// Input of `pic0`; `pic1` to `pic3` follow.
const FIRST_PICTURE: usize = 1;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let lighting: Vec<&str> = LIGHTING.iter().map(|(name, _)| *name).collect();
    types.register(FnNodeType::new(
        NodeDesc::new(
            KIND,
            "Runs a custom WGSL material shader. Use `pn_vertex` to move vertices and `pn_surface` to colour the surface. Changes also apply to copies, shadows and the data output. Save to reload the file. Lines starting with `// @param` add controls.",
        )
        .param(
            ParamSpec::file("file", &["wgsl"])
                .doc("The WGSL file, relative to the project directory; saving it reloads the node. It defines `fn pn_vertex(v: PnModelVertex) -> PnModelVertex`, `fn pn_surface(s: PnSurfaceIn) -> PnSurface`, or both"),
        )
        .param(color().doc(
            "Linear RGBA, straight alpha, times the texture input: the colour pn_material(s) starts from. The geometry shows it plainly until the shader has compiled",
        ))
        .param(
            ParamSpec::choice("lighting", &lighting)
                .doc("How pn_material(s) answers the lights; pn_surface may set another in its result's `lighting`")
                .choice_doc("unlit", "the colour as it is, as mat.constant")
                .choice_doc("phong", "a shiny highlight, as mat.phong; black without lights")
                .choice_doc("pbr", "metal or plastic, rough or glossy, as mat.pbr; black without lights"),
        )
        .param(
            ParamSpec::color("specular", [0.5, 0.5, 0.5, 1.0])
                .more()
                .doc("The highlight's colour with lighting phong; alpha is unused"),
        )
        .param(
            ParamSpec::float("shininess", 32.0)
                .clamp(1.0, 4096.0)
                .range(1.0, 512.0)
                .curve(Curve::Log)
                .more()
                .doc("With lighting phong: higher gives a smaller, sharper highlight"),
        )
        .param(
            ParamSpec::float("metallic", 0.0)
                .clamp(0.0, 1.0)
                .more()
                .doc("With lighting pbr: 0 plastic, paint, glass; 1 metal, whose colour tints its reflections"),
        )
        .param(
            ParamSpec::float("roughness", 0.5)
                .clamp(0.0, 1.0)
                .more()
                .doc("With lighting pbr: 0 a mirror, 1 matte"),
        )
        .param(emit())
        .param(sheet_side("sheet_columns", COLUMNS_DOC))
        .param(sheet_side("sheet_rows", ROWS_DOC))
        .input("texture", DataKind::Tex)
        .describe_input("texture", "A picture the colour is multiplied by; pn_surface reads it as s.texture")
        .input_run_of(
            "pic",
            DataKind::Tex,
            PICTURES,
            1,
            "Pictures the shader samples as pic0 to pic3: textureSample(pic0, pn_repeat, s.uv) in pn_surface, textureSampleLevel in pn_vertex. An unwired one reads as white. An input the shader reads stays shown while nothing is wired there",
        )
        .output("out", DataKind::Mat)
        .extra_params(),
        || Box::new(MatShader::default()) as Box<dyn Operator>,
    ))
}

struct MatShader {
    /// The output and its picture on a sphere, as the other `mat` nodes make them.
    look: MatNode,
    slot: AsyncSlot<Arc<MaterialProgram>>,
    current: Option<Arc<MaterialProgram>>,
    watch: Option<FileWatch>,
    /// The current program built pipelines in the background at the last cook.
    building: bool,
}

impl Default for MatShader {
    fn default() -> Self {
        Self {
            look: MatNode::new(Shading::Constant),
            slot: AsyncSlot::default(),
            current: None,
            watch: None,
            building: false,
        }
    }
}

impl Operator for MatShader {
    fn gpu_bytes(&self) -> u64 {
        self.look.gpu_bytes()
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let compiled = self.slot.poll();
        if compiled {
            self.current = self.slot.latest().cloned();
        }
        let gpu = crate::gpu(cx)?;
        let path = cx.resolve_path(cx.text("file")?)?;
        let moved = self.watch.as_ref().is_none_or(|w| w.path() != path);
        // Only a new file name or a change on disk recompiles; params, inputs and time do not.
        let changed = self.watch.as_ref().is_some_and(FileWatch::take_changed);
        if moved || changed {
            if moved {
                self.watch = Some(cx.watch_file(&path));
            }
            let gpu = gpu.clone();
            let label =
                path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into());
            let p = path.clone();
            self.slot.start(cx.spawn(move |_job| {
                let len = std::fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?.len();
                if len > MAX_SOURCE_BYTES {
                    return Err(format!("{}: {len} bytes is too large for a shader", p.display()));
                }
                let source = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                let header = header::parse(&source).map_err(|e| format!("{label}: {e}"))?;
                if header.dispatch != Dispatch::Output {
                    return Err(format!(
                        "{label}: `// @dispatch` is for compute shaders in tex.shader; a material shader runs once per vertex and pixel of the geometry"
                    ));
                }
                // Such a param would silently take the node's own value.
                if let Some(p) = header.params.iter().find(|p| FIXED.contains(&p.name.as_str())) {
                    return Err(format!(
                        "{label}: `{}` is a param of the node itself; give the shader's param another name. The node's own params: {}",
                        p.name,
                        FIXED.join(", ")
                    ));
                }
                let program = MaterialProgram::compile(&gpu, &label, &source, &header.params).map_err(|e| e.0)?;
                Ok(Arc::new(program))
            }));
        }

        // A shader that never compiled fails: geometry drawn with a plain stand-in would hide
        // the error.
        if self.current.is_none()
            && let Some(e) = self.slot.error()
        {
            return Err(CookError::failed(e));
        }
        if let Some(e) = self.slot.error() {
            cx.warn(format!("{e}\n(showing the last version that compiled)"));
        }
        if let Some(program) = &self.current {
            for name in cx.def().params.keys() {
                let name = name.as_str();
                if FIXED.contains(&name) {
                    continue;
                }
                match program.params().iter().find(|p| p.name == name) {
                    None => cx.warn(format!("the shader declares no param `{name}`")),
                    Some(spec) => {
                        if let Some(Err(e)) = cx.param(name).map(|v| spec.check(v)) {
                            cx.warn(format!("{e}; using the default"));
                        }
                    }
                }
            }
            if let Some(w) = program.slow_reads() {
                cx.warn(w);
            }
            if let Some(e) = program.error() {
                cx.warn(format!("{e}\n(drawing as the plain material where the shader is missing)"));
            }
        }

        let lighting = cx.text("lighting")?;
        let Some(&(_, shading)) = LIGHTING.iter().find(|(name, _)| *name == lighting) else {
            return Err(CookError::failed(format!("unknown lighting `{lighting}`")));
        };
        let mut material = Material { shading, ..Material::constant() };
        material.color = rgba(cx, "color")?;
        let [r, g, b, _] = rgba(cx, "specular")?;
        material.specular = [r, g, b];
        material.shininess = cx.float("shininess")? as f32;
        material.metallic = cx.float("metallic")? as f32;
        material.roughness = cx.float("roughness")? as f32;
        let [r, g, b, _] = rgba(cx, "emit")?;
        material.emit = [r, g, b];
        texture(cx, &mut material)?;
        material.sheet = sheet(cx)?;
        // The picture of the material on its sphere lights a pbr surface as mat.pbr does.
        self.look.shading = shading;

        let mut moving = false;
        let mut finished = false;
        if let Some(program) = &self.current {
            let wired = |i: usize| cx.def().inputs.get(i).is_some_and(Option::is_some);
            let mut pictures: [Option<Tex>; PICTURES] = Default::default();
            for (k, slot) in pictures.iter_mut().enumerate() {
                let input = FIRST_PICTURE + k;
                *slot = cx.input_as::<Tex>(input).cloned();
                if slot.is_none() && wired(input) && program.uses_picture(k) {
                    // Still on its way: wait, so the geometry never shows a frame drawn with white.
                    if !cx.input_stuck(input) {
                        return Err(CookError::Pending);
                    }
                    cx.warn(format!("the picture on `pic{k}` failed upstream: the shader reads white there"));
                }
            }
            let (seconds, frame) = if program.uses_time() {
                let t = cx.time();
                (t.seconds(), t.frame)
            } else {
                (0.0, 0)
            };
            moving = program.uses_time();
            let param = |name: &str| cx.param(name).cloned();
            material.program = Some(ProgramUse::new(program.clone(), &param, pictures, seconds, frame));
            // A render that asked for pipelines the first compile did not build (culling,
            // wireframes) draws the plain material until they are there: one more output then
            // makes it draw again.
            let building = program.building();
            finished = self.building && !building;
            self.building = building;
        }
        let renew = cx.first_cook()
            || cx.params_changed()
            || cx.inputs_changed()
            || compiled
            || finished
            || moving
            || self.look.behind;
        if !renew {
            return Ok(Cooked::Unchanged);
        }
        self.look.publish(cx, gpu, Arc::new(material), compiled || finished, moving)
    }

    fn job_status(&self) -> Option<JobStatus> {
        Some(self.slot.status())
    }

    fn time_dependent(&self) -> Option<bool> {
        // Cooks every frame while pipelines are built in the background, and once after, so it
        // notices when they are done.
        Some(self.building || self.current.as_ref().is_some_and(|p| p.uses_time() || p.building()))
    }

    fn params(&self) -> Option<Vec<ParamSpec>> {
        self.current.as_ref().map(|p| p.params().to_vec())
    }

    fn reads_inputs(&self) -> u64 {
        let Some(p) = &self.current else { return 0 };
        (0..PICTURES).filter(|k| p.uses_picture(*k)).fold(0, |mask, k| mask | 1 << (FIRST_PICTURE + k))
    }
}
