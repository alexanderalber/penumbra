//! The parts of one render: its draws and the orders the passes take them in, the pipelines it
//! uses, the measuring pass's targets, and the encoding of the shadow, ambient occlusion and main
//! passes. Draws whose material has a program ([`super::MaterialProgram`]) draw with that
//! program's pipelines where it has all a render needs, and with the built-in ones until then.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use penumbra_core::Error;

use super::mips::{Mipped, Sampled};
use super::{
    AO_BYTES, DEPTH, FRAME_BYTES, Light, Look, MAPS, MAX_DRAWS, MAX_PROJECTORS, MEASURE, MaterialProgram,
    Measurement, OPAQUE, Pass, PipelineKey, Pipelines, Pipes, Placed, Relief, Renderer, Shape, Stage,
    Surface, TIME_BYTES, View, draw_slot, measure_size,
};
use crate::deferred::Staged;
use crate::finer::Finer;
use crate::geo::{Faces, Geo, Instances, Material, Shading, normal_matrix};
use crate::{Gpu, Tex};

/// One run of a part and material, with its uniforms.
pub(super) struct DrawCall {
    model: usize,
    first: u32,
    count: u32,
    slot: u32,
    texture: Option<Tex>,
    /// Drawn once per instance; `None`: once.
    instances: Option<Arc<Instances>>,
    /// Can show see-through pixels: drawn again, sorted, after the opaque ones.
    clear: bool,
    /// Drawn as the edges of its triangles, from the model's wireframe vertices.
    wire: bool,
    /// The finer copy a height map moves, drawn in the model's place.
    finer: Option<Arc<Finer>>,
    /// Shows nothing but hides what is behind it: drawn before everything else.
    occluder: bool,
    /// An occluder that shows black. It draws after the occluders that show nothing: one of
    /// those in front of it leaves the colour as it is, so black drawn first would stay.
    covers: bool,
    /// A wireframe with hidden faces: drawn after everything else in the colour, data and
    /// measuring passes, its faces' depth first, then its lines where that is the nearest.
    hides: bool,
    /// Drawn in the shadow and tint passes.
    shadows: bool,
    /// Adds its colour to what lies behind it ([`Instances::add`]): drawn after everything
    /// else in the colour pass only.
    adds: bool,
    /// Distance of its middle along the view, for the sorting.
    depth: f64,
    /// Its material's program: an index into [`Calls::programs`], and its slot of time and
    /// params (0: the slot of zeros).
    program: Option<usize>,
    program_slot: u32,
    /// The program's pictures, or a built-in material's maps: the height map in the first, then
    /// those of [`Material::maps`].
    pictures: [Option<Sampled>; MAPS],
}

impl DrawCall {
    fn shape(&self) -> Shape {
        match (self.wire, &self.finer) {
            (true, _) => Shape::Wire,
            (false, Some(_)) => Shape::Moved,
            (false, None) => Shape::Whole,
        }
    }

    /// A sprite or a line: a flat ribbon or square that faces the viewer, whichever way it is wound.
    fn flat(&self) -> bool {
        self.instances.as_ref().is_some_and(|i| i.world_sized())
    }
}

/// The faces [`Pass::Add`] leaves out where `look` culls: never those of sprites and lines (`flat`).
fn add_cull(look: &Look, flat: bool) -> Option<wgpu::Face> {
    (look.cull && !flat).then_some(wgpu::Face::Back)
}

/// A render's draws, their uniforms, and the orders the passes draw them in (indices into
/// `calls`).
pub(super) struct Calls {
    calls: Vec<DrawCall>,
    /// The draws' uniforms, one slot of `align` bytes each.
    pub(super) bytes: Vec<u8>,
    pub(super) align: u64,
    /// The material programs the draws use, each once.
    programs: Vec<Arc<MaterialProgram>>,
    /// Their time and params: per slot `2 align` bytes, the time at its start and the params
    /// `align` after; slot 0 zeros, for every draw without a program.
    pub(super) program_bytes: Vec<u8>,
    /// Everything but the wireframes with hidden faces, occluders first: they leave the colour as
    /// it is, so what was drawn before them would show through. Among them the black covers
    /// come last.
    rest: Vec<usize>,
    /// Wireframes with hidden faces, which the colour, data and measuring passes draw last.
    hiding: Vec<usize>,
    /// See-through draws, farthest first.
    behind: Vec<usize>,
    /// Draws that add their colour, after the see-through ones.
    adding: Vec<usize>,
    /// What casts shadows: whole, and the see-through draws among it tinting the light.
    casting: Vec<usize>,
    pub(super) tinting: Vec<usize>,
}

impl Calls {
    /// For each draw of copies whose number is kept on the GPU ([`Instances::live`]), the
    /// arguments of an indirect draw, without that number yet ([`Calls::count_copies`]). `None` for
    /// every other draw.
    pub(super) fn indirect(&self, gpu: &Gpu) -> Vec<Option<wgpu::Buffer>> {
        self.calls
            .iter()
            .map(|c| {
                self.live(c)?;
                // Vertices or indices, copies (filled in below), the first, then zeros.
                let words: &[u32] =
                    if c.wire { &[c.count, 0, c.first, 0] } else { &[c.count, 0, c.first, 0, 0] };
                let args = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                    label: Some("render indirect"),
                    size: (words.len() * 4) as u64,
                    usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                gpu.queue().write_buffer(&args, 0, bytemuck::cast_slice(words));
                Some(args)
            })
            .collect()
    }

