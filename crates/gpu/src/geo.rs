//! Meshes on the GPU: what flows along a `geo` connection.
//!
//! A [`Model`] is a mesh uploaded once (vertex and index buffers, its material textures) with
//! the CPU copy kept beside it (bounds, parts, picking in the calibration mode later). A [`Geo`]
//! is a list of models, each placed by a matrix and with its part ids moved by an offset: a
//! transform changes matrices and a merge concatenates lists, so neither copies or re-uploads
//! geometry. Some of a model's parts are a model too ([`Model::split`]): it draws from the same buffers
//! and has a mesh of its own, so whoever takes a model need not know that it is a piece of one.
//!
//! A [`Material`] can be put on the models of a [`Geo`] by `geo.assign_material`; without one, a model
//! shows its file's materials as they are (unlit, as [`Shading::Constant`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use penumbra_core::{Error, lock};
use penumbra_mesh::{Bounds, Mesh, Range};

use crate::finer::Finers;
use crate::{Gpu, Tex};

/// Bytes of one vertex on the GPU: position, normal, uv as `f32`.
pub const VERTEX_BYTES: u64 = 32;
/// Bytes of one corner of a wireframe's triangle: a vertex, then its barycentric coordinates and
/// which of the triangle's edges lie inside a flat polygon, then the positions of the next and
/// the previous corner (so a triangle thinner than its lines can be widened on screen).
pub const WIRE_BYTES: u64 = 72;
/// Faces whose normals differ by less than this cosine (about one degree) count as one flat
/// polygon for a wireframe's `polygons` edges.
const FLAT: f32 = 0.99985;
/// Most texture memory one model's material images may take once decoded (half floats).
pub const MAX_TEXTURE_BYTES: u64 = 1 << 30;

/// A row-major 4x4 matrix for column vectors.
pub type Mat4 = [[f64; 4]; 4];

pub const IDENTITY: Mat4 =
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// A run of a model's triangles that share a part and a material.
#[derive(Clone, Copy)]
pub(crate) struct Run {
    /// Where the triangles lie in [`Model::indices`].
    pub(crate) range: Range,
    /// Its place among the runs of the whole model.
    pub(crate) at: usize,
    /// The box around them.
    pub(crate) bounds: Option<Bounds>,
}

/// An uploaded mesh, or some parts of one ([`Model::split`]).
pub struct Model {
    /// Of a piece only once somebody asks for it ([`Model::mesh`]).
    mesh: OnceLock<Mesh>,
    /// The model this one is a piece of, itself no piece.
    whole: Option<Arc<Model>>,
    /// Unique per upload, for caches keyed by geometry.
    pub id: u64,
    pub(crate) vertices: wgpu::Buffer,
    pub(crate) indices: wgpu::Buffer,
    /// One per [`Mesh::images`]; `None` where the image could not be decoded.
    pub(crate) textures: Vec<Option<Tex>>,
    /// One per [`Mesh::ranges`], in the same order.
    pub(crate) runs: Vec<Run>,
    /// How many different parts the runs belong to, counted when somebody asks.
    shown: OnceLock<u32>,
    /// The mesh's box, measured once: a render asks for it on every cook, and walking millions
    /// of vertices each time cost a frame's budget several times over.
    pub(crate) bounds: Option<Bounds>,
    /// Some vertices have other texture coordinates than others ([`Model::has_uvs`]).
    uvs: bool,
    /// Every triangle's corners on their own, for wireframes: made on the first wireframe draw,
    /// since it takes three times the vertices.
    wire: Mutex<Option<wgpu::Buffer>>,
    /// Its vertices are new every frame ([`Model::with_vertices`]), and so are those of a model
    /// made from it: a height map shades it but does not move it, since a finer copy would be
    /// made again and again.
    posed: bool,
    /// The finer copies a height map moves, made when a render first needs them.
    pub(crate) finer: Finers,
}

impl Model {
    /// Uploads `mesh` (checked first) and decodes its material images. Images that fail to
    /// decode or exceed the budget are left out with a message in the returned warnings. Safe
    /// to call off the cook thread.
    pub fn upload(gpu: &Gpu, mesh: Mesh, label: &str) -> Result<(Model, Vec<String>), Error> {
        mesh.check()?;
        if mesh.indices.is_empty() {
            return Err(Error::new("the mesh has no triangles"));
        }
        let vbytes = mesh.vertices.len() as u64 * VERTEX_BYTES;
        let max = gpu.device().limits().max_buffer_size;
        if vbytes > max {
            return Err(Error::new(format!(
                "{} vertices exceed the GPU's largest buffer",
                mesh.vertices.len()
            )));
        }
        let mut v = Vec::with_capacity(vbytes as usize);
        for x in &mesh.vertices {
            for f in x.position.iter().chain(&x.normal).chain(&x.uv) {
                v.extend_from_slice(&f.to_le_bytes());
            }
        }
        let i: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let buffer = |bytes: &[u8], usage: wgpu::BufferUsages, what: &str| -> Result<wgpu::Buffer, Error> {
            let (b, error) = gpu.scoped(|| {
                let b = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: bytes.len() as u64,
                    usage: usage | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                gpu.queue().write_buffer(&b, 0, bytes);
                b
            });
            match error {
                Some(e) => Err(Error::new(format!("cannot upload the {what}: {e}"))),
                None => Ok(b),
            }
        };
        let vertices = buffer(&v, wgpu::BufferUsages::VERTEX, "vertices")?;
        let indices = buffer(&i, wgpu::BufferUsages::INDEX, "indices")?;
        let mut warnings = Vec::new();
        let mut textures = Vec::with_capacity(mesh.images.len());
        let mut spent = 0u64;
        let used: Vec<u32> = mesh.materials.iter().filter_map(|m| m.texture).collect();
        for (k, image) in mesh.images.iter().enumerate() {
            if !used.contains(&(k as u32)) {
                textures.push(None);
                continue;
            }
            let decoded = crate::image::decode(&image.bytes, gpu.max_texture_size().min(8192));
            let tex = match decoded {
                Ok(d) => {
                    let bytes = u64::from(d.width) * u64::from(d.height) * 8;
                    if spent + bytes > MAX_TEXTURE_BYTES {
                        warnings.push(format!(
                            "texture `{}` left out: the model's textures exceed {} MiB",
                            image.name,
                            MAX_TEXTURE_BYTES >> 20
                        ));
                        None
                    } else {
                        spent += bytes;
                        match gpu.upload(&d, &image.name) {
                            Ok(t) => Some(t),
                            Err(e) => {
                                warnings.push(format!("texture `{}`: {e}", image.name));
                                None
                            }
                        }
                    }
                }
                Err(e) => {
                    warnings.push(format!("texture `{}`: {e}", image.name));
                    None
                }
            };
            textures.push(tex);
        }
        let (runs, bounds, uvs) = (runs(&mesh), mesh.bounds(), spread_uvs(&mesh));
        let id = next_id();
        let model = Model {
            mesh: OnceLock::from(mesh),
            whole: None,
            id,
            vertices,
            indices,
            textures,
            runs,
            shown: OnceLock::new(),
            bounds,
            uvs,
            wire: Mutex::new(None),
            posed: false,
            finer: Finers::default(),
        };
        Ok((model, warnings))
    }

