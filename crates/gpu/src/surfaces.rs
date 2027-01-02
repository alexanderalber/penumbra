//! Draws the surfaces of `tex.surface_mapper`: many pictures in one, each in a mesh of its own, one
//! over the other. The meshes come from the CPU (`ops::surfaces`) and stay on the GPU, each in buffers
//! of its own, so a surface that changes leaves the others alone. The picture, which
//! may change per frame, goes with each draw.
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
/// Bytes of the shader's `Surface`, of the head of its `Near` and of a vertex.
const RECORD: usize = 64;
const NEAR_HEAD: usize = 16;
const VERTEX: u64 = 24;

/// The triangles of one surface.
pub struct Mesh<'a> {
    /// Positions in the target's clip space and the point of the surface's picture, 0 to 1.
    pub vertices: &'a [MeshVertex],
    /// Triangles farther inside the outline than its edge reaches.
    pub core: &'a [u32],
    /// The other triangles; their pixels measure the distance to the outline.
    pub edge: &'a [u32],
    /// The outline in target pixels.
    pub near: Near<'a>,
}

/// An outline cut into squares that each list the pieces near them (`ops::surfaces::Near` makes
/// them and says what the numbers mean).
pub struct Near<'a> {
    pub origin: [f32; 2],
    pub side: f32,
    pub nodes: &'a [[u32; 2]],
    pub pieces: &'a [[f32; 4]],
}

/// A [`Mesh`] on the GPU.
pub struct Uploaded {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    near: wgpu::BindGroup,
    /// Where the triangles of the core and of the edge lie among the indices.
    core: (u32, u32),
    edge: (u32, u32),
    bytes: u64,
}

impl Uploaded {
    pub fn new(gpu: &Gpu, mesh: &Mesh<'_>) -> Result<Self, Error> {
        let kit = gpu.surfaces_kit()?;
        let mut vertices = Vec::with_capacity(mesh.vertices.len() * VERTEX as usize);
        for f in mesh.vertices.iter().flat_map(|v| v.pos.iter().chain(&v.uv)) {
            vertices.extend_from_slice(&f.to_le_bytes());
        }
        let mut indices = Vec::with_capacity((mesh.core.len() + mesh.edge.len()) * 4);
        let mut part = |list: &[u32]| {
            let from = (indices.len() / 4) as u32;
            let whole = list.as_chunks::<3>().0;
            let whole = whole.iter().filter(|t| t.iter().all(|i| (*i as usize) < mesh.vertices.len()));
            indices.extend(whole.flatten().flat_map(|i| i.to_le_bytes()));
            (from, (indices.len() / 4) as u32)
        };
        let (core, edge) = (part(mesh.core), part(mesh.edge));
        let near = &mesh.near;
        let mut nodes = Vec::with_capacity(NEAR_HEAD + near.nodes.len() * 8);
        let side = if near.side > 0.0 { near.side } else { 1.0 };
        for f in [near.origin[0], near.origin[1], side, 0.0] {
            nodes.extend_from_slice(&f.to_le_bytes());
        }
        nodes.extend(near.nodes.iter().flatten().flat_map(|v| v.to_le_bytes()));
        let pieces: Vec<u8> = near.pieces.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        let (made, error) = gpu.scoped(|| {
            let vertices = buffer(gpu, wgpu::BufferUsages::VERTEX, &vertices, VERTEX as usize);
            let indices = buffer(gpu, wgpu::BufferUsages::INDEX, &indices, 4);
            let nodes = buffer(gpu, wgpu::BufferUsages::STORAGE, &nodes, NEAR_HEAD + 8);
            let pieces = buffer(gpu, wgpu::BufferUsages::STORAGE, &pieces, 16);
            let near = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("surface outline"),
                layout: &kit.near,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: nodes.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: pieces.as_entire_binding() },
                ],
            });
            let bytes = vertices.size() + indices.size() + nodes.size() + pieces.size();
            Self { vertices, indices, near, core, edge, bytes }
        });
        match error {
            Some(e) => Err(Error::new(format!("cannot upload a surface: {e}"))),
            None => Ok(made),
        }
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// The part of a picture a surface shows, and how it lies there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    /// x, y, width and height in picture sizes. From the right edge with a negative width it runs to the
    /// left, and likewise upwards.
    pub part: [f32; 4],
    /// Across the surface runs down the picture.
    pub swap: bool,
}

/// What a surface shows.
pub enum Content<'a> {
    Picture {
        tex: &'a Tex,
        section: Section,
    },
    /// The alignment grid.
    Grid(Grid<'a>),
}