    /// The buffer that holds the number of copies `call` draws, and at which byte.
    fn live<'a>(&self, call: &'a DrawCall) -> Option<(&'a crate::Buffer, u64)> {
        let instances = call.instances.as_ref()?;
        let live = instances.live.as_ref()?;
        // Lines of two points each draw a copy per line, whose number is the second word.
        let word = if instances.lines.is_some_and(|l| l.pairs) { 4 } else { 0 };
        (live.bytes() >= word + 4).then_some((live, word))
    }

    /// Copies the numbers of copies into the arguments [`Calls::indirect`] made: the GPU draws as many
    /// as there are, and none past them.
    pub(super) fn count_copies(&self, encoder: &mut wgpu::CommandEncoder, args: &[Option<wgpu::Buffer>]) {
        for (call, args) in self.calls.iter().zip(args) {
            if let (Some((live, word)), Some(args)) = (self.live(call), args) {
                encoder.copy_buffer_to_buffer(live.buffer(), word, args, 4, 4);
            }
        }
    }

    /// One draw per run of a part and material of `geo`, seen through `view`; `texture` is the
    /// input texture for [`Surface::Texture`]. `finer` holds per item the finer copy to draw in
    /// its model's place, where a height map moves it. Uniform slots are `align` bytes apart.
    pub(super) fn new(
        geo: &Geo,
        finer: &[Option<Relief>],
        view: &View,
        look: &Look,
        texture: Option<&Tex>,
        align: u64,
    ) -> Result<Self, Error> {
        // Materials show only where the surface is theirs; parts, uv and normals are whole.
        let shows_material = matches!(look.surface, Surface::Material | Surface::Texture);
        let mut calls = Vec::new();
        let mut bytes: Vec<u8> = Vec::new();
        let mut programs: Vec<Arc<MaterialProgram>> = Vec::new();
        let mut program_bytes = vec![0u8; 2 * align as usize];
        for (index, item) in geo.items.iter().enumerate() {
            let model = &item.model;
            let normals = normal_matrix(&item.world);
            // A height map moves the vertices whatever the surface shows, as a program does.
            let relief = finer.get(index).and_then(Option::as_ref);
            let finer = relief.map(|r| &r.finer);
            let moved = item.material.as_deref().zip(finer.map(Arc::as_ref));
            for (k, run) in model.runs.iter().enumerate() {
                if calls.len() >= MAX_DRAWS {
                    return Err(Error::new(format!("more than {MAX_DRAWS} draws")));
                }
                let at = if relief.is_some_and(|r| r.whole) { run.at } else { k };
                let r = finer.and_then(|f| f.ranges.get(at)).unwrap_or(&run.range);
                let file = model.materials().get(r.material as usize);
                let plain = Material::constant();
                // The geometry's material where the surface shows one; parts, uv and normals
                // are flat.
                let m = match item.material.as_deref() {
                    Some(m) if shows_material => m,
                    _ => &plain,
                };
                // A program moves the vertices whatever the surface shows; its pn_surface counts
                // only where the material shows.
                let used = item.material.as_deref().and_then(|m| m.program.as_ref());
                let program = used.map(|u| {
                    programs.iter().position(|p| Arc::ptr_eq(p, &u.program)).unwrap_or_else(|| {
                        programs.push(u.program.clone());
                        programs.len() - 1
                    })
                });
                let program_slot = match used {
                    Some(u) => {
                        let slot = program_bytes.len() / (2 * align as usize);
                        program_bytes.extend(u.time_bytes());
                        program_bytes.resize(program_bytes.len() + align as usize - TIME_BYTES as usize, 0);
                        program_bytes.extend(u.params.iter().take(align as usize));
                        program_bytes.resize((slot + 1) * 2 * align as usize, 0);
                        u32::try_from(slot).unwrap_or(0)
                    }
                    None => 0,
                };
                let pictures = match used {
                    Some(u) => {
                        let mut own = u.pictures.iter().map(|t| t.clone().map(Sampled::plain));
                        std::array::from_fn(|_| own.next().flatten())
                    }
                    None => {
                        let height = moved.map_or(m.relief(), |(by, _)| by.moves());
                        let numbers = |t: Option<&Tex>| t.cloned().map(Sampled::numbers);
                        let [normal, occlusion, emit, roughness, metallic] = m.maps();
                        [
                            // Its decoding is undone where it is read, after its levels are made.
                            height.cloned().map(Sampled::plain),
                            numbers(normal),
                            numbers(occlusion),
                            emit.cloned().map(Sampled::plain),
                            numbers(roughness),
                            numbers(metallic),
                        ]
                    }
                };
                let surface_hook = shows_material && used.is_some_and(|u| u.program.has_surface());
                let wire = m.wire.is_some();
                let occluder = m.shading == Shading::Occluder && !look.shade_all;
                let hides = m.wire.is_some_and(|w| w.faces == Faces::Hidden);
                let inst = item.instances.as_deref();
                let adds = !occluder && !hides && (m.add || inst.is_some_and(|i| i.add));
                // A copy may be see-through where its material is not.
                let fades = shows_material
                    && m.shading != Shading::Occluder
                    && (item.copy.opacity < OPAQUE || inst.is_some_and(|i| i.opacity.is_some()));
                // A soft sprite's edge is see-through.
                let soft = inst.is_some_and(|i| i.face_camera && i.lines.is_none() && i.softness > 0.0);
                // Filled faces are see-through where their colour is.
                let fill_clear = m.wire.is_some_and(|w| w.faces == Faces::Open || w.fill[3] < OPAQUE);
                // A geometry's material replaces the file's colour and textures; without one
                // the file's show as they are.
                let tex = match (look.surface, item.material.as_deref()) {
                    (Surface::Material, Some(m)) => m.texture.clone(),
                    (Surface::Material, None) => file
                        .and_then(|mat| mat.texture)
                        .and_then(|t| model.textures.get(t as usize).cloned().flatten()),
                    (Surface::Texture, _) => texture.cloned(),
                    _ => None,
                };
                let color = match (look.surface, item.material.as_deref()) {
                    (Surface::Material, None) => file.map_or([1.0; 4], |mat| mat.color),
                    _ => m.color,
                };
                // A texture may hold see-through texels anywhere; a colour says so itself. A
                // wireframe is mostly see-through, an occluder never.
                let clear = !occluder
                    && !hides
                    && (fill_clear
                        || soft
                        || fades
                        || surface_hook
                        || match look.surface {
                            Surface::Material => color[3] < OPAQUE || tex.is_some(),
                            Surface::Texture => tex.is_some(),
                            _ => false,
                        });
                let center = run.bounds.map_or([0.0; 3], |b| b.center()).map(f64::from);
                let [cx, cy, cz] = crate::geo::transform(&item.world, center);
                let z = view.view_z;
                let depth = z[0] * cx + z[1] * cy + z[2] * cz + z[3];
                let slot = calls.len() as u32;
                bytes.resize(slot as usize * align as usize, 0);
                bytes.extend(draw_slot(
                    &item.world,
                    &normals,
                    color,
                    m,
                    occluder,
                    item.part_offset.saturating_add(r.part),
                    item.instances.as_deref(),
                    moved,
                    adds,
                    item.copy,
                ));
                calls.push(DrawCall {
                    model: index,
                    first: r.first,
                    count: r.count,
                    slot,
                    texture: tex,
                    instances: item.instances.clone(),
                    clear,
                    wire,
                    finer: finer.cloned(),
                    occluder,
                    covers: occluder && m.cover,
                    hides,
                    shadows: m.shadows && !adds,
                    adds,
                    depth: if depth.is_finite() { depth } else { 0.0 },
                    program,
                    program_slot,
                    pictures,
                });
            }
        }
        let pick = |f: fn(&DrawCall) -> bool| -> Vec<usize> {
            (0..calls.len()).filter(|k| calls.get(*k).is_some_and(f)).collect()
        };
        let mut order: Vec<usize> = (0..calls.len()).collect();
        // Draws of one program together, so the passes switch pipelines seldom.
        order.sort_by_key(|k| {
            calls.get(*k).map_or((true, false, None), |c| (!c.occluder, c.covers, c.program))
        });
        let hiding = pick(|c| c.hides);
        let adding = pick(|c| c.adds);
        let rest = order.into_iter().filter(|k| !hiding.contains(k) && !adding.contains(k)).collect();
        let mut behind = pick(|c| c.clear && !c.adds);
        behind.sort_by(|a, b| {
            let depth = |k: &usize| calls.get(*k).map_or(0.0, |c| c.depth);
            depth(b).total_cmp(&depth(a))
        });
        let casting = pick(|c| c.shadows);
        let tinting = behind.iter().copied().filter(|k| calls.get(*k).is_some_and(|c| c.shadows)).collect();
        Ok(Self {
            calls,
            bytes,
            align,
            programs,
            program_bytes,
            rest,
            hiding,
            behind,
            adding,
            casting,
            tinting,
        })
    }

    /// The textures the draws sample, maps and programs' pictures included, a texture as often as draws
    /// name it.
    pub(super) fn textures(&self) -> impl Iterator<Item = Sampled> {
        self.calls.iter().flat_map(|c| {
            c.texture.iter().cloned().map(Sampled::plain).chain(c.pictures.iter().flatten().cloned())
        })
    }

    /// The pipelines this render needs once its height maps move their surfaces, for building them
    /// beforehand; at most one or two more than it will ask for.
    pub(super) fn moved_keys(&self, look: &Look, wanted: Wanted) -> Vec<PipelineKey> {
        let cull = look.cull.then_some(wgpu::Face::Back);
        let mut keys = vec![(wanted.samples, Pass::Solid, cull)];
        if !self.behind.is_empty() && look.cull {
            keys.push((wanted.samples, Pass::Blend, cull));
        } else if !self.behind.is_empty() {
            keys.extend(
                [wgpu::Face::Front, wgpu::Face::Back].map(|f| (wanted.samples, Pass::Blend, Some(f))),
            );
        }
        let extra = [
            // A height map moves no sprite and no line.
            (!self.adding.is_empty(), Pass::Add, add_cull(look, false)),
            (wanted.data, Pass::Data, cull),
            (wanted.measure, Pass::Measure, cull),
            (wanted.shadows, Pass::Shadow, None),
            (wanted.tinted, Pass::Tint, None),
            (wanted.ao, Pass::Prepass, cull),
        ];
        keys.extend(
            extra
                .iter()
                .filter(|(on, ..)| *on)
                .map(|(_, pass, cull)| (if *pass == Pass::Add { wanted.samples } else { 1 }, *pass, *cull)),
        );
        keys.into_iter().map(|(n, pass, cull)| (n, pass, cull, Shape::Moved, Stage::Draw)).collect()
    }

    /// The wireframe vertices of every model drawn as one.
    pub(super) fn wires(&self, gpu: &Gpu, geo: &Geo) -> Result<HashMap<usize, wgpu::Buffer>, Error> {
        let mut wires = HashMap::new();
        for c in self.calls.iter().filter(|c| c.wire) {
            if let (false, Some(item)) = (wires.contains_key(&c.model), geo.items.get(c.model)) {
                wires.insert(c.model, item.model.wire(gpu)?);
            }
        }
        Ok(wires)
    }
}

