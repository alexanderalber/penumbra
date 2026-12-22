//! `tex.shader`: a WGSL file in the project, hot reloaded. Its header declares parameters and
//! pixel density ([`penumbra_gpu::header`]); the conventions it can use (inputs, time,
//! samplers, noise) are in [`penumbra_gpu::pass`]. A file whose `main` is a compute entry point
//! runs as a compute shader, writing its outputs as storage textures anywhere.
//!
//! Reading and compiling run off the cook thread, so saving a shader during a show costs the
//! show nothing. A version that does not compile leaves the last good one running, with the
//! compiler's message as the node's warning.

use std::sync::Arc;

use penumbra_core::{Error, ParamSpec};
use penumbra_gpu::header::{self, Header};
use penumbra_gpu::pass::OUTPUTS;
use penumbra_gpu::{Pass, PassInput, Tex, TexRing, TextureFormat};
use penumbra_graph::{
    AsyncSlot, CookContext, CookError, Cooked, Data, DataKind, Density, FileWatch, FnNodeType, JobStatus,
    NodeDef, NodeDesc, NodeTypes, Operator,
};

/// Largest shader file read.
const MAX_SOURCE_BYTES: u64 = 1 << 20;

/// Parameters every shader node has; the header adds its own.
const FIXED: &[&str] =
    &["file", "resolution", "width", "height", super::KEEP_SIZE, "iterations", "format", "bypass"];

/// Most passes per cook. A cheap simulation step costs roughly 0.2 ms per pass at 1920 x 1080
/// on a desktop GPU, so 64 passes still fit a 60 fps frame there; a bound value gone wild cannot
/// stall the show for longer than that.
const MAX_ITERATIONS: i64 = 64;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "tex.shader",
            "An effect or generator of your own, written as a WGSL shader in a file; reloads when saved, its `// @param` lines become params. A compute shader writes its pixels anywhere",
        )
        .param(
            ParamSpec::file("file", &["wgsl"])
                .doc("The WGSL file, relative to the project directory; saving it reloads the node"),
        )
        .param(
            ParamSpec::choice("resolution", &["input", "custom"])
                .doc("Where the output's size comes from")
                .choice_doc("input", "in0's size; width and height while in0 is unconnected")
                .choice_doc("custom", "width and height, whatever is wired"),
        )
        .param(super::width_param().doc(
            "Width of the output in pixels, used with resolution custom or without in0. res.optimize may change it unless keep_size is on",
        ))
        .param(super::height_param().doc(
            "Height of the output in pixels, used with resolution custom or without in0. res.optimize may change it unless keep_size is on",
        ))
        .param(super::keep_size())
        .param(
            ParamSpec::int("iterations", 1)
                .clamp(1.0, MAX_ITERATIONS as f64)
                .range(1.0, 16.0)
                .more()
                .doc(
                    "How often the shader runs per cook, TouchDesigner's Passes. From the second pass on, in0 is the pass before, and with several outputs in1 is out1 of the pass before, and so on. The shader reads its pass as pn.iteration, from 0. For simulations that take several steps a frame. In a loop that a tex.feedback's `repeat` runs several times, pn.iteration counts on over the runs",
                ),
        )
        .param(
            ParamSpec::bool("bypass", false)
                .more()
                .doc(
                    "While on, the output is in0 as it is and no pass runs, TouchDesigner's Bypass flag. With several outputs, out1 is in1, and so on. Bind a simulation's pause to it: a step whose in0 is its own last frame then holds the picture and costs nothing. While in0 is unwired the shader runs as usual",
                ),
        )
        .param(super::format::param(
            "Number format of every output and of every pass, TouchDesigner's Pixel Format. Use 32f for simulation state that 16f rounds away. 32f takes twice the memory of 16f. 8 takes half and clips values to 0 to 1: no use for simulation state. All outputs share the format: 4 outputs fit in 8 or 16f, 2 in 32f",
        ))
        .input_run_of(
            "in",
            DataKind::Tex,
            penumbra_gpu::pass::INPUTS,
            1,
            "The pictures the shader reads as in0 to in7. An unwired one reads as transparent black. An input the shader reads stays shown while nothing is wired there",
        )
        .output_run(
            "out",
            DataKind::Tex,
            OUTPUTS,
            "A picture the shader writes",
        )
        .describe_output("out", "The picture main returns at @location(0), or writes to out0 as a compute shader")
        .describe_output(
            "out1",
            "The picture at @location(1) of the struct main returns, or out1 of a compute shader. Shown while the shader writes it or something is wired. Transparent black while the shader does not write it",
        )
        .describe_output("out2", "The picture at @location(2), as out1")
        .describe_output("out3", "The picture at @location(3), as out1")
        .lazy_output("out1")
        .lazy_output("out2")
        .lazy_output("out3")
        .extra_params(),
        || Box::new(Shader::default()) as Box<dyn Operator>,
    ))
}