/// The alignment grid of a surface with its name.
pub struct Grid<'a> {
    /// The whole picture as it lies on the surface: the name lies like it.
    pub section: Section,
    /// Linear.
    pub color: [f32; 3],
    /// Width of its lines in target pixels, above 0.
    pub line: f32,
    /// Ems of the name per size of the picture, across and down.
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
    pub mesh: &'a Uploaded,
    pub content: Content<'a>,
    /// Width of the soft edge inwards, in target pixels.
    pub soft: f32,
}

struct Pipelines {
    format: wgpu::TextureFormat,
    core: wgpu::RenderPipeline,
    edge: wgpu::RenderPipeline,
}

/// What every node shares: compiled once per device, the pipelines once per target format.
pub(crate) struct Kit {
    layout: wgpu::BindGroupLayout,
    /// What belongs to one surface's mesh.
    near: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    pipelines: Mutex<Vec<Arc<Pipelines>>>,
}

/// The buffers and the stencil of one node.
#[derive(Default)]
pub struct Surfaces {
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
        let sampler = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let (kit, error) = gpu.scoped(|| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("surfaces"),
                entries: &[storage(0), storage(1), sampler(2), picture(3), picture(4)],
            });
            let near = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("surface outline"),
                entries: &[storage(0), storage(1)],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("surfaces"),
                bind_group_layouts: &[Some(&layout), Some(&near)],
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
            Kit { layout, near, pipeline_layout, module, sampler, pipelines: Mutex::default() }
        });
        match error {
            Some(e) => Err(Error::new(format!("cannot build the surfaces shader: {e}"))),
            None => Ok(kit),
        }
    }

    fn pipelines(&self, gpu: &Gpu, format: wgpu::TextureFormat) -> Result<Arc<Pipelines>, Error> {
        if let Some(p) = self.compiled(format) {
            return Ok(p);
        }
        // Not under the lock: who draws in another format meanwhile does not wait for this.
        let p = Arc::new(self.compile(gpu, format)?);
        let mut all = lock(&self.pipelines);
        if let Some(p) = all.iter().find(|p| p.format == format) {
            return Ok(p.clone());
        }
        all.push(p.clone());
        Ok(p)
    }

    fn compiled(&self, format: wgpu::TextureFormat) -> Option<Arc<Pipelines>> {
        lock(&self.pipelines).iter().find(|p| p.format == format).cloned()
    }

    fn compile(&self, gpu: &Gpu, format: wgpu::TextureFormat) -> Result<Pipelines, Error> {
        let face = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::NotEqual,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op: wgpu::StencilOperation::Replace,
        };
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2];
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

    /// Whether [`Gpu::warm_surfaces`] has done `format`.
    pub fn surfaces_warm(&self, format: wgpu::TextureFormat) -> bool {
        lock(&self.inner.surfaces).as_ref().is_some_and(|k| k.compiled(format).is_some())
    }
}

impl Surfaces {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes on the GPU of the stencil.
    pub fn bytes(&self) -> u64 {
        self.stencil.as_ref().map_or(0, |(t, _)| u64::from(t.width()) * u64::from(t.height()))
    }

    /// Lets go of what the next draw makes anew.
    pub fn trim(&mut self) {
        self.stencil = None;
    }