/// Which passes a render draws besides the colour pass, and the colour pass's samples.
#[derive(Clone, Copy, Debug)]
pub(super) struct Wanted {
    pub(super) samples: u32,
    pub(super) data: bool,
    pub(super) measure: bool,
    /// A light casts shadows.
    pub(super) shadows: bool,
    /// ... and something see-through tints them.
    pub(super) tinted: bool,
    pub(super) ao: bool,
}

/// The pipelines one render uses; `None` for the passes it leaves out.
pub(super) struct RenderPipes {
    color: Pipes,
    data: Option<Pipes>,
    measure: Option<Pipes>,
    shadow: Option<Pipes>,
    tint: Option<Pipes>,
    prepass: Option<Pipes>,
    /// For the see-through draws: one with culling; without, each draw twice, its back faces
    /// then its front faces (a closed glass body shows its far side through its near one).
    blend: Vec<Pipes>,
    /// For the draws that add their colour: surfaces, then sprites and lines ([`DrawCall::flat`]).
    add: [Option<Pipes>; 2],
    /// Hidden faces' two steps, per pass that draws them; only wireframes use them.
    solid_stages: Option<(Pipes, Pipes)>,
    data_stages: Option<(Pipes, Pipes)>,
    measure_stages: Option<(Pipes, Pipes)>,
}

