//! Draws the surfaces of `tex.surface_mapper`: many pictures in one, each in a mesh of its own, one
//! over the other. The meshes come from the CPU (`ops::surfaces`) and stay on the GPU until they
//! change; what may change per frame (the picture, the brightness) goes with each draw.
//!
//! Every surface covers a pixel once, however its triangles lie: the stencil holds the number of
//! the surface drawn there last. So a surface that is half transparent or has a soft edge does not
//! add up where a strong bend folds its mesh over itself.

use std::sync::{Arc, Mutex};

use penumbra_core::{Error, lock};

use crate::{Gpu, MeshVertex, Tex};

/// The most surfaces drawn: the stencil has 8 bits, and 0 is none.
pub const MAX_SURFACES: usize = 255;

const SOURCE: &str = include_str!("surfaces.wgsl");
const STENCIL: wgpu::TextureFormat = wgpu::TextureFormat::Stencil8;
/// Bytes of shader's `Surface` and of a vertex.
const RECORD: usize = 80;
const VERTEX: u64 = 28;

/// The triangles of one surface.
pub struct Mesh<'a> {
    /// Positions in the target's clip space and the point of the surface's picture, 0 to 1.
    pub vertices: &'a [MeshVertex],
    /// Triangles farther inside the outline than its edge reaches.
    pub core: &'a [u32],
    /// The other triangles; their pixels measure the distance to the outline.
    pub edge: &'a [u32],
    /// The outline in target pixels, closed.
    pub outline: &'a [[f32; 2]],
}

/// What a surface shows.
pub enum Content<'a> {
    /// The part `part` (x, y, width, height) of a picture.
    Picture { tex: &'a Tex, part: [f32; 4] },
    /// The alignment grid.
    Grid(Grid<'a>),
}

/// The alignment grid of a surface with its name.
pub struct Grid<'a> {
    /// Linear.
    pub color: [f32; 3],
    /// Width of its lines in target pixels, above 0.
    pub line: f32,
    /// Ems of the name per size of the surface's picture, across and down.
    pub em: [f32; 2],
    /// Width of the name in ems.
    pub width: f32,
    /// Per letter: where it starts, in ems from the name's middle, and its cell of `sheet`.
    pub letters: &'a [[f32; 2]],
    /// Eight by eight letters as distances to their outlines (see surfaces.wgsl).
    pub sheet: &'a Tex,
}

/// One surface to draw.
pub struct Draw<'a> {
    /// Its index among the meshes of [`Surfaces::set_meshes`].
    pub mesh: usize,
    pub content: Content<'a>,
    /// Multiplies colour and alpha.
    pub level: f32,
    /// Width of the soft edge inwards, in target pixels.
    pub soft: f32,
}

/// Where a surface lies in the shared buffers.
#[derive(Clone, Copy, Default)]
struct Range {
    core: (u32, u32),
    edge: (u32, u32),
    points: (u32, u32),
}

struct Meshes {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    points: wgpu::Buffer,
    ranges: Vec<Range>,
}

struct Pipelines {
    format: wgpu::TextureFormat,
    core: wgpu::RenderPipeline,
    edge: wgpu::RenderPipeline,
}

/// What every node shares: compiled once per device, the pipelines once per target format.
pub(crate) struct Kit {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    pipelines: Mutex<Vec<Arc<Pipelines>>>,
}

/// The meshes, buffers and the stencil of one node.
#[derive(Default)]
pub struct Surfaces {
    meshes: Option<Meshes>,
    records: Option<wgpu::Buffer>,
    letters: Option<wgpu::Buffer>,
    stencil: Option<(wgpu::Texture, wgpu::TextureView)>,
}