    /// The same model with other vertices, as many as before: an animated mesh at a new time.
    /// Shares the index buffer and the textures; uploads only the vertices. Gets an id of its
    /// own, so caches keyed by geometry see the change.
    pub fn with_vertices(&self, gpu: &Gpu, vertices: Vec<penumbra_mesh::Vertex>) -> Result<Model, Error> {
        if vertices.len() != self.mesh().vertices.len() {
            return Err(Error::new("the new vertices do not match the model's"));
        }
        if self.whole.is_some() {
            // Its indices are those of the whole model.
            let model = self.with_mesh(gpu, Mesh { vertices, ..self.mesh().clone() })?;
            return Ok(Model { posed: true, ..model });
        }
        let mut v = Vec::with_capacity(vertices.len() * VERTEX_BYTES as usize);
        for x in &vertices {
            for f in x.position.iter().chain(&x.normal).chain(&x.uv) {
                v.extend_from_slice(&f.to_le_bytes());
            }
        }
        let (buffer, error) = gpu.scoped(|| {
            let b = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("animated vertices"),
                size: v.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue().write_buffer(&b, 0, &v);
            b
        });
        if let Some(e) = error {
            return Err(Error::new(format!("cannot upload the vertices: {e}")));
        }
        let mesh = Mesh { vertices, ..self.mesh().clone() };
        let (runs, bounds, uvs) = (runs(&mesh), mesh.bounds(), spread_uvs(&mesh));
        Ok(Model {
            mesh: OnceLock::from(mesh),
            whole: None,
            id: next_id(),
            vertices: buffer,
            indices: self.indices.clone(),
            textures: self.textures.clone(),
            runs,
            shown: OnceLock::new(),
            bounds,
            uvs,
            wire: Mutex::new(None),
            posed: true,
            finer: Finers::default(),
        })
    }

    /// The same model with other vertices and indices, the triangles in the same order, at the
    /// same places: new texture coordinates, with vertices copied at seams. Shares the textures.
    pub fn with_triangles(
        &self,
        gpu: &Gpu,
        vertices: Vec<penumbra_mesh::Vertex>,
        indices: Vec<u32>,
    ) -> Result<Model, Error> {
        if vertices.len() == self.mesh().vertices.len() && indices == self.mesh().indices {
            return Ok(Model { posed: self.posed, ..self.with_vertices(gpu, vertices)? });
        }
        self.with_mesh(gpu, Mesh { vertices, indices, ..self.mesh().clone() })
    }

    /// Another mesh with the same materials and images: a finer split of this one. Shares the
    /// textures. Safe to call off the cook thread.
    pub fn with_mesh(&self, gpu: &Gpu, mesh: Mesh) -> Result<Model, Error> {
        mesh.check()?;
        if mesh.images.len() != self.textures.len() {
            return Err(Error::new("the new mesh does not have the model's images"));
        }
        let mut v = Vec::with_capacity(mesh.vertices.len() * VERTEX_BYTES as usize);
        for x in &mesh.vertices {
            for f in x.position.iter().chain(&x.normal).chain(&x.uv) {
                v.extend_from_slice(&f.to_le_bytes());
            }
        }
        if v.len() as u64 > gpu.device().limits().max_buffer_size {
            return Err(Error::new(format!(
                "{} vertices exceed the GPU's largest buffer",
                mesh.vertices.len()
            )));
        }
        let i: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let buffer = |bytes: &[u8], usage: wgpu::BufferUsages, what: &str| -> Result<wgpu::Buffer, Error> {
            let (b, error) = gpu.scoped(|| {
                let b = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                    label: Some("derived model"),
                    size: bytes.len() as u64,
                    usage: usage | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                gpu.queue().write_buffer(&b, 0, bytes);
                b
            });
            match error {
                Some(e) => Err(Error::new(format!("cannot upload the {what}: {e}"))),
                None => Ok(b),
            }
        };
        let vertices = buffer(&v, wgpu::BufferUsages::VERTEX, "vertices")?;
        let indices = buffer(&i, wgpu::BufferUsages::INDEX, "indices")?;
        let (runs, bounds, uvs) = (runs(&mesh), mesh.bounds(), spread_uvs(&mesh));
        Ok(Model {
            mesh: OnceLock::from(mesh),
            whole: None,
            id: next_id(),
            vertices,
            indices,
            textures: self.textures.clone(),
            runs,
            shown: OnceLock::new(),
            bounds,
            uvs,
            wire: Mutex::new(None),
            posed: self.posed,
            finer: Finers::default(),
        })
    }

    /// The triangles, parts, materials and images. A piece has only its own triangles and the vertices
    /// they use, but every part and material of the whole, so their ids stay.
    pub fn mesh(&self) -> &Mesh {
        self.mesh.get_or_init(|| {
            let ranges: Vec<Range> = self.runs.iter().map(|r| r.range).collect();
            self.whole.as_ref().map(|w| w.mesh().only(&ranges)).unwrap_or_default()
        })
    }

    /// The model whose buffers this one draws from: itself unless it is a piece.
    fn whole(&self) -> &Model {
        self.whole.as_deref().unwrap_or(self)
    }

    /// The model this one is a piece of; `None` where it is none.
    pub(crate) fn piece_of(&self) -> Option<&Arc<Model>> {
        self.whole.as_ref()
    }

    /// The names of all parts by id, also of those a piece does not have.
    pub fn parts(&self) -> &Arc<Vec<String>> {
        &self.whole().mesh().parts
    }

    /// The file's materials.
    pub(crate) fn materials(&self) -> &[penumbra_mesh::Material] {
        &self.whole().mesh().materials
    }

    /// The ids of the parts this model has triangles of, in no order, some more than once.
    pub fn part_ids(&self) -> impl Iterator<Item = u32> {
        self.runs.iter().map(|r| r.range.part)
    }

    /// How many parts it has triangles of.
    fn shown_parts(&self) -> u32 {
        *self.shown.get_or_init(|| self.part_ids().collect::<HashSet<_>>().len() as u32)
    }

    pub fn triangle_count(&self) -> usize {
        self.runs.iter().map(|r| r.range.count as usize / 3).sum()
    }

    /// The middle of the box around the triangles, in the model's own space.
    pub fn middle(&self) -> [f32; 3] {
        let bounds = self.runs.iter().filter_map(|r| r.bounds).reduce(Bounds::union);
        bounds.map_or([0.0; 3], |b| b.center())
    }