/// Where a [`RenderPipes`] takes its pipelines from: the built-in ones, built when asked, or
/// a program's, `None` while one is not built yet.
type Source<'a> = &'a dyn Fn(PipelineKey) -> Result<Option<wgpu::RenderPipeline>, Error>;

impl RenderPipes {
    /// The pipelines for the draws `which` takes (by program: `None` for all); `None` where the
    /// source has not built one of them yet.
    fn new(
        source: Source<'_>,
        stand_in: Option<&dyn Fn(PipelineKey) -> Result<wgpu::RenderPipeline, Error>>,
        look: &Look,
        calls: &Calls,
        wanted: Wanted,
        which: Option<usize>,
    ) -> Result<Option<Self>, Error> {
        let taken = |k: &usize| calls.calls.get(*k).is_some_and(|c| which.is_none() || c.program == which);
        let cull = look.cull.then_some(wgpu::Face::Back);
        let any = |shape: Shape| {
            calls.calls.iter().any(|c| (which.is_none() || c.program == which) && c.shape() == shape)
        };
        let (any_wire, any_moved) = (any(Shape::Wire), any(Shape::Moved));
        let missing = std::cell::Cell::new(false);
        let get = |key: PipelineKey| -> Result<wgpu::RenderPipeline, Option<Error>> {
            match source(key) {
                Ok(Some(p)) => Ok(p),
                Ok(None) => {
                    // A stand-in lets every other key be asked for too, so all builds start now.
                    missing.set(true);
                    match stand_in {
                        Some(s) => s(key).map_err(Some),
                        None => Err(None),
                    }
                }
                Err(e) => Err(Some(e)),
            }
        };
        match Self::with(&get, look, calls, wanted, cull, (any_wire, any_moved), &taken) {
            Ok(p) if !missing.get() => Ok(Some(p)),
            Ok(_) | Err(None) => Ok(None),
            Err(Some(e)) => Err(e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn with(
        get: &dyn Fn(PipelineKey) -> Result<wgpu::RenderPipeline, Option<Error>>,
        look: &Look,
        calls: &Calls,
        wanted: Wanted,
        cull: Option<wgpu::Face>,
        (any_wire, any_moved): (bool, bool),
        taken: &dyn Fn(&usize) -> bool,
    ) -> Result<Self, Option<Error>> {
        let pipes = |samples: u32, pass: Pass, cull: Option<wgpu::Face>| -> Result<Pipes, Option<Error>> {
            let of = |shape| get((samples, pass, cull, shape, Stage::Draw));
            Ok(Pipes {
                plain: of(Shape::Whole)?,
                wire: any_wire.then(|| of(Shape::Wire)).transpose()?,
                moved: any_moved.then(|| of(Shape::Moved)).transpose()?,
            })
        };
        let some = |on: bool,
                    samples: u32,
                    pass: Pass,
                    cull: Option<wgpu::Face>|
         -> Result<Option<Pipes>, Option<Error>> {
            if on { pipes(samples, pass, cull).map(Some) } else { Ok(None) }
        };
        let stages = |on: bool, samples: u32, pass: Pass| -> Result<Option<(Pipes, Pipes)>, Option<Error>> {
            if !on || !calls.hiding.iter().any(taken) {
                return Ok(None);
            }
            let wire = |stage| -> Result<Pipes, Option<Error>> {
                let p = get((samples, pass, cull, Shape::Wire, stage))?;
                Ok(Pipes { plain: p.clone(), wire: Some(p), moved: None })
            };
            Ok(Some((wire(Stage::Hide)?, wire(Stage::Over)?)))
        };
        let blend = if !calls.behind.iter().any(taken) {
            Vec::new()
        } else if look.cull {
            vec![pipes(wanted.samples, Pass::Blend, cull)?]
        } else {
            vec![
                pipes(wanted.samples, Pass::Blend, Some(wgpu::Face::Front))?,
                pipes(wanted.samples, Pass::Blend, Some(wgpu::Face::Back))?,
            ]
        };
        let add = |flat: bool| -> Result<Option<Pipes>, Option<Error>> {
            let drawn = |k: &usize| taken(k) && calls.calls.get(*k).is_some_and(|c| c.flat() == flat);
            let on = calls.adding.iter().any(drawn);
            some(on, wanted.samples, Pass::Add, add_cull(look, flat))
        };
        Ok(Self {
            color: pipes(wanted.samples, Pass::Solid, cull)?,
            data: some(wanted.data, 1, Pass::Data, cull)?,
            measure: some(wanted.measure, 1, Pass::Measure, cull)?,
            // Both faces cast shadows, whatever the colour pass culls.
            shadow: some(wanted.shadows, 1, Pass::Shadow, None)?,
            tint: some(wanted.tinted, 1, Pass::Tint, None)?,
            prepass: some(wanted.ao, 1, Pass::Prepass, cull)?,
            blend,
            add: [add(false)?, add(true)?],
            solid_stages: stages(true, wanted.samples, Pass::Solid)?,
            data_stages: stages(wanted.data, 1, Pass::Data)?,
            measure_stages: stages(wanted.measure, 1, Pass::Measure)?,
        })
    }
}

/// The built-in pipelines one render uses, and per program of [`Calls::programs`] its own
/// where it has every one its draws need (`None`: they draw with the built-in ones).
pub(super) struct AllPipes {
    builtin: RenderPipes,
    programs: Vec<Option<RenderPipes>>,
}

impl AllPipes {
    pub(super) fn new(
        gpu: &Gpu,
        pipelines: &Arc<Pipelines>,
        look: &Look,
        calls: &Calls,
        wanted: Wanted,
    ) -> Result<Self, Error> {
        let builtin_source = |key| pipelines.pipeline(gpu, key).map(Some);
        let builtin = RenderPipes::new(&builtin_source, None, look, calls, wanted, None)?
            .ok_or_else(|| Error::new("the render pipelines are missing"))?;
        let programs = calls
            .programs
            .iter()
            .enumerate()
            .map(|(k, program)| {
                let source = |key| Ok(program.pipeline(gpu, pipelines, key));
                // A program whose pipelines fail draws with the built-in ones, as while it builds.
                let stand_in = |key| pipelines.pipeline(gpu, key);
                RenderPipes::new(&source, Some(&stand_in), look, calls, wanted, Some(k)).ok().flatten()
            })
            .collect();
        Ok(Self { builtin, programs })
    }

    /// The pipelines `calls[k]` draws with.
    fn of(&self, call: &DrawCall) -> &RenderPipes {
        call.program.and_then(|p| self.programs.get(p)).and_then(Option::as_ref).unwrap_or(&self.builtin)
    }
}

/// Picks a pass's pipelines out of a [`RenderPipes`].
type Pick<'a> = &'a dyn Fn(&RenderPipes) -> Option<&Pipes>;

/// The measuring pass's targets and the buffer it is read back through: made anew each time
/// (measurements are rare, at most one per node in flight).
pub(super) struct MeasureTargets {
    size: (u32, u32),
    /// Bytes per row in the buffer.
    padded: u64,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    depth: std::sync::Arc<wgpu::TextureView>,
    buffer: wgpu::Buffer,
}

impl MeasureTargets {
    /// Targets for measuring a render of `size`, at [`measure_size`].
    pub(super) fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self, Error> {
        let msize = measure_size(size);
        let padded = (u64::from(msize.0) * 16).div_ceil(256) * 256;
        let (made, error) = gpu.scoped(|| {
            let target = gpu.device().create_texture(&wgpu::TextureDescriptor {
                label: Some("render measure"),
                size: wgpu::Extent3d { width: msize.0, height: msize.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: MEASURE,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let depth = Renderer::attachment(gpu, msize, DEPTH, 1);
            let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("render measure"),
                size: padded * u64::from(msize.1),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            Self { size: msize, padded, target, view, depth, buffer }
        });
        match error {
            Some(e) => Err(Error::new(format!("cannot create the measuring targets: {e}"))),
            None => Ok(made),
        }
    }

    /// Copies the measuring pass's result into the buffer.
    pub(super) fn copy(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(u32::try_from(self.padded).unwrap_or(u32::MAX)),
                    rows_per_image: Some(self.size.1),
                },
            },
            wgpu::Extent3d { width: self.size.0, height: self.size.1, depth_or_array_layers: 1 },
        );
    }

    /// Starts reading the buffer back, after the submission that copied into it.
    pub(super) fn read_back(self) -> Measurement {
        let state = Arc::new(AtomicU8::new(0));
        let done = state.clone();
        self.buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            done.store(if r.is_ok() { 1 } else { 2 }, Ordering::Release);
        });
        Measurement { buffer: self.buffer, size: self.size, padded: self.padded, state }
    }
}

/// What a renderer makes once and keeps: the samplers and a white texture for free slots.
#[derive(Clone)]
pub(super) struct Shared {
    /// The shadow maps'.
    pub(super) compare: wgpu::Sampler,
    /// The projector pictures', clamped at the edges.
    pub(super) clamp: wgpu::Sampler,
    /// The environment's, around in u.
    pub(super) around: wgpu::Sampler,
    /// The surfaces' textures'.
    pub(super) sampler: wgpu::Sampler,
    pub(super) white: Tex,
}

/// Everything the passes of one render draw with.
pub(super) struct Encoding<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) pipelines: &'a Pipelines,
    pub(super) geo: &'a Geo,
    pub(super) calls: &'a Calls,
    pub(super) wires: &'a HashMap<usize, wgpu::Buffer>,
    pub(super) shared: &'a Shared,
    /// Each draw's texture group.
    pub(super) groups: Vec<wgpu::BindGroup>,
    /// The draws' uniforms; `None` without any draw.
    pub(super) draw_group: Option<wgpu::BindGroup>,
    pub(super) frame_group: wgpu::BindGroup,
    /// Shadow maps, projector pictures, the environment and ambient occlusion.
    pub(super) light_group: wgpu::BindGroup,
    /// The colour pass's background.
    pub(super) background: wgpu::Color,
    /// Per draw, the arguments of an indirect draw where the number of copies is kept on the
    /// GPU ([`Calls::indirect`]).
    pub(super) indirect: Vec<Option<wgpu::Buffer>>,
}