    /// Clears `target` to transparent and draws `draws` one over the other, the first at the back.
    /// Those past [`MAX_SURFACES`] are left out.
    pub fn render(&mut self, gpu: &Gpu, target: &Tex, draws: &[Draw<'_>]) -> Result<(), Error> {
        let kit = gpu.surfaces_kit()?;
        let pipelines = kit.pipelines(gpu, target.format())?;
        let (w, h) = target.size();
        let Self { records: record_buffer, letters: letter_buffer, stencil } = self;
        let draws = draws.get(..MAX_SURFACES).unwrap_or(draws);
        // One record per draw, which finds its own by the instance's number.
        let mut records = Vec::with_capacity(draws.len() * RECORD);
        let mut letters: Vec<u8> = Vec::new();
        for draw in draws {
            let none = ([0.0; 3], 0.0, [1.0; 2], 0.0, &[][..]);
            let (section, (color, line, em, width, name)) = match &draw.content {
                Content::Picture { section, .. } => (section, none),
                Content::Grid(g) => (&g.section, (g.color, g.line.max(0.1), g.em, g.width, g.letters)),
            };
            let words = section
                .part
                .into_iter()
                .chain(color)
                .chain([line])
                .chain(em)
                .chain([width * 0.5, draw.soft.max(0.0)])
                .map(f32::to_bits)
                .chain([(letters.len() / 8) as u32, name.len() as u32, u32::from(section.swap), 0]);
            records.extend(words.flat_map(u32::to_le_bytes));
            letters.extend(name.iter().flatten().flat_map(|v| v.to_le_bytes()));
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
        let mut which = Vec::with_capacity(draws.len());
        for draw in draws {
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
            let group = |tex: &&Tex| {
                let picture = wgpu::BindingResource::TextureView(tex.sampled());
                gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("surfaces"),
                    layout: &kit.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: records.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: letters.as_entire_binding() },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&kit.sampler),
                        },
                        wgpu::BindGroupEntry { binding: 3, resource: picture.clone() },
                        wgpu::BindGroupEntry { binding: 4, resource: picture },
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
            for (i, (draw, which)) in (0u32..).zip(draws.iter().zip(&which)) {
                let Some(group) = groups.get(*which) else { continue };
                let mesh = draw.mesh;
                rp.set_stencil_reference(i + 1);
                rp.set_bind_group(0, group, &[]);
                rp.set_bind_group(1, &mesh.near, &[]);
                rp.set_vertex_buffer(0, mesh.vertices.slice(..));
                rp.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                for (pipeline, (from, to)) in [(&pipelines.core, mesh.core), (&pipelines.edge, mesh.edge)] {
                    if from < to {
                        rp.set_pipeline(pipeline);
                        rp.draw_indexed(from..to, 0, i..i + 1);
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
        let (size, members) = wgsl_struct(SOURCE, "Surface");
        assert_eq!(size as usize, RECORD);
        // In the order `render` writes them.
        let names = ["part", "color", "line", "em", "half_name", "soft", "letter", "letters", "swap", "_p"];
        assert!(members.iter().map(|m| m.name.as_str()).eq(names));
        let at: Vec<u32> = members.iter().map(|m| m.offset).collect();
        assert_eq!(at, [0, 16, 28, 32, 40, 44, 48, 52, 56, 60]);
        let (_, members) = wgsl_struct(SOURCE, "Near");
        let at: Vec<_> = members.iter().map(|m| (m.name.as_str(), m.offset)).collect();
        assert_eq!(at, [("origin", 0), ("side", 8), ("_p", 12), ("nodes", NEAR_HEAD as u32)]);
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
        let pieces = [[8., 8., 24., 8.], [24., 8., 24., 24.], [24., 24., 8., 24.], [8., 24., 8., 8.]];
        let near = || Near { origin: [6.0; 2], side: 32.0, nodes: &[[0, 8]], pieces: &pieces };
        let mesh = || Mesh {
            vertices: &vertices,
            core: &[],
            edge: &[0, 1, 2, 0, 2, 3, 0, 1, 2, 0, 2, 3],
            near: near(),
        };
        let half = Tex::new(&gpu, 4, 4, "half white").unwrap();
        let mut encoder = gpu.encoder("half white");
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: half.writing().view(),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.5, g: 0.5, b: 0.5, a: 0.5 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        gpu.submit([encoder.finish()]);
        let draw = |mesh| Draw {
            mesh,
            content: Content::Picture {
                tex: &half,
                section: Section { part: [0.0, 0.0, 1.0, 1.0], swap: false },
            },
            soft: 0.0,
        };
        let mut s = Surfaces::new();
        let meshes = [(); 2].map(|()| Uploaded::new(&gpu, &mesh()).unwrap());
        // Indices of nothing: dropped, and the surface draws nothing.
        let broken = Uploaded::new(&gpu, &Mesh { core: &[0, 1, 9], edge: &[7, 8], ..mesh() }).unwrap();
        s.render(&gpu, &target, &[draw(&meshes[0])]).unwrap();
        let px = gpu.read(&target).unwrap();
        assert_eq!((px.get(16, 16).unwrap(), px.get(4, 16).unwrap()), ([0.5; 4], [0.0; 4]));
        // Another surface over it does add up.
        s.render(&gpu, &target, &[draw(&meshes[0]), draw(&meshes[1]), draw(&broken)]).unwrap();
        assert_eq!(gpu.read(&target).unwrap().get(16, 16).unwrap(), [0.75; 4]);
        s.render(&gpu, &target, &[]).unwrap();
        assert_eq!(gpu.read(&target).unwrap().get(16, 16).unwrap(), [0.0; 4]);
        assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    }
}