    /// The model in pieces: the parts `group` gives the same number are one of them. Nothing is
    /// uploaded, the pieces draw from this model's buffers. The model itself where all parts stay together.
    pub fn split(self: &Arc<Self>, group: impl Fn(u32) -> u32) -> BTreeMap<u32, Arc<Model>> {
        let mut groups: BTreeMap<u32, Vec<Run>> = BTreeMap::new();
        for run in &self.runs {
            groups.entry(group(run.range.part)).or_default().push(*run);
        }
        if groups.len() < 2 {
            return groups.into_keys().map(|k| (k, self.clone())).collect();
        }
        let whole = self.whole.as_ref().unwrap_or(self);
        let piece = |runs: Vec<Run>| Model {
            mesh: OnceLock::new(),
            whole: Some(whole.clone()),
            id: next_id(),
            vertices: self.vertices.clone(),
            indices: self.indices.clone(),
            textures: self.textures.clone(),
            bounds: runs.iter().filter_map(|r| r.bounds).reduce(Bounds::union),
            runs,
            shown: OnceLock::new(),
            uvs: self.uvs,
            wire: Mutex::new(None),
            posed: self.posed,
            finer: Finers::up_to(self.finer.limit),
        };
        groups.into_iter().map(|(k, runs)| (k, Arc::new(piece(runs)))).collect()
    }

    /// The vertices a wireframe draws: three per triangle in index order (so a run of indices
    /// draws the same corners unindexed), each with its barycentric coordinates and, in the
    /// fourth float, a bit per edge that lies inside a flat polygon (bit k: the edge opposite
    /// corner k), then the next and the previous corner's position. Made once, on first use.
    pub(crate) fn wire(&self, gpu: &Gpu) -> Result<wgpu::Buffer, Error> {
        if let Some(whole) = &self.whole {
            return whole.wire(gpu);
        }
        let mesh = self.mesh();
        let mut slot = lock(&self.wire);
        if let Some(b) = slot.as_ref() {
            return Ok(b.clone());
        }
        let bytes = mesh.indices.len() as u64 * WIRE_BYTES;
        if bytes > gpu.device().limits().max_buffer_size {
            return Err(Error::new(format!(
                "{} triangles are too many for a wireframe",
                mesh.triangle_count()
            )));
        }
        let inside = inner_edges(mesh);
        let mut data = Vec::with_capacity(bytes as usize);
        for (t, corners) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            let mask = f32::from(inside.get(t).copied().unwrap_or(0));
            let at = |k: usize| {
                corners.get(k % 3).and_then(|i| mesh.vertices.get(*i as usize)).copied().unwrap_or_default()
            };
            for k in 0..3 {
                let v = at(k);
                let (next, previous) = (at(k + 1).position, at(k + 2).position);
                let mut bary = [0.0f32; 3];
                if let Some(b) = bary.get_mut(k) {
                    *b = 1.0;
                }
                let floats = v.position.iter().chain(&v.normal).chain(&v.uv).chain(&bary).chain([&mask]);
                for f in floats.chain(&next).chain(&previous) {
                    data.extend_from_slice(&f.to_le_bytes());
                }
            }
        }
        let (buffer, error) = gpu.scoped(|| {
            let b = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("wireframe"),
                size: data.len() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue().write_buffer(&b, 0, &data);
            b
        });
        if let Some(e) = error {
            return Err(Error::new(format!("cannot upload the wireframe: {e}")));
        }
        *slot = Some(buffer.clone());
        Ok(buffer)
    }

    /// Whether the model has texture coordinates a picture can lie on. A file without any gives
    /// every vertex the same.
    pub fn has_uvs(&self) -> bool {
        self.uvs
    }

    /// GPU memory of the vertex buffer alone: what a model posed by [`Model::with_vertices`]
    /// adds to the one it was posed from.
    pub fn vertex_bytes(&self) -> u64 {
        self.vertices.size()
    }

    /// GPU memory without the textures: what a model made from another one ([`Model::with_mesh`],
    /// [`Model::with_triangles`]) adds to it at most; of a piece only what it does not share with the
    /// whole model.
    pub fn own_bytes(&self) -> u64 {
        if self.whole.is_some() {
            return self.finer.bytes();
        }
        self.vertices.size()
            + self.indices.size()
            + lock(&self.wire).as_ref().map_or(0, wgpu::Buffer::size)
            + self.finer.bytes()
    }

    /// GPU memory of the buffers and textures; of a piece only what it does not share with the whole
    /// model.
    pub fn bytes(&self) -> u64 {
        let textures = self.textures.iter().flatten().map(Tex::bytes).sum::<u64>();
        self.own_bytes() + if self.whole.is_some() { 0 } else { textures }
    }

    /// How far a height map of one unit moves a vertex at most; `None` where the GPU refused the finer
    /// copy it needs. A piece may be drawn from a copy of the whole model.
    fn relief_reach(&self) -> Option<f32> {
        let models = [Some(self), self.whole.as_deref()].into_iter().flatten();
        models.filter(|m| !m.finer.failed()).map(|m| m.finer.reach()).reduce(f32::max)
    }

    /// Whether a height map can move this model: it needs texture coordinates and vertices that
    /// stay from frame to frame.
    pub fn takes_relief(&self) -> bool {
        self.uvs && !self.posed
    }

    /// The model with at most about `triangles` triangles in the copies a height map moves: for one
    /// that is only ever drawn small.
    pub fn with_relief_of(mut self, triangles: usize) -> Self {
        self.finer.limit = triangles;
        self
    }
}

/// Whether the vertices' texture coordinates differ at all. Stops at the first that does, so only
/// a mesh without any is walked to its end.
fn spread_uvs(mesh: &Mesh) -> bool {
    mesh.vertices.first().is_some_and(|a| mesh.vertices.iter().any(|v| v.uv != a.uv))
}

/// The ranges of `mesh`, each with its triangles' box ([`Model::runs`]).
fn runs(mesh: &Mesh) -> Vec<Run> {
    mesh.ranges
        .iter()
        .enumerate()
        .map(|(at, r)| {
            let corners = mesh
                .indices
                .get(r.first as usize..(r.first as usize).saturating_add(r.count as usize))
                .unwrap_or(&[])
                .iter()
                .filter_map(|i| mesh.vertices.get(*i as usize).map(|v| v.position));
            Run { range: *r, at, bounds: Bounds::of(corners) }
        })
        .collect()
}