impl Kit {
    fn new(gpu: &Gpu) -> Result<Self, Error> {
        let device = gpu.device();
        let storage = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let picture = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler = wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let (kit, error) = gpu.scoped(|| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("surfaces"),
                entries: &[storage(0), storage(1), storage(2), sampler, picture(4), picture(5)],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("surfaces"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("surfaces"),
                source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("surfaces"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            Kit { layout, pipeline_layout, module, sampler, pipelines: Mutex::default() }
        });
        match error {
            Some(e) => Err(Error::new(format!("cannot build the surfaces shader: {e}"))),
            None => Ok(kit),
        }
    }

    fn pipelines(&self, gpu: &Gpu, format: wgpu::TextureFormat) -> Result<Arc<Pipelines>, Error> {
        let mut all = lock(&self.pipelines);
        if let Some(p) = all.iter().find(|p| p.format == format) {
            return Ok(p.clone());
        }
        let p = Arc::new(self.compile(gpu, format)?);
        all.push(p.clone());
        Ok(p)
    }

    fn compile(&self, gpu: &Gpu, format: wgpu::TextureFormat) -> Result<Pipelines, Error> {
        let face = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::NotEqual,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op: wgpu::StencilOperation::Replace,
        };
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Uint32];
        let pipeline = |entry: &str| {
            gpu.device().create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: VERTEX,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: STENCIL,
                    depth_write_enabled: None,
                    depth_compare: None,
                    stencil: wgpu::StencilState {
                        front: face,
                        back: face,
                        read_mask: 0xff,
                        write_mask: 0xff,
                    },
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (pipelines, error) =
            gpu.scoped(|| Pipelines { format, core: pipeline("fs_core"), edge: pipeline("fs_edge") });
        match error {
            Some(e) => Err(Error::new(format!("cannot build the surfaces pipelines: {e}"))),
            None => Ok(pipelines),
        }
    }
}

/// A buffer holding `bytes`, one with `least` zeros when there are none: bindings cannot be empty.
fn buffer(gpu: &Gpu, usage: wgpu::BufferUsages, bytes: &[u8], least: usize) -> wgpu::Buffer {
    let b = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("surfaces"),
        size: bytes.len().max(least) as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    if !bytes.is_empty() {
        gpu.queue().write_buffer(&b, 0, bytes);
    }
    b
}

/// Puts `bytes` into the buffer of `slot`, a new one when they do not fit.
fn fill(gpu: &Gpu, slot: &mut Option<wgpu::Buffer>, bytes: &[u8], least: usize) -> wgpu::Buffer {
    match slot {
        Some(b) if b.size() >= bytes.len().max(least) as u64 => {
            if !bytes.is_empty() {
                gpu.queue().write_buffer(b, 0, bytes);
            }
            b.clone()
        }
        _ => slot.insert(buffer(gpu, wgpu::BufferUsages::STORAGE, bytes, least)).clone(),
    }
}

impl Gpu {
    fn surfaces_kit(&self) -> Result<Arc<Kit>, Error> {
        let mut kit = lock(&self.inner.surfaces);
        if let Some(k) = kit.as_ref() {
            return Ok(k.clone());
        }
        let k = Arc::new(Kit::new(self)?);
        *kit = Some(k.clone());
        Ok(k)
    }

    /// Compiles what [`Surfaces`] draws with into targets of `format`, ahead of the first draw.
    pub fn warm_surfaces(&self, format: wgpu::TextureFormat) -> Result<(), Error> {
        self.surfaces_kit()?.pipelines(self, format).map(|_| ())
    }
}

impl Surfaces {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes on the GPU of the meshes and the stencil.
    pub fn bytes(&self) -> u64 {
        let meshes = self.meshes.as_ref();
        meshes.map_or(0, |m| m.vertices.size() + m.indices.size() + m.points.size())
            + self.stencil.as_ref().map_or(0, |(t, _)| u64::from(t.width()) * u64::from(t.height()))
    }

    /// Lets go of what the next draw makes anew.
    pub fn trim(&mut self) {
        self.stencil = None;
    }