#[derive(Clone)]
struct Compiled {
    pass: Arc<Pass>,
    header: Header,
}

impl Shader {
    /// Output `k` while nothing is rendered into it: transparent black of `size` while something
    /// reads it, otherwise nothing ([`Data::skipped`]).
    fn unwritten(
        &mut self,
        cx: &CookContext<'_>,
        gpu: &penumbra_gpu::Gpu,
        k: usize,
        size: (u32, u32),
        format: TextureFormat,
    ) -> Result<Data, CookError> {
        let Some(slot) = self.blank.get_mut(k) else { return Ok(Data::skipped(DataKind::Tex)) };
        if !cx.output_wanted(k) {
            *slot = None;
            return Ok(Data::skipped(DataKind::Tex));
        }
        // The same result as last time, so its readers do not recook.
        if let Some(d) =
            slot.as_ref().filter(|d| d.get::<Tex>().is_some_and(|t| t.size() == size && t.format() == format))
        {
            return Ok(d.clone());
        }
        // A new texture reads as zeros until something renders into it.
        let t = Tex::new_in(gpu, size.0, size.1, format, "tex.shader unwritten")?;
        let d = Data::new(DataKind::Tex, t);
        *slot = Some(d.clone());
        Ok(d)
    }
}

#[derive(Default)]
struct Shader {
    slot: AsyncSlot<Compiled>,
    current: Option<Compiled>,
    watch: Option<FileWatch>,
    /// The last pass's pictures, one ring per output.
    rings: [TexRing; OUTPUTS],
    /// The passes before the last when `iterations` is above 1, one ring per output.
    middle: [TexRing; OUTPUTS],
    /// Transparent black for an output that something reads and the shader does not write,
    /// never rendered into. Kept as the result handed out, so it stays the same result.
    blank: [Option<Data>; OUTPUTS],
    /// The format of the compile started last.
    asked: Option<TextureFormat>,
    palettes: crate::palette::Palettes,
}

impl Operator for Shader {
    fn gpu_bytes(&self) -> u64 {
        let rings: u64 = self.rings.iter().chain(&self.middle).map(TexRing::bytes).sum();
        let scratch = self.current.as_ref().map_or(0, |c| c.pass.bytes());
        rings
            + scratch
            + self.blank.iter().flatten().filter_map(Data::get::<Tex>).map(Tex::bytes).sum::<u64>()
    }