/// A model id not given out before.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Per triangle, a bit per edge (bit k: the edge opposite corner k) inside a polygon: the
/// file's polygons where it has them (a flat grid of quads keeps its cell edges), else every
/// edge shared with exactly one other triangle that lies in the same plane: the diagonal of a
/// quad, the fan inside an n-gon. Edges are matched by their corners' positions, so vertices
/// split at a seam still meet.
pub(crate) fn inner_edges(mesh: &Mesh) -> Vec<u8> {
    let triangles = mesh.indices.as_chunks::<3>().0;
    if !mesh.inner_edges.is_empty() && mesh.inner_edges.len() == triangles.len() {
        return mesh.inner_edges.clone();
    }
    let position = |i: u32| mesh.vertices.get(i as usize).map(|v| v.position);
    let normals: Vec<Option<[f32; 3]>> = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(position);
            let (a, b, c) = (a?, b?, c?);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            (len > 0.0 && len.is_finite()).then(|| n.map(|x| x / len))
        })
        .collect();
    // Each edge's triangles and which of their edges it is.
    type Key = [u32; 3];
    let mut edges: HashMap<(Key, Key), Vec<(usize, u8)>> = HashMap::new();
    for (t, corners) in triangles.iter().enumerate() {
        for k in 0..3u8 {
            let a = corners.get(usize::from((k + 1) % 3)).and_then(|i| position(*i));
            let b = corners.get(usize::from((k + 2) % 3)).and_then(|i| position(*i));
            let (Some(a), Some(b)) = (a, b) else { continue };
            let (a, b) = (a.map(f32::to_bits), b.map(f32::to_bits));
            edges.entry(if a < b { (a, b) } else { (b, a) }).or_default().push((t, k));
        }
    }
    let mut mask = vec![0u8; triangles.len()];
    for shared in edges.values() {
        let &[(s, j), (t, k)] = shared.as_slice() else { continue };
        let (Some(Some(a)), Some(Some(b))) = (normals.get(s), normals.get(t)) else { continue };
        // Either winding: a flat polygon's triangles may face opposite ways in a sloppy file.
        if (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).abs() >= FLAT {
            if let Some(m) = mask.get_mut(s) {
                *m |= 1 << j;
            }
            if let Some(m) = mask.get_mut(t) {
                *m |= 1 << k;
            }
        }
    }
    mask
}

/// One model placed in the world.
#[derive(Clone)]
pub struct Item {
    pub model: Arc<Model>,
    /// Model to world.
    pub world: Mat4,
    /// Added to the model's part ids, so merged inputs keep distinct ids.
    pub part_offset: u32,
    /// Replaces the shading of the file's materials; `None`: they show as they are.
    pub material: Option<Arc<Material>>,
    /// Drawn once per instance, each placed by texels; `None`: once.
    pub instances: Option<Arc<Instances>>,
    /// What it shows of its material.
    pub copy: CopyLook,
}

/// What one copy shows of a material it shares with others. The values of [`Instances`] come on
/// top: tiles add up, opacity and glow multiply.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CopyLook {
    /// Which tile of the material's sheet ([`Material::sheet`]), counted along the rows from the top
    /// left; past the last one, and below 0, it starts over.
    pub tile: i32,
    /// 0 to 1, times the material's own. Of its whole look: highlights, reflections and a wireframe's
    /// faces fade too. An occluder takes no notice.
    pub opacity: f32,
    /// Multiplies the light the surface gives off ([`Material::emit`], [`Material::emit_map`]).
    pub glow: f32,
}

impl Default for CopyLook {
    fn default() -> Self {
        Self { tile: 0, opacity: 1.0, glow: 1.0 }
    }
}

impl Item {
    /// How often it is drawn at most. Where the number of copies is kept on the GPU
    /// ([`Instances::live`]) fewer may be drawn; this counts every one there may be.
    pub fn copies(&self) -> usize {
        self.instances.as_ref().map_or(1, |i| i.count() as usize)
    }

    /// Whether its material or its copies add their colour to what lies behind them.
    pub fn adds(&self) -> bool {
        self.material.as_ref().is_some_and(|m| m.add) || self.instances.as_ref().is_some_and(|i| i.add)
    }

    /// The model's box in the item's space; with instances, the extent grown by the model's
    /// reach from its origin in any direction (a copy may be turned and scaled). Sprites
    /// ([`Instances::face_camera`]) and lines ([`Instances::lines`]) are sized in the world's
    /// units, so their reach is left out here: [`Item::sprite_reach`], which [`Geo::bounds`]
    /// adds in the world.
    pub fn bounds(&self) -> Option<Bounds> {
        let mut b = self.model.bounds?;
        let lift = self.lift();
        if lift > 0.0 {
            b = Bounds { min: b.min.map(|x| x - lift), max: b.max.map(|x| x + lift) };
        }
        let Some(inst) = &self.instances else { return Some(b) };
        let reach = if inst.world_sized() { 0.0 } else { self.reach(b, inst) };
        let e = if inst.extent.is_finite() { inst.extent.max(0.0) } else { 0.0 } + reach;
        Some(Bounds { min: [-e; 3], max: [e; 3] })
    }

    /// The height map that moves this item's surface, `None` where nothing moves it: sprites, lines,
    /// models without texture coordinates and models with new vertices every frame.
    pub fn moved_by(&self) -> Option<&Tex> {
        let drawn = self.model.takes_relief() && !self.instances.as_ref().is_some_and(|i| i.world_sized());
        self.material.as_deref().filter(|_| drawn).and_then(Material::moves)
    }

    /// How far the height map can move the surface, in the model's units; 0 where it does not.
    pub fn lift(&self) -> f32 {
        let reach = self.moved_by().and_then(|_| self.model.relief_reach());
        self.material.as_deref().zip(reach).map_or(0.0, |(m, reach)| {
            let base = m.base();
            m.height.abs().min(crate::render::MAX_HEIGHT) * base.max(1.0 - base) * reach
        })
    }

    /// How far a sprite or a line reaches from its points in any direction, in the world's
    /// units; 0 for anything else. A line reaches half its width, its mitred corners up to four
    /// times that ([`MITRE_LIMIT`]). The widest line and the largest sprite count
    /// ([`Instances::scale_most`]).
    pub fn sprite_reach(&self) -> f32 {
        match (&self.instances, self.model.bounds) {
            (Some(inst), _) if inst.lines.is_some() => 0.5 * MITRE_LIMIT * size_of(inst),
            (Some(inst), Some(b)) if inst.face_camera => self.reach(b, inst),
            _ => 0.0,
        }
    }

    /// The model's reach from its origin times the size of the largest copy.
    fn reach(&self, b: Bounds, inst: &Instances) -> f32 {
        b.corners().iter().map(|c| c.iter().map(|x| x * x).sum::<f32>().sqrt()).fold(0.0, f32::max)
            * size_of(inst)
    }
}

/// The size of the largest copy: [`Instances::size`] times [`Instances::scale_most`]; a number
/// that is not finite counts as 1.
fn size_of(inst: &Instances) -> f32 {
    let finite = |v: f32| if v.is_finite() { v.abs() } else { 1.0 };
    finite(inst.size) * finite(inst.scale_most)
}