    /// Puts `meshes` in place of those drawn so far. Those past [`MAX_SURFACES`] are left out.
    pub fn set_meshes(&mut self, gpu: &Gpu, meshes: &[Mesh<'_>]) -> Result<(), Error> {
        let (mut vertices, mut indices, mut points) = (Vec::new(), Vec::new(), Vec::new());
        let mut ranges = Vec::with_capacity(meshes.len());
        let (mut first_vertex, mut first_index, mut first_point) = (0u32, 0u32, 0u32);
        for (number, m) in (0u32..).zip(meshes.iter().take(MAX_SURFACES)) {
            for v in m.vertices {
                for f in v.pos.iter().chain(&v.uv) {
                    vertices.extend_from_slice(&f.to_le_bytes());
                }
                vertices.extend_from_slice(&number.to_le_bytes());
            }
            let mut part = |list: &[u32]| {
                // An index past the mesh's own vertices would draw another surface's.
                let whole = list.as_chunks::<3>().0;
                let whole = whole.iter().filter(|t| t.iter().all(|i| (*i as usize) < m.vertices.len()));
                let from = first_index;
                for i in whole.flatten() {
                    indices.extend_from_slice(&(first_vertex + i).to_le_bytes());
                    first_index += 1;
                }
                (from, first_index)
            };
            let (core, edge) = (part(m.core), part(m.edge));
            for v in m.outline.iter().flatten() {
                points.extend_from_slice(&v.to_le_bytes());
            }
            let n = m.outline.len() as u32;
            ranges.push(Range { core, edge, points: (first_point, n) });
            first_vertex += m.vertices.len() as u32;
            first_point += n;
        }
        let (meshes, error) = gpu.scoped(|| Meshes {
            vertices: buffer(gpu, wgpu::BufferUsages::VERTEX, &vertices, VERTEX as usize),
            indices: buffer(gpu, wgpu::BufferUsages::INDEX, &indices, 4),
            points: buffer(gpu, wgpu::BufferUsages::STORAGE, &points, 8),
            ranges,
        });
        if let Some(e) = error {
            return Err(Error::new(format!("cannot upload the surfaces: {e}")));
        }
        self.meshes = Some(meshes);
        Ok(())
    }

    /// Clears `target` to transparent and draws `draws` one over the other, the first at the back.
    pub fn render(&mut self, gpu: &Gpu, target: &Tex, draws: &[Draw<'_>]) -> Result<(), Error> {
        let kit = gpu.surfaces_kit()?;
        let pipelines = kit.pipelines(gpu, target.format())?;
        let (w, h) = target.size();
        let Self { meshes, records: record_buffer, letters: letter_buffer, stencil } = self;
        let ranges = meshes.as_ref().map(|m| m.ranges.as_slice()).unwrap_or_default();
        // One record per mesh, since the vertices name theirs; those not drawn stay zero.
        let mut records = vec![0u8; ranges.len().max(1) * RECORD];
        let mut letters: Vec<u8> = Vec::new();
        let mut shown = Vec::with_capacity(draws.len());
        for draw in draws {
            let Some(range) = ranges.get(draw.mesh) else { continue };
            let Some(slot) = records.as_chunks_mut::<RECORD>().0.get_mut(draw.mesh) else { continue };
            if range.points.1 < 3 {
                continue;
            }
            let none = ([0.0; 3], 0.0, [1.0; 2], 0.0, &[][..]);
            let (part, (color, line, em, width, name)) = match &draw.content {
                Content::Picture { part, .. } => (*part, none),
                Content::Grid(g) => ([0.0; 4], (g.color, g.line.max(0.1), g.em, g.width, g.letters)),
            };
            let words = part
                .into_iter()
                .chain(color)
                .chain([draw.level])
                .chain(em)
                .chain([width * 0.5, draw.soft.max(0.0)])
                .map(f32::to_bits)
                .chain([range.points.0, range.points.1, (letters.len() / 8) as u32, name.len() as u32])
                .chain([line.to_bits(), 0, 0, 0]);
            for (to, word) in slot.as_chunks_mut::<4>().0.iter_mut().zip(words) {
                *to = word.to_le_bytes();
            }
            letters.extend(name.iter().flatten().flat_map(|v| v.to_le_bytes()));
            shown.push((draw, range));
        }
        if stencil.as_ref().is_none_or(|(t, _)| (t.width(), t.height()) != (w, h)) {
            let (made, error) = gpu.scoped(|| {
                let t = gpu.device().create_texture(&wgpu::TextureDescriptor {
                    label: Some("surfaces stencil"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: STENCIL,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                });
                let view = t.create_view(&wgpu::TextureViewDescriptor::default());
                (t, view)
            });
            if let Some(e) = error {
                return Err(Error::new(format!("cannot make the surfaces' stencil: {e}")));
            }
            *stencil = Some(made);
        }
        let Some((_, stencil)) = stencil else {
            return Err(Error::new("the surfaces' stencil is missing"));
        };
        // Surfaces that show the same picture share a group.
        let mut pictures: Vec<&Tex> = Vec::new();
        let mut which = Vec::with_capacity(shown.len());
        for (draw, _) in &shown {
            // The shader reads only one of the two bindings; the other stands in.
            let tex = match &draw.content {
                Content::Picture { tex, .. } => *tex,
                Content::Grid(g) => g.sheet,
            };
            which.push(pictures.iter().position(|t| t.same(tex)).unwrap_or(pictures.len()));
            if which.last() == Some(&pictures.len()) {
                pictures.push(tex);
            }
        }
        let (groups, error) = gpu.scoped(|| {
            let records = fill(gpu, record_buffer, &records, RECORD);
            let letters = fill(gpu, letter_buffer, &letters, 8);
            let Some(meshes) = meshes.as_ref() else { return Vec::new() };
            let group = |tex: &&Tex| {
                let picture = wgpu::BindingResource::TextureView(tex.sampled());
                gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("surfaces"),
                    layout: &kit.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: records.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: meshes.points.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 2, resource: letters.as_entire_binding() },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&kit.sampler),
                        },
                        wgpu::BindGroupEntry { binding: 4, resource: picture.clone() },
                        wgpu::BindGroupEntry { binding: 5, resource: picture },
                    ],
                })
            };
            pictures.iter().map(group).collect::<Vec<_>>()
        });
        if let Some(e) = error {
            // Refused buffers are not kept.
            (*record_buffer, *letter_buffer) = (None, None);
            return Err(Error::new(format!("cannot bind the surfaces: {e}")));
        }
        let out = target.writing();
        let mut encoder = gpu.encoder("surfaces");
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("surfaces"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: out.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: stencil,
                    depth_ops: None,
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(m) = meshes.as_ref() {
                rp.set_vertex_buffer(0, m.vertices.slice(..));
                rp.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
                for (number, ((_, range), which)) in (1u32..).zip(shown.iter().zip(&which)) {
                    let Some(group) = groups.get(*which) else { continue };
                    rp.set_stencil_reference(number);
                    rp.set_bind_group(0, group, &[]);
                    for (pipeline, (from, to)) in
                        [(&pipelines.core, range.core), (&pipelines.edge, range.edge)]
                    {
                        if from < to {
                            rp.set_pipeline(pipeline);
                            rp.draw_indexed(from..to, 0, 0..1);
                        }
                    }
                }
            }
        }
        gpu.submit([encoder.finish()]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{gpu, wgsl_struct};

    #[test]
    fn layout_matches_the_shader() {
        assert_eq!(wgsl_struct(SOURCE, "Surface").0 as usize, RECORD);
    }

    /// A square of pixels 8 to 24 whose triangles lie twice over each other.
    #[test]
    fn a_surface_covers_a_pixel_once() {
        let Some(gpu) = gpu() else { return };
        let (w, h) = (32u32, 32u32);
        let target = Tex::new(&gpu, w, h, "surfaces").unwrap();
        let at = |x: f32, y: f32, u: f32, v: f32| MeshVertex {
            pos: [x / 16.0 - 1.0, 1.0 - y / 16.0, 0.0, 1.0],
            uv: [u, v],
        };
        let vertices = [at(8., 8., 0., 0.), at(24., 8., 1., 0.), at(24., 24., 1., 1.), at(8., 24., 0., 1.)];
        let outline = [[8.0, 8.0], [24.0, 8.0], [24.0, 24.0], [8.0, 24.0]];
        let mesh = || Mesh {
            vertices: &vertices,
            core: &[],
            edge: &[0, 1, 2, 0, 2, 3, 0, 1, 2, 0, 2, 3],
            outline: &outline,
        };
        let white = Tex::new(&gpu, 4, 4, "white").unwrap();
        let mut encoder = gpu.encoder("white");
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: white.writing().view(),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        gpu.submit([encoder.finish()]);
        let draw = |mesh: usize| Draw {
            mesh,
            content: Content::Picture { tex: &white, part: [0.0, 0.0, 1.0, 1.0] },
            level: 0.5,
            soft: 0.0,
        };
        let mut s = Surfaces::new();
        s.set_meshes(&gpu, &[mesh(), mesh()]).unwrap();
        s.render(&gpu, &target, &[draw(0)]).unwrap();
        let px = gpu.read(&target).unwrap();
        assert_eq!((px.get(16, 16).unwrap(), px.get(4, 16).unwrap()), ([0.5; 4], [0.0; 4]));
        // Another surface over it does add up.
        s.render(&gpu, &target, &[draw(0), draw(1), draw(7)]).unwrap();
        assert_eq!(gpu.read(&target).unwrap().get(16, 16).unwrap(), [0.75; 4]);
        s.render(&gpu, &target, &[]).unwrap();
        assert_eq!(gpu.read(&target).unwrap().get(16, 16).unwrap(), [0.0; 4]);
        assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    }
}