pub(super) fn view_entry(binding: u32, v: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(v) }
}

/// A group of a uniform buffer and a sampler, as the frame layout wants it.
pub(super) fn frame_group(
    device: &wgpu::Device,
    pipelines: &Pipelines,
    frame: &Staged,
    sampler: &wgpu::Sampler,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &pipelines.frame_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: frame.uniform(0, FRAME_BYTES) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

/// One texture group per draw (white without a texture, white for missing instance
/// textures, maps and program pictures), made once per distinct texture, instances and pictures; the
/// texture and the pictures through their mip chains.
pub(super) fn texture_groups(
    device: &wgpu::Device,
    pipelines: &Pipelines,
    calls: &Calls,
    shared: &Shared,
    mipped: &Mipped,
) -> Vec<wgpu::BindGroup> {
    type Key = (Sampled, Option<Arc<Instances>>, [Option<Sampled>; MAPS]);
    let white = &shared.white;
    let same_tex = |a: &Option<Sampled>, b: &Option<Sampled>| match (a, b) {
        (Some(x), Some(y)) => x.same(y),
        (None, None) => true,
        _ => false,
    };
    let same = |a: &Key, b: &Key| {
        a.0.same(&b.0)
            && match (&a.1, &b.1) {
                (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                (None, None) => true,
                _ => false,
            }
            && a.2.iter().zip(&b.2).all(|(x, y)| same_tex(x, y))
    };
    let mut made: Vec<(Key, wgpu::BindGroup)> = Vec::new();
    let mut group_of = |key: Key| -> wgpu::BindGroup {
        if let Some((_, g)) = made.iter().find(|(x, _)| same(x, &key)) {
            return g.clone();
        }
        let inst = key.1.as_deref();
        fn or<'a>(t: Option<&'a Tex>, white: &'a Tex) -> &'a wgpu::TextureView {
            t.unwrap_or(white).sampled()
        }
        let picture = |k: usize| {
            key.2.get(k).and_then(Option::as_ref).map_or(white.sampled(), |t| mipped.view(&t.tex, t.own))
        };
        let sampler =
            |binding, s| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::Sampler(s) };
        let g = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render texture"),
            layout: &pipelines.tex_layout,
            entries: &[
                view_entry(0, mipped.view(&key.0.tex, key.0.own)),
                view_entry(1, or(inst.map(|i| &i.position), white)),
                view_entry(2, or(inst.and_then(|i| i.aim.as_ref()), white)),
                view_entry(3, or(inst.and_then(|i| i.scale.as_ref()), white)),
                view_entry(4, or(inst.and_then(|i| i.color.as_ref()), white)),
                view_entry(5, picture(0)),
                view_entry(6, picture(1)),
                view_entry(7, picture(2)),
                view_entry(8, picture(3)),
                sampler(9, &shared.sampler),
                sampler(10, &shared.clamp),
                view_entry(11, picture(4)),
                view_entry(12, picture(5)),
                view_entry(13, or(inst.and_then(|i| i.tile.as_ref()), white)),
                view_entry(14, or(inst.and_then(|i| i.opacity.as_ref()), white)),
                view_entry(15, or(inst.and_then(|i| i.glow.as_ref()), white)),
            ],
        });
        made.push((key, g.clone()));
        g
    };
    calls
        .calls
        .iter()
        .map(|c| {
            group_of((
                Sampled::plain(c.texture.clone().unwrap_or_else(|| white.clone())),
                c.instances.clone(),
                c.pictures.clone(),
            ))
        })
        .collect()
}