    fn trim(&mut self) {
        for ring in self.rings.iter_mut().chain(&mut self.middle) {
            ring.trim();
        }
        self.blank = Default::default();
        if let Some(c) = &self.current {
            c.pass.trim();
        }
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        if self.slot.poll() {
            self.current = self.slot.latest().cloned();
        }
        let gpu = super::gpu(cx)?;
        let path = cx.resolve_path(cx.text("file")?)?;
        let format = super::format::asked(cx, gpu)?;
        let moved = self.watch.as_ref().is_none_or(|w| w.path() != path);
        // Only a new file name, a change on disk or another format recompiles; params, inputs
        // and time do not. The format is part of the pipeline.
        let changed = self.watch.as_ref().is_some_and(FileWatch::take_changed);
        if moved || changed || self.asked != Some(format) {
            self.asked = Some(format);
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
                // Such a param would silently take the node's own value.
                if let Some(p) = header.params.iter().find(|p| FIXED.contains(&p.name.as_str())) {
                    return Err(format!(
                        "{label}: `{}` is a param of the node itself; give the shader's param another name. The node's own params: {}",
                        p.name,
                        FIXED.join(", ")
                    ));
                }
                let pass = Pass::compile_dispatch(&gpu, &label, &source, &header.params, format, header.dispatch)
                    .map_err(|e| e.0)?;
                Ok(Compiled { pass: Arc::new(pass), header })
            }));
        }

        // A shader that never compiled fails, bypassed or not: a paused simulation with a broken
        // step shows the error, and so does the component around it. This comes before `bypass`
        // is read, so a shader that declares `bypass` itself gets the error naming the clash.
        if self.current.is_none()
            && let Some(e) = self.slot.error()
        {
            return Err(CookError::failed(e));
        }

        // Bypassed: in0 goes out unchanged, and out<k> is in<k>. The compile above still
        // starts, so the shader is ready when bypass goes off. Each output is the very result
        // its input holds, so readers recook only when that input changes.
        let texture = |k: usize| cx.input(k).filter(|d| d.get::<Tex>().is_some());
        let wired = |i: usize| cx.def().inputs.get(i).is_some_and(Option::is_some);
        let bypass = cx.bool("bypass")?;
        // A wired input that has no picture yet but will have one: wait, rather than show the
        // shader's own picture for in0 or transparent black for another. Of the others only one
        // whose output is read counts. An in0 that is not wired, or whose node failed, has
        // nothing to hand on, and the shader runs.
        let coming = |k: usize| cx.input(k).is_none() && wired(k) && !cx.input_stuck(k);
        if bypass && (coming(0) || (1..OUTPUTS).any(|k| cx.output_wanted(k) && coming(k))) {
            return Err(CookError::Pending);
        }
        if bypass
            && let Some(first) = texture(0)
            && let Some(t) = first.get::<Tex>()
        {
            if let Some(e) = self.slot.error() {
                cx.warn(format!("{e}\n(bypassed; the last version that compiled runs when bypass goes off)"));
            }
            let (w, h) = t.size();
            let format = t.format();
            let mut outs = vec![first.clone()];
            for k in 1..OUTPUTS {
                outs.push(match texture(k) {
                    Some(d) => d.clone(),
                    None => self.unwritten(cx, gpu, k, (w, h), format)?,
                });
            }
            return Ok(Cooked::Outputs(outs));
        }

        let Some(current) = &self.current else { return Err(CookError::Pending) };
        if let Some(e) = self.slot.error() {
            cx.warn(format!("{e}\n(showing the last version that compiled)"));
        }
        if let Some(w) = current.pass.slow_reads() {
            cx.warn(w);
        }
        for name in cx.def().params.keys() {
            let name = name.as_str();
            if FIXED.contains(&name) {
                continue;
            }
            match current.header.params.iter().find(|p| p.name == name) {
                None => cx.warn(format!("the shader declares no param `{name}`")),
                Some(spec) => {
                    if let Some(Err(e)) = cx.param(name).map(|v| spec.check(v)) {
                        cx.warn(format!("{e}; using the default"));
                    }
                }
            }
        }

        let inputs = super::inputs(cx);
        let from_input = cx.text("resolution")? == "input";
        // A wired input whose node has no picture yet but will have one (a shader still
        // compiling, a file still loading): wait, rather than show a frame drawn from the empty
        // stand-in. An input whose node failed reads as the stand-in, so the shader keeps
        // running. With resolution input, in0 sets the size, so the shader waits for it even
        // when the shader does not read it.
        let waiting = |i: usize| {
            inputs.get(i).is_some_and(Option::is_none)
                && wired(i)
                && !cx.input_stuck(i)
                && (current.pass.uses_input(i) || (i == 0 && from_input))
        };
        if (0..inputs.len()).any(waiting) {
            return Err(CookError::Pending);
        }
        let (w, h) = match inputs.first().copied().flatten() {
            Some(t) if from_input => t.size(),
            // in0's node failed: no size to take, and none of its own to make up.
            None if from_input && wired(0) => return Err(CookError::Pending),
            _ => (super::side(cx, "width")?, super::side(cx, "height")?),
        };
        let (seconds, frame) = if current.pass.uses_time() {
            let t = cx.time();
            (t.seconds(), t.frame)
        } else {
            (0.0, 0)
        };
        // 0 and below run once, like 1.
        let iterations = u32::try_from(cx.int("iterations")?.clamp(1, MAX_ITERATIONS)).unwrap_or(1);
        // In a loop that runs several times per frame, the passes count on over the runs.
        let (run, runs) = cx.run();
        let palettes = self.palettes.pass_values(cx, &current.header.params);
        let param = |name: &str| palettes.get(name).cloned().or_else(|| cx.param(name).cloned());
        // Every pass renders at the output's size, so from the second pass on in0 has that size
        // too, whatever size the wired in0 has. out<k> of a pass is in<k> of the next.
        let pass = current.pass.clone();
        let format = pass.format();
        let targets = pass.outputs();
        let mut previous: Vec<Option<Tex>> = Vec::new();
        for i in 0..iterations {
            let last = i + 1 == iterations;
            let rings = if last { &mut self.rings } else { &mut self.middle };
            let mut made: Vec<Option<Tex>> = Vec::with_capacity(targets);
            for (k, ring) in rings.iter_mut().enumerate().take(targets) {
                // The compiled pass's format: until a new format has compiled, the old one.
                made.push(if !pass.writes_output(k) {
                    None
                } else if pass.storage_targets() {
                    Some(ring.next_storage_in(gpu, w, h, format, "tex.shader")?)
                } else {
                    Some(ring.next_in(gpu, w, h, format, "tex.shader")?)
                });
            }
            let mut ins = inputs.clone();
            for (k, p) in previous.iter().enumerate().take(penumbra_gpu::pass::INPUTS) {
                let Some(p) = p else { continue };
                if ins.len() <= k {
                    ins.resize(k + 1, None);
                }
                if let Some(slot) = ins.get_mut(k) {
                    *slot = Some(p);
                }
            }
            let input = PassInput { inputs: &ins, seconds, frame, param: &param };
            let refs: Vec<Option<&Tex>> = made.iter().map(Option::as_ref).collect();
            pass.render_targets(
                gpu,
                &refs,
                &input,
                run.saturating_mul(iterations).saturating_add(i),
                runs.saturating_mul(iterations),
            )?;
            previous = made;
        }
        for k in 0..OUTPUTS {
            let written = pass.writes_output(k);
            if let Some(ring) = self.middle.get_mut(k)
                && (iterations == 1 || !written)
            {
                // Back to one pass, or an output the shader stopped writing: its textures go.
                ring.trim();
            }
            if let Some(ring) = self.rings.get_mut(k)
                && !written
            {
                ring.trim();
            }
        }
        if previous.iter().all(Option::is_none) {
            return Err(CookError::failed("the shader ran no pass"));
        }
        let mut outs = Vec::with_capacity(OUTPUTS);
        for k in 0..OUTPUTS {
            outs.push(match previous.get_mut(k).and_then(Option::take) {
                Some(t) => Data::new(DataKind::Tex, t),
                None => self.unwritten(cx, gpu, k, (w, h), format)?,
            });
        }
        Ok(Cooked::Outputs(outs))
    }

    fn job_status(&self) -> Option<JobStatus> {
        Some(self.slot.status())
    }

    fn time_dependent(&self) -> Option<bool> {
        Some(self.current.as_ref().is_some_and(|c| c.pass.uses_time()))
    }

    fn params(&self) -> Option<Vec<ParamSpec>> {
        self.current.as_ref().map(|c| c.header.params.clone())
    }

    fn reads_inputs(&self) -> u64 {
        let Some(c) = &self.current else { return 0 };
        (0..penumbra_gpu::pass::INPUTS).filter(|i| c.pass.uses_input(*i)).fold(0, |mask, i| mask | 1 << i)
    }

    fn writes_outputs(&self) -> u64 {
        let Some(c) = &self.current else { return 1 };
        (0..OUTPUTS).filter(|k| c.pass.writes_output(*k)).fold(0, |mask, k| mask | 1 << k)
    }

    fn density(&self, _def: &NodeDef, _desc: &NodeDesc, _input: usize) -> Density {
        Density::needs([self.current.as_ref().map_or(1.0, |c| c.header.density); 2])
    }

    fn sets_size(&self, def: &NodeDef, desc: &NodeDesc) -> bool {
        let custom = def.param(desc, "resolution").and_then(|v| v.as_str()) == Some("custom");
        custom || def.inputs.first().is_none_or(Option::is_none)
    }
}