/// Copies of a model placed by textures on the GPU, one per texel of `position` (or the first
/// `count`): instance `i` reads texel `(i % width, i / width)` of each texture. Each is scaled,
/// then turned, then moved, inside the item's own placement.
#[derive(Clone)]
pub struct Instances {
    /// How many copies: the first this many texels. `None`: one per texel of `position`.
    pub count: Option<u32>,
    /// Where the number of copies is kept on the GPU: the first `u32` of this buffer, at most
    /// [`Instances::count`] of them are drawn (an indirect draw, so no copy past it costs
    /// anything). `None`: [`Instances::count`] copies.
    pub live: Option<crate::Buffer>,
    /// Multiplies every copy's scale.
    pub size: f32,
    /// Each copy stands square to the view in place of `aim`, its front (-y) to the viewer and
    /// its +z along the picture's up: sprites. In a shadow map it stands square to the light.
    /// The copies' positions are still in the item's space, the turn and size are in the
    /// world's.
    pub face_camera: bool,
    /// rgb: where each copy goes.
    pub position: Tex,
    /// rgb: the direction the model's +y turns to, its +z kept up as far as it can be; none,
    /// a texel past the end, or a zero direction: not turned. For lines of any length
    /// ([`Lines::runs`]) each point's place along its line and its line's points instead.
    pub aim: Option<Tex>,
    /// rgb: the scale along x, y, z; none or a texel past the end: 1.
    pub scale: Option<Tex>,
    /// The largest magnitude in [`Instances::scale`] as far as it is known (read back from the
    /// GPU, late): the reach of a copy, a sprite or a line grows by it. 1 without `scale`.
    pub scale_most: f32,
    /// rgb: multiplies the surface's colour; none or a texel past the end: white.
    pub color: Option<Tex>,
    /// Red: which tile of the material's sheet ([`Material::sheet`]) a copy shows, the whole part;
    /// past the last tile, and below 0, it starts over. None: copy `i` shows tile `i`, or every copy
    /// the first one where [`Instances::unsteady`].
    pub tile: Option<Tex>,
    /// Red: each copy's opacity, 0 to 1 ([`CopyLook::opacity`]); none or a texel past the end: 1.
    /// The copies of one draw are not sorted among each other.
    pub opacity: Option<Tex>,
    /// Red: each copy's glow ([`CopyLook::glow`]); none or a texel past the end: 1.
    pub glow: Option<Tex>,
    /// A copy's place in the list may change from frame to frame (particles), so it says nothing
    /// about which tile it shows.
    pub unsteady: bool,
    /// Half the side of a box around the item's origin that holds every copy, since the
    /// positions stay on the GPU: framing, shadow maps.
    pub extent: f32,
    /// `extent` comes from a box read back from the GPU a frame or more late: about right, and
    /// copies that moved since may lie outside it.
    pub late: bool,
    /// No box is known yet (none given, none read back so far): `extent` is a stand-in, and
    /// whatever frames the item by it should frame it again once one arrives.
    pub guess: bool,
    /// Lines through the points instead of a copy at each: see [`Lines`].
    pub lines: Option<Lines>,
    /// Sprites ([`Instances::face_camera`]): a disc is cut out of the model's square in the
    /// fragment stage, in every pass (so its shadow is a disc too). The model must be a unit
    /// square with its texture coordinates over it, as `prim::plane` makes it. A round sprite
    /// then costs what a square one costs.
    pub round: bool,
    /// Sprites: how far in from the outline the sprite fades out, 0 a hard edge to 1 a fade
    /// from the centre. A soft sprite is drawn again with the see-through surfaces.
    pub softness: f32,
    /// The copies add their colour to what lies behind them instead of covering it (glow,
    /// sparks): drawn after everything else, depth tested but not written, casting no shadow,
    /// and left out of the data pass. They leave the alpha as it is: light covers nothing, so
    /// a render of them alone stays see-through and adds its glow to whatever it is laid over.
    pub add: bool,
}

/// How far out a line's mitred corner may reach, in half widths; at sharper turns the corner is
/// pulled in to this (render.wgsl has the same number).
pub const MITRE_LIMIT: f32 = 4.0;

/// Lines through the points of [`Instances`]: copy `i` of the model (a unit quad) becomes the
/// segment from the point before `i` on its line to point `i`, a ribbon that faces the camera
/// (the light in a shadow map), [`Instances::size`] wide in the world's units times the red of
/// [`Instances::scale`] at each end, coloured by [`Instances::color`] blended along it. Where
/// two segments meet, their corners meet too (a mitred joint, shortened at sharp turns).
///
/// The points along one line are `stride` apart in the list, `len` of them make a line: point
/// `i` is number `(i / stride) % len` along its line. A first point has no segment, unless the
/// line is `closed` and longer than two points: then its segment comes from the line's last
/// point. `len` 0: one line through every point.
///
/// `pairs`: every two points are a line of their own, and copy `i` is the segment from point
/// `2i` to point `2i + 1`, so no copy is spent on a first point; `len`, `stride` and `closed`
/// say nothing then. [`Instances::count`] counts the lines; where [`Instances::live`] keeps the
/// number on the GPU, the number of lines is its second word.
///
/// `runs`: lines of any length, one after another. [`Instances::aim`] holds for each point its
/// place along its line (red) and the number of points on its line (green); `len` and `stride`
/// say nothing then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    pub len: u32,
    pub stride: u32,
    pub closed: bool,
    pub pairs: bool,
    pub runs: bool,
    /// The points past this many are none (the count where the CPU knows it, `u32::MAX`
    /// where not): a line ends there.
    pub limit: u32,
    /// The count is on the GPU ([`Instances::live`]): a line also ends at a point whose
    /// position texel is transparent, as the texels past such a count are.
    pub live: bool,
}

impl Instances {
    /// How many copies at most: where [`Instances::live`] keeps the number on the GPU, fewer
    /// may be drawn.
    pub fn count(&self) -> u32 {
        let texels = self.position.width().saturating_mul(self.position.height());
        self.count.map_or(texels, |n| n.min(texels))
    }

    /// Copies placed by `position`, one per texel, as they are: no count, size 1, not facing
    /// the camera.
    pub fn of(position: Tex) -> Self {
        Self {
            count: None,
            live: None,
            size: 1.0,
            face_camera: false,
            position,
            aim: None,
            scale: None,
            scale_most: 1.0,
            color: None,
            tile: None,
            opacity: None,
            glow: None,
            unsteady: false,
            extent: 0.0,
            late: false,
            guess: false,
            lines: None,
            round: false,
            softness: 0.0,
            add: false,
        }
    }