impl Encoding<'_> {
    /// Draws `calls[k]` for each k in `which` with the pipelines `pick` takes from its
    /// [`AllPipes::of`], binding a model's buffers and switching pipelines only when that
    /// changes.
    fn draw(
        &self,
        rp: &mut wgpu::RenderPass<'_>,
        all: &AllPipes,
        pick: Pick<'_>,
        which: impl IntoIterator<Item = usize>,
    ) {
        let Some(draw_group) = &self.draw_group else { return };
        let mut bound: Option<(usize, Shape)> = None;
        let mut set: Option<(*const RenderPipes, Shape)> = None;
        for k in which {
            let (Some(call), Some(tg)) = (self.calls.calls.get(k), self.groups.get(k)) else { continue };
            let Some(item) = self.geo.items.get(call.model) else { continue };
            let mut pipes = all.of(call);
            if pick(pipes).is_none() {
                pipes = &all.builtin;
            }
            let Some(chosen) = pick(pipes) else { continue };
            let shape = call.shape();
            let here = (std::ptr::from_ref(pipes), shape);
            if set != Some(here) {
                let Some(pipeline) = chosen.of(shape) else { continue };
                rp.set_pipeline(pipeline);
                set = Some(here);
            }
            if bound != Some((call.model, shape)) {
                if call.wire {
                    let Some(b) = self.wires.get(&call.model) else { continue };
                    rp.set_vertex_buffer(0, b.slice(..));
                } else {
                    let (vertices, indices) = match &call.finer {
                        Some(f) => (&f.vertices, &f.indices),
                        None => (&item.model.vertices, &item.model.indices),
                    };
                    rp.set_vertex_buffer(0, vertices.slice(..));
                    rp.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                }
                bound = Some((call.model, shape));
            }
            let program = (u64::from(call.program_slot) * 2 * self.calls.align) as u32;
            rp.set_bind_group(
                1,
                draw_group,
                &[(u64::from(call.slot) * self.calls.align) as u32, program, program],
            );
            rp.set_bind_group(2, tg, &[]);
            let copies = call.instances.as_ref().map_or(1, |i| i.count());
            if let Some(Some(args)) = self.indirect.get(k) {
                if call.wire {
                    rp.draw_indirect(args, 0);
                } else {
                    rp.draw_indexed_indirect(args, 0);
                }
            } else if call.wire {
                // The wireframe's corners lie in index order, three per triangle.
                rp.draw(call.first..call.first + call.count, 0..copies);
            } else {
                rp.draw_indexed(call.first..call.first + call.count, 0, 0..copies);
            }
        }
    }
}

/// A colour attachment cleared to transparent and stored.
fn cleared(view: &wgpu::TextureView) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        },
    })
}

/// A depth attachment cleared to the far plane.
fn depth_cleared(
    view: &wgpu::TextureView,
    store: wgpu::StoreOp,
) -> Option<wgpu::RenderPassDepthStencilAttachment<'_>> {
    Some(wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store }),
        stencil_ops: None,
    })
}

impl Renderer {
    /// The light group: the shadow and tint maps, the projector pictures (through their mip
    /// chains) and the first environment light's maps (white where a slot is free), and ambient
    /// occlusion's result (white without it; the shader then does not read it).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn light_group(
        &self,
        device: &wgpu::Device,
        pipelines: &Pipelines,
        shared: &Shared,
        lights: &[Light],
        placed: &[Placed],
        ao: bool,
        mipped: &Mipped,
    ) -> Result<wgpu::BindGroup, Error> {
        let (Some(shadows), Some(tints)) = (self.shadows.as_ref(), self.tints.as_ref()) else {
            return Err(Error::new("no shadow maps"));
        };
        let white = shared.white.sampled();
        let mut pictures = [white; MAX_PROJECTORS];
        for (p, l) in placed.iter().zip(lights) {
            let picture = l.projector.as_ref().and_then(|j| j.texture.as_ref());
            if let (Some(slot), Some(t)) = (p.slot.and_then(|k| pictures.get_mut(k as usize)), picture) {
                *slot = mipped.view(t, false);
            }
        }
        let [p0, p1, p2, p3] = pictures;
        let environment = placed
            .iter()
            .zip(lights)
            .find(|(p, l)| !p.dropped && l.environment.is_some())
            .and_then(|(_, l)| l.environment.as_ref());
        let (specular, irradiance) = match environment {
            Some(e) => (&e.maps.specular, &e.maps.irradiance),
            None => (white, white),
        };
        let occlusion = match (&self.ao, ao) {
            (Some(t), true) => &t.blurred,
            _ => white,
        };
        let sampler =
            |binding, s| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::Sampler(s) };
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render lights"),
            layout: &pipelines.light_layout,
            entries: &[
                view_entry(0, &shadows.array),
                sampler(1, &shared.compare),
                view_entry(2, p0),
                view_entry(3, p1),
                view_entry(4, p2),
                view_entry(5, p3),
                sampler(6, &shared.clamp),
                view_entry(7, &tints.array),
                view_entry(8, specular),
                view_entry(9, irradiance),
                sampler(10, &shared.around),
                view_entry(11, occlusion),
            ],
        }))
    }

    /// The shadow maps, one layer per light casting shadows, each seen as its uniforms in `frames`
    /// say; then, where something is see-through, what it lets through.
    pub(super) fn encode_shadows(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        enc: &Encoding<'_>,
        pipes: &AllPipes,
        frames: &[Staged],
    ) {
        let (Some(pipeline), Some(_), Some(shadows), Some(tints)) =
            (&pipes.builtin.shadow, &enc.draw_group, &self.shadows, &self.tints)
        else {
            return;
        };
        for (k, frame) in frames.iter().enumerate() {
            let from = frame_group(enc.device, enc.pipelines, frame, &enc.shared.sampler, "shadow frame");
            if let Some(layer) = shadows.layer_views.get(k) {
                let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shadow"),
                    color_attachments: &[],
                    depth_stencil_attachment: depth_cleared(layer, wgpu::StoreOp::Store),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                rp.set_pipeline(&pipeline.plain);
                rp.set_bind_group(0, &from, &[]);
                enc.draw(&mut rp, pipes, &|r| r.shadow.as_ref(), enc.calls.casting.iter().copied());
            }
            if let (Some(tint), Some(layer)) = (&pipes.builtin.tint, tints.layer_views.get(k)) {
                // Everything passes, nothing is near (half float's largest).
                let open = wgpu::Color { r: 1.0, g: 1.0, b: 1.0, a: 65504.0 };
                let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tint"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: layer,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(open),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                rp.set_pipeline(&tint.plain);
                rp.set_bind_group(0, &from, &[]);
                enc.draw(&mut rp, pipes, &|r| r.tint.as_ref(), enc.calls.tinting.iter().copied());
            }
        }
    }

    /// Ambient occlusion: the opaque surfaces' positions and normals, the estimate from them,
    /// and its blur.
    pub(super) fn encode_ao(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        enc: &Encoding<'_>,
        pipes: &AllPipes,
        uniforms: &Staged,
    ) {
        let (Some(prepass), Some(t), Some(depth)) = (&pipes.builtin.prepass, &self.ao, &self.depth_data)
        else {
            return;
        };
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ao prepass"),
                color_attachments: &[cleared(&t.positions), cleared(&t.normals)],
                depth_stencil_attachment: depth_cleared(depth, wgpu::StoreOp::Discard),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if enc.draw_group.is_some() {
                rp.set_pipeline(&prepass.plain);
                rp.set_bind_group(0, &enc.frame_group, &[]);
                enc.draw(&mut rp, pipes, &|r| r.prepass.as_ref(), 0..enc.calls.calls.len());
            }
        }
        // The estimate reads positions and normals (its fourth binding is unused), the blur also
        // the estimate.
        let pipelines = enc.pipelines;
        for (pipeline, target, read) in
            [(&pipelines.ao_estimate, &t.estimate, &t.normals), (&pipelines.ao_blur, &t.blurred, &t.estimate)]
        {
            let group = enc.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render ao"),
                layout: &pipelines.ao_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniforms.uniform(0, AO_BYTES) },
                    view_entry(1, &t.positions),
                    view_entry(2, &t.normals),
                    view_entry(3, read),
                ],
            });
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ao"),
                color_attachments: &[cleared(target)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(pipeline);
            rp.set_bind_group(0, &group, &[]);
            rp.draw(0..3, 0..1);
        }
    }

    /// The colour pass into `color`, the data pass into `data` and the measuring pass, each:
    /// the opaque draws, in the colour pass the see-through ones over them, then the
    /// wireframes with hidden faces.
    pub(super) fn encode_passes(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        enc: &Encoding<'_>,
        pipes: &AllPipes,
        color: &wgpu::TextureView,
        data: Option<&wgpu::TextureView>,
        measuring: Option<&MeasureTargets>,
    ) {
        /// A pass: its kind, target, resolve target, depth, and how its pipelines and hidden
        /// faces' stages are picked.
        type Target<'a> = (
            Pass,
            &'a wgpu::TextureView,
            Option<&'a wgpu::TextureView>,
            &'a wgpu::TextureView,
            Pick<'a>,
            &'a dyn Fn(&RenderPipes) -> Option<&(Pipes, Pipes)>,
        );
        let builtin = &pipes.builtin;
        let mut passes: Vec<Target<'_>> = Vec::new();
        if let Some((samples, depth)) = &self.depth {
            let main: Pick<'_> = &|r| Some(&r.color);
            fn solid(r: &RenderPipes) -> Option<&(Pipes, Pipes)> {
                r.solid_stages.as_ref()
            }
            match (&self.msaa_color, samples) {
                (Some(m), 4) => passes.push((Pass::Solid, m, Some(color), depth, main, &solid)),
                _ => passes.push((Pass::Solid, color, None, depth, main, &solid)),
            }
        }
        if let (Some(t), Some(_), Some(depth)) = (data, builtin.data.as_ref(), self.depth_data.as_ref()) {
            fn stages(r: &RenderPipes) -> Option<&(Pipes, Pipes)> {
                r.data_stages.as_ref()
            }
            passes.push((Pass::Data, t, None, depth, &|r| r.data.as_ref(), &stages));
        }
        if let (Some(m), Some(_)) = (measuring, builtin.measure.as_ref()) {
            fn stages(r: &RenderPipes) -> Option<&(Pipes, Pipes)> {
                r.measure_stages.as_ref()
            }
            passes.push((Pass::Measure, &m.view, None, &m.depth, &|r| r.measure.as_ref(), &stages));
        }
        for (pass, view, resolve, depth_view, pick, hidden) in passes {
            let clear = if pass == Pass::Solid { enc.background } else { wgpu::Color::TRANSPARENT };
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: if resolve.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
                    },
                })],
                depth_stencil_attachment: depth_cleared(depth_view, wgpu::StoreOp::Discard),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if enc.draw_group.is_none() {
                continue;
            }
            let Some(first) = pick(builtin) else { continue };
            rp.set_pipeline(&first.plain);
            rp.set_bind_group(0, &enc.frame_group, &[]);
            if pass.colour() {
                rp.set_bind_group(3, &enc.light_group, &[]);
            }
            enc.draw(&mut rp, pipes, pick, enc.calls.rest.iter().copied());
            // The see-through pixels over the opaque ones, farthest first.
            if pass == Pass::Solid {
                for k in &enc.calls.behind {
                    for face in 0..builtin.blend.len() {
                        enc.draw(&mut rp, pipes, &|r| r.blend.get(face), [*k]);
                    }
                }
                // Then what adds its colour: the order does not matter.
                for (k, flat) in [false, true].into_iter().enumerate() {
                    let which = enc.calls.adding.iter().copied();
                    let which = which.filter(|c| enc.calls.calls.get(*c).is_some_and(|c| c.flat() == flat));
                    enc.draw(&mut rp, pipes, &|r| r.add.get(k).and_then(Option::as_ref), which);
                }
            }
            // Wireframes with hidden faces last: the faces' depth, then the lines where it is
            // the nearest. Their own lines behind fail, and so do other wireframes' behind them;
            // what was drawn before shows through the faces. (Lines behind a see-through surface
            // come out in front of it.)
            if hidden(builtin).is_some() {
                let hiding = enc.calls.hiding.iter().copied();
                enc.draw(&mut rp, pipes, &|r| hidden(r).map(|(hide, _)| hide), hiding.clone());
                enc.draw(&mut rp, pipes, &|r| hidden(r).map(|(_, over)| over), hiding);
            }
        }
    }
}