    /// Whether the copies are sized in the world's units whatever the item's placement does:
    /// sprites and lines.
    pub fn world_sized(&self) -> bool {
        self.face_camera || self.lines.is_some()
    }
}

/// Strongest [`Material::normal_strength`], either way.
pub const MAX_NORMAL_STRENGTH: f32 = 10.0;

/// Most columns and most rows of [`Material::sheet`].
pub const MAX_TILES: u32 = 256;

/// How a material answers light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shading {
    /// Its colour as it is, with or without lights.
    Constant,
    /// Lambert diffuse plus a Blinn-Phong highlight per light; black without lights.
    Phong,
    /// Metallic and rough as in glTF: Lambert diffuse and a GGX highlight (Cook-Torrance); black
    /// without lights.
    Pbr,
    /// Nothing, but what lies behind it is hidden: a real object standing in front of a
    /// projection, or a cut-out. Casts shadows. The pictures geo nodes show of themselves draw it
    /// as any surface.
    Occluder,
}

/// A material drawn as the edges of its triangles, over its faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wire {
    /// The lines' width in pixels of the render.
    pub width: f32,
    /// Leave out edges inside flat polygons (a quad's diagonal), as a modelling tool shows them.
    pub polygons: bool,
    /// What the faces between the lines show.
    pub faces: Faces,
    /// Linear, straight alpha: the faces' colour ([`Faces::Filled`]).
    pub fill: [f32; 4],
}

/// What a wireframe's faces show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Faces {
    /// Nothing: the lines behind show through.
    Open,
    /// The fill colour; opaque, it hides the lines behind.
    Filled,
    /// Nothing, but they hide the wireframe's lines behind them, as filled faces would; what
    /// else is behind shows through.
    Hidden,
}

/// A material from a `mat` node, put on geometry by `geo.assign_material`.
#[derive(Clone)]
pub struct Material {
    pub shading: Shading,
    /// Linear, straight alpha; replaces the file's colour.
    pub color: [f32; 4],
    /// Linear; the highlight's colour (phong).
    pub specular: [f32; 3],
    /// The highlight's exponent: higher is smaller and sharper (phong).
    pub shininess: f32,
    /// Linear; light the surface gives off by itself (phong, pbr).
    pub emit: [f32; 3],
    /// 0 a dielectric (plastic, paint, glass), 1 a metal, whose colour tints its reflections
    /// (pbr).
    pub metallic: f32,
    /// 0 a mirror, 1 matte (pbr).
    pub roughness: f32,
    /// Replaces the file's textures where given.
    pub texture: Option<Tex>,
    /// Columns and rows of the sheet that its pictures, maps included, are: each copy shows one tile
    /// ([`CopyLook::tile`], [`Instances::tile`]) in place of the whole picture. 1 by 1: no sheet.
    pub sheet: [u32; 2],
    /// A picture whose brightness, 0 to 1, says how far the surface stands out: the lights see
    /// its slopes (phong, pbr). Without texture coordinates it does nothing.
    pub height_map: Option<Tex>,
    /// How far white stands out along the normal, in the model's own units (metres, before the
    /// model is placed); below 0 it goes in.
    pub height: f32,
    /// The brightness, 0 to 1, that stays on the surface where the height map moves it: darker
    /// goes in, brighter stands out.
    pub height_base: f32,
    /// The height map moves the surface itself: outlines, shadows and the data output follow.
    /// Else it only shades it. A constant material shows a height map in no other way.
    pub moved: bool,
    /// Pictures of the surface's other properties, for the lit materials (phong, pbr): each takes
    /// the place of its number above. The channels are glTF's, so one packed picture serves
    /// several. The normal in the surface's own directions, red along the picture, green up (or
    /// down: `normal_down`), blue out of the surface, each -1 to 1 as 0 to 1.
    pub normal_map: Option<Tex>,
    /// The normal map's green points down the picture, as made for DirectX.
    pub normal_down: bool,
    /// How steep the normal map's slopes are: 1 as in the picture, 0 flat, below 0 bumps are dents.
    pub normal_strength: f32,
    /// Red: how much of the ambient and environment light arrives.
    pub occlusion_map: Option<Tex>,
    /// Its colour is the light the surface gives off.
    pub emit_map: Option<Tex>,
    /// Green (pbr).
    pub roughness_map: Option<Tex>,
    /// Blue (pbr).
    pub metallic_map: Option<Tex>,
    /// Only the triangles' edges show; `None`: the whole surface.
    pub wire: Option<Wire>,
    /// Casts shadows from the lights that cast them, and tints their light where see-through.
    pub shadows: bool,
    /// Adds its colour to what lies behind it instead of covering it, as [`Instances::add`] does.
    /// An occluder and a wireframe with hidden faces ([`Faces::Hidden`]) take no notice.
    pub add: bool,
    /// An occluder only: opaque black where it stands instead of the render's background, with
    /// its distance in the data pass, so a picture laid under the render stays hidden there too.
    pub cover: bool,
    /// An occluder's black cover only: how much of the black shows, 0 to 1. Below 1 the picture
    /// under the render shows through; the occluder still hides what is behind it.
    pub opacity: f32,
    /// A material program: WGSL hooks that move the vertices and say how the surface looks
    /// ([`crate::render::program`]). `None`: the shading above. With a program the fields above
    /// are what `pn_material` starts from, and how the material draws until the program has
    /// every pipeline a render needs.
    pub program: Option<crate::render::ProgramUse>,
}

impl Material {
    /// White, unlit: what a model shows without a material.
    pub fn constant() -> Self {
        Self {
            shading: Shading::Constant,
            color: [1.0; 4],
            specular: [0.0; 3],
            shininess: 1.0,
            emit: [0.0; 3],
            metallic: 0.0,
            roughness: 0.5,
            texture: None,
            sheet: [1; 2],
            height_map: None,
            height: 0.0,
            height_base: 0.0,
            moved: false,
            normal_map: None,
            normal_down: false,
            normal_strength: 1.0,
            occlusion_map: None,
            emit_map: None,
            roughness_map: None,
            metallic_map: None,
            wire: None,
            shadows: true,
            add: false,
            cover: false,
            opacity: 1.0,
            program: None,
        }
    }

    /// The height map, where it shows. A material with a program looks as the program says, and
    /// draws without the map while the program's pipelines are built.
    pub fn relief(&self) -> Option<&Tex> {
        let shows = self.program.is_none() && self.height.is_finite() && self.height != 0.0;
        self.height_map.as_ref().filter(|_| shows)
    }

    /// The height map, where it moves the surface. A wireframe keeps its place.
    pub fn moves(&self) -> Option<&Tex> {
        self.relief().filter(|_| self.moved && self.wire.is_none())
    }

    /// The maps beside the height map, where they show: normal, occlusion, emission, roughness and
    /// metallic.
    pub(crate) fn maps(&self) -> [Option<&Tex>; 5] {
        let pbr = self.program.is_none() && self.shading == Shading::Pbr;
        let lit = pbr || self.program.is_none() && self.shading == Shading::Phong;
        [
            self.normal_map.as_ref().filter(|_| lit),
            self.occlusion_map.as_ref().filter(|_| lit),
            self.emit_map.as_ref().filter(|_| lit),
            self.roughness_map.as_ref().filter(|_| pbr),
            self.metallic_map.as_ref().filter(|_| pbr),
        ]
    }

    /// The names of the maps that show, the height map first: those a model needs texture
    /// coordinates for.
    pub fn map_names(&self) -> Vec<&'static str> {
        let [normal, occlusion, emit, roughness, metallic] = self.maps();
        [
            ("height map", self.relief()),
            ("normal map", normal),
            ("occlusion map", occlusion),
            ("emission map", emit),
            ("roughness map", roughness),
            ("metallic map", metallic),
        ]
        .into_iter()
        .filter_map(|(name, t)| t.map(|_| name))
        .collect()
    }

    /// [`Material::normal_strength`] as the renderer takes it: 0 without a normal map.
    pub(crate) fn strength(&self) -> f32 {
        let strength = if self.normal_strength.is_finite() { self.normal_strength } else { 1.0 };
        self.maps()[0].map_or(0.0, |_| strength.clamp(-MAX_NORMAL_STRENGTH, MAX_NORMAL_STRENGTH))
    }

    /// [`Material::sheet`] as the renderer takes it: the columns and, 16 bits higher, the rows; 0
    /// without a sheet.
    pub(crate) fn tiles(&self) -> u32 {
        let [columns, rows] = self.sheet.map(|n| n.clamp(1, MAX_TILES));
        if columns * rows > 1 { columns | rows << 16 } else { 0 }
    }

    /// [`Material::height_base`] as the renderer takes it.
    pub(crate) fn base(&self) -> f32 {
        if self.height_base.is_finite() { self.height_base.clamp(0.0, 1.0) } else { 0.0 }
    }
}

/// The payload of `mat` data: a material, and a picture of it on a sphere for the editor's
/// thumbnail and the viewer.
#[derive(Clone)]
pub struct Mat {
    pub material: Arc<Material>,
    pub preview: Option<Tex>,
}

/// The payload of `geo` data: models placed in the world, and a picture of them for the
/// editor's thumbnail, the viewer and `node.snapshot`.
#[derive(Clone, Default)]
pub struct Geo {
    pub items: Vec<Item>,
    /// The part ids of models none of which is left. They stay taken, so that the ids of whatever is
    /// merged after them do not move.
    pub removed: Vec<Removed>,
    pub preview: Option<Tex>,
}

/// The part ids a model had that was removed.
#[derive(Clone)]
pub struct Removed {
    /// As [`Item::part_offset`].
    pub part_offset: u32,
    /// The parts' names by id.
    pub parts: Arc<Vec<String>>,
}

impl Geo {
    pub fn single(model: Arc<Model>) -> Self {
        Self {
            items: vec![Item {
                model,
                world: IDENTITY,
                part_offset: 0,
                material: None,
                instances: None,
                copy: CopyLook::default(),
            }],
            ..Self::default()
        }
    }

    /// The lists of part names with the id of their first, those of removed parts first. The pieces of
    /// one model share a list, which comes once.
    fn named(&self) -> Vec<(u32, &Arc<Vec<String>>)> {
        let mut seen = HashSet::new();
        let removed = self.removed.iter().map(|r| (r.part_offset, &r.parts));
        let shown = self.items.iter().map(|i| (i.part_offset, i.model.parts()));
        removed.chain(shown).filter(|(at, names)| seen.insert((*at, Arc::as_ptr(names)))).collect()
    }

    /// Number of part ids: one past the highest, those of removed parts included.
    pub fn part_count(&self) -> u32 {
        let past =
            |at: u32, names: &[String]| at.saturating_add(u32::try_from(names.len()).unwrap_or(u32::MAX));
        let removed = self.removed.iter().map(|r| past(r.part_offset, &r.parts));
        removed.chain(self.items.iter().map(|i| past(i.part_offset, i.model.parts()))).max().unwrap_or(0)
    }

    /// The ids of removed parts for `copies` copies of the geometry, the ids of each `part_count` after
    /// those of the one before: a list of names per copy, however much was removed.
    pub fn removed_in_copies(&self, copies: usize) -> Vec<Removed> {
        if self.removed.is_empty() {
            return Vec::new();
        }
        let (parts, step) = (Arc::new(self.part_names()), self.part_count());
        let at = |k: usize| u32::try_from(k).unwrap_or(u32::MAX).saturating_mul(step);
        (0..copies).map(|k| Removed { part_offset: at(k), parts: parts.clone() }).collect()
    }

    /// How many parts there are to see: ids of parts that were removed, or are empty in the file, do
    /// not count.
    pub fn shown_parts(&self) -> u32 {
        // Items that share an id are pieces of one model, which have no part in common, or lines of the
        // same points.
        let shown = self.items.iter().fold(0u32, |n, i| n.saturating_add(i.model.shown_parts()));
        shown.min(self.part_count())
    }

    /// Every part id with its name and how many triangles it has here: none where the part was removed,
    /// or is empty in the file.
    pub fn part_info(&self) -> BTreeMap<u32, (String, usize)> {
        let mut parts: BTreeMap<u32, (String, usize)> = BTreeMap::new();
        for (at, names) in self.named() {
            for (id, name) in (at..=u32::MAX).zip(names.iter()) {
                parts.entry(id).or_insert_with(|| (name.clone(), 0));
            }
        }
        for item in &self.items {
            for r in item.model.runs.iter().map(|r| r.range) {
                if let Some((_, n)) = parts.get_mut(&item.part_offset.saturating_add(r.part)) {
                    *n += r.count as usize / 3;
                }
            }
        }
        parts
    }

    /// Name of every part id (later items win where ids overlap, which merges never make).
    pub fn part_names(&self) -> Vec<String> {
        let mut names = vec![String::new(); self.part_count() as usize];
        for (at, list) in self.named() {
            for (slot, n) in names.iter_mut().skip(at as usize).zip(list.iter()) {
                slot.clone_from(n);
            }
        }
        names
    }

    /// GPU memory of the models, each once however many items show it or pieces of it.
    pub fn gpu_bytes(&self) -> u64 {
        let mut models: HashMap<u64, u64> = HashMap::new();
        for model in self.items.iter().map(|i| &*i.model) {
            let whole = model.whole();
            models.entry(whole.id).or_insert_with(|| whole.bytes());
            models.entry(model.id).or_insert_with(|| model.bytes());
        }
        models.values().sum()
    }

    /// Every copy's, counting every copy there may be where their number is on the GPU.
    pub fn triangle_count(&self) -> usize {
        self.items.iter().map(|i| i.model.triangle_count() * i.copies()).sum()
    }

    pub fn vertex_count(&self) -> usize {
        self.items.iter().map(|i| i.model.mesh().vertices.len()).sum()
    }

    /// The world bounds: each model's box moved by its matrix, sprites grown by their size.
    pub fn bounds(&self) -> Option<Bounds> {
        let mut out: Option<Bounds> = None;
        for item in &self.items {
            let Some(b) = item.bounds() else { continue };
            let r = item.sprite_reach();
            for c in b.corners() {
                let p = transform(&item.world, c.map(f64::from)).map(|x| x as f32);
                for q in [p.map(|v| v - r), p.map(|v| v + r)] {
                    out = Some(out.map_or(Bounds { min: q, max: q }, |o| o.with(q)));
                }
            }
        }
        out
    }
}

pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let bt = transpose(b);
    a.map(|row| bt.map(|col| row.iter().zip(&col).map(|(x, y)| x * y).sum()))
}

pub fn transpose(m: &Mat4) -> Mat4 {
    let [[a, b, c, d], [e, f, g, h], [i, j, k, l], [m0, n, o, p]] = *m;
    [[a, e, i, m0], [b, f, j, n], [c, g, k, o], [d, h, l, p]]
}

pub fn transform(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    let v = [p[0], p[1], p[2], 1.0];
    let [r0, r1, r2, _] = m;
    let dot = |r: &[f64; 4]| r.iter().zip(&v).map(|(a, b)| a * b).sum();
    [dot(r0), dot(r1), dot(r2)]
}

/// The matrix for normals; it lives in the mesh crate, which bakes matrices into meshes for
/// writing them to files.
pub use penumbra_mesh::normal_matrix;

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(x: f64, y: f64, z: f64) -> Mat4 {
        [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, z, 0.0], [0.0, 0.0, 0.0, 1.0]]
    }

    #[test]
    fn normal_matrix_is_not_shrunk_by_a_small_scale() {
        // Millimetres to metres: the cofactors alone are 1e-6.
        let n = normal_matrix(&scale(0.001, 0.001, 0.001));
        assert_eq!(n, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        // Uneven: normals lean towards the squashed axis.
        let n = normal_matrix(&scale(0.001, 0.002, 0.004));
        assert!((n[0][0] - 1.0).abs() < 1e-12 && (n[2][2] - 0.25).abs() < 1e-12);
    }

    #[test]
    fn inner_edges_are_the_diagonals_of_flat_quads() {
        // A unit quad as two triangles, and a third one folded up along the quad's right edge.
        let at = |p: [f32; 3]| penumbra_mesh::Vertex { position: p, ..Default::default() };
        let mesh = Mesh {
            vertices: vec![
                at([0.0, 0.0, 0.0]),
                at([1.0, 0.0, 0.0]),
                at([1.0, 1.0, 0.0]),
                at([0.0, 1.0, 0.0]),
                at([1.0, 0.0, 1.0]),
            ],
            indices: vec![0, 1, 2, 0, 2, 3, 1, 4, 2],
            ..Default::default()
        };
        // The diagonal 0-2 is opposite the first triangle's second corner and the second
        // triangle's third; the fold 1-2 stays.
        assert_eq!(inner_edges(&mesh), vec![0b010, 0b100, 0]);
    }

    #[test]
    fn inner_edges_follow_the_files_polygons() {
        // Two flat quads side by side and a pentagon: the shared edge between the quads stays,
        // only the fans' own edges are inside.
        let obj = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 2 0 0\nv 2 1 0\nf 1 2 3 4\nf 2 5 6 3\n\
                   v 0 0 1\nv 1 0 1\nv 2 1 1\nv 1 2 1\nv 0 1 1\nf 7 8 9 10 11\n";
        let parse = |text: &str| {
            let none = |_: &str| Err(penumbra_mesh::Error::new("no sidecar"));
            penumbra_mesh::parse("t.obj", text.as_bytes(), &none, &penumbra_mesh::Limits::default()).unwrap()
        };
        let loaded = parse(obj);
        // Quads: (1 2 3) and (1 3 4); the pentagon: (7 8 9), (7 9 10), (7 10 11).
        let fans = vec![0b010, 0b100, 0b010, 0b100, 0b010, 0b110, 0b100];
        assert_eq!(loaded.mesh.inner_edges, fans);
        assert_eq!(inner_edges(&loaded.mesh), fans);
        // A file of triangles only says nothing; flat neighbours are guessed again.
        let tris = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3\nf 1 3 4\n";
        let loaded = parse(tris);
        assert!(loaded.mesh.inner_edges.is_empty());
        assert_eq!(inner_edges(&loaded.mesh), vec![0b010, 0b100]);
    }

    #[test]
    fn sprites_keep_their_world_size_in_the_bounds_of_a_scaled_item() {
        let Some(gpu) = crate::testing::gpu() else { return };
        let (model, _) =
            Model::upload(&gpu, penumbra_mesh::prim::plane([1.0, 1.0]).unwrap(), "sprite").unwrap();
        let position = crate::Tex::new_float(&gpu, 1, 1, "position").unwrap();
        // One point at the origin, a sprite 1 m wide in the world, the cloud scaled down 100
        // times after: the sprite stays 1 m wide, so the box must reach half a metre out.
        let sprites = Instances { size: 1.0, face_camera: true, ..Instances::of(position) };
        let mut item = Item {
            model: Arc::new(model),
            world: scale(0.01, 0.01, 0.01),
            part_offset: 0,
            material: None,
            instances: Some(Arc::new(sprites.clone())),
            copy: CopyLook::default(),
        };
        let reach = |item: &Item| {
            let geo = Geo { items: vec![item.clone()], ..Geo::default() };
            let b = geo.bounds().unwrap();
            b.max[0].min(-b.min[0])
        };
        assert!(reach(&item) >= 0.5 * 2f32.sqrt() - 1e-4, "{}", reach(&item));
        // Scaled up, no more than needed.
        item.world = scale(100.0, 100.0, 100.0);
        assert!((reach(&item) - 0.5 * 2f32.sqrt()).abs() < 1e-3, "{}", reach(&item));
        // Copies scale with the item.
        item.instances = Some(Arc::new(Instances { face_camera: false, ..sprites }));
        assert!((reach(&item) - 50.0 * 2f32.sqrt()).abs() < 1e-2, "{}", reach(&item));
    }

    #[test]
    fn normal_matrix_keeps_normals_outward_when_mirrored() {
        let n = normal_matrix(&scale(-0.001, 0.001, 0.001));
        // The cofactor flips y and z; the determinant's sign flips all back: x mirrors.
        assert_eq!(n, [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    }
}
