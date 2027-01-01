//! `tex.surface_mapper`: many pictures on many surfaces in one projector's picture, as
//! TouchDesigner's kantanMapper does. The surfaces are text in `surfaces` ([`crate::surfaces`]);
//! [`penumbra_gpu::surfaces`] draws them.
//!
//! The meshes depend on the text and the size only, so a video on a surface or a brightness that
//! follows the music costs one draw per surface and nothing else. An input that no surface shows
//! right now does not cook for this node.

mod letters;

use std::collections::BTreeMap;
use std::sync::Arc;

use penumbra_core::{Chans, Error, ParamSpec};
use penumbra_gpu::readback::srgb_to_linear;
use penumbra_gpu::surfaces::{Content, Draw, Grid, Mesh, Surfaces as Drawer};
use penumbra_gpu::{FLOAT_FORMAT, FORMAT, Gpu, Tex, TexRing};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, Density, FnNodeType, InputChoice, MAX_RUN, NodeDef,
    NodeDesc, NodeTypes, Operator,
};

use super::{gpu, side, sized, waiting};
use crate::on_gpu;
use crate::surfaces::{self, Problem, Surface, SurfaceMesh};

pub const SURFACE_MAPPER: &str = "tex.surface_mapper";
/// The param that holds the surfaces.
pub const SURFACES: &str = "surfaces";
/// The index of the `level` input, after the run of pictures.
const LEVEL: usize = MAX_RUN;
/// Most surfaces a warning names.
const NAMED: usize = 4;

fn desc() -> NodeDesc {
    sized(NodeDesc::new(
        SURFACE_MAPPER,
        "Maps many pictures onto many surfaces in one projector's picture. A surface here is one face of the object, such as a wall, a window or a sign",
    ))
    .param(ParamSpec::bool("pattern", false).doc(
        "A grid with its name on every surface instead of the pictures, to line the surfaces up. Each group has its own colour. Hidden surfaces stay hidden, `level` and soft edges do not count",
    ))
    .param(ParamSpec::text(SURFACES, "").multiline().doc(
        "One surface per line, the last one in front: `NAME quad in0 x,y x,y x,y x,y` with the corners top left, top right, bottom right, bottom left, or `NAME path in0 x,y x,y x,y ...` with 3 points or more. Positions run from 0,0 top left to 1,1 bottom right of the picture. `~dx,dy~dx,dy` behind a point bends the edge that starts there. After the points, each optional: `part x,y w,h` shows a part of the input, `soft 0.02` fades the edge inwards (in picture heights), `group NAME`, `off` hides the surface. `#` starts a comment",
    ))
    .param(super::format::param(super::format::DOC))
    .input_run(
        "in",
        DataKind::Tex,
        2,
        "The pictures. Each surface names the one it shows, and several may show the same. An input that no visible surface shows does not cook",
    )
    .input_steering("level")
    .describe_input(
        "level",
        "Brightness by name. A channel named like a surface or a group fades that surface or group: 1 shows it as it is, 0 or below leaves it out. Above 1 counts as 1. A surface with a channel of its own in a group with one gets both multiplied. Without a channel it is 1",
    )
    .describe_output("out", "The projector's picture, at width x height. Transparent where no surface is")
}

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(
        FnNodeType::new(desc(), || Box::new(SurfaceMapper::default()) as Box<dyn Operator>)
            .choose_inputs(choose)
            .warm_up(on_gpu(warm_up)),
    )
}

/// Compiles the pipelines ahead of the first node and draws the grid's letters.
fn warm_up(gpu: &Gpu) -> Result<(), Error> {
    letters::warm_up();
    gpu.warm_surfaces(FORMAT)
}

/// The brightness `level` gives a surface: its own channel's times its group's, 0 to 1.
pub(super) fn level(chans: Option<&Chans>, name: &str, group: Option<&str>) -> f64 {
    let Some(chans) = chans else { return 1.0 };
    let of = |name: &str| {
        let v = chans.value(Some(name)).filter(|v| v.is_finite());
        v.map_or(1.0, |v| v.clamp(0.0, 1.0))
    };
    // One channel for both, when they share the name.
    of(name) * group.filter(|g| *g != name).map_or(1.0, of)
}

/// The inputs a visible surface shows; none under the grid.
fn choose(cx: &InputChoice<'_>) -> Option<Vec<usize>> {
    if cx.bool("pattern")? {
        return Some(Vec::new());
    }
    let chans = cx.chans(LEVEL);
    let mut wanted = [false; MAX_RUN];
    for s in surfaces::brief(cx.text(SURFACES)?) {
        if !s.off
            && level(chans, s.name, s.group) > 0.0
            && let Some(w) = wanted.get_mut(s.input)
        {
            *w = true;
        }
    }
    Some((0..).zip(wanted).filter(|(i, w)| *w && cx.connected(*i)).map(|(i, _)| i).collect())
}

/// What the meshes depend on.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    text: String,
    size: (u32, u32),
    pattern: bool,
}

/// A mesh with what it was made from: the shape, the size and how far its edge reaches.
struct Made {
    surface: Surface,
    size: (u32, u32),
    band: f64,
    mesh: Arc<SurfaceMesh>,
}

/// A surface that can be drawn, by its index in the list; its mesh has the same place among the
/// drawer's.
struct Ready {
    surface: usize,
    /// The name on the grid: its letters, its width and its size on the surface.
    name: (Vec<[f32; 2]>, f32, [f32; 2]),
    color: [f32; 3],
}

#[derive(Default)]
struct SurfaceMapper {
    ring: TexRing,
    drawer: Drawer,
    key: Option<Key>,
    list: Vec<Surface>,
    ready: Vec<Ready>,
    /// The last good shape of each quad by name, drawn while its corners cross.
    held: BTreeMap<String, Surface>,
    made: BTreeMap<String, Made>,
    /// Surfaces that are not as the text says, as a warning.
    problems: Vec<String>,
    /// Per input, the pixels it needs per pixel of the picture.
    needs: Vec<Option<[f64; 2]>>,
    sheet: Option<Tex>,
    /// A picture has been drawn.
    drawn: bool,
}

/// The width of the grid's lines in pixels: two at 1080p.
fn grid_line(size: (u32, u32)) -> f32 {
    (size.1 as f32 / 540.0).max(1.0)
}

impl SurfaceMapper {
    /// Brings the surfaces and their meshes up to `key`. A text that does not parse changes
    /// nothing.
    fn update(&mut self, gpu: &Gpu, key: Key) -> Result<(), CookError> {
        if self.key.as_ref() == Some(&key) {
            return Ok(());
        }
        let list = surfaces::parse(&key.text).map_err(CookError::Failed)?;
        let size = key.size;
        let groups = surfaces::groups(&list);
        let mut made = BTreeMap::new();
        let mut held = BTreeMap::new();
        let mut meshes: Vec<Arc<SurfaceMesh>> = Vec::new();
        let (mut ready, mut problems) = (Vec::new(), Vec::new());
        let mut needs: Vec<Option<[f64; 2]>> = vec![None; MAX_RUN];
        for (i, s) in list.iter().enumerate() {
            let last = self.held.get(&s.name).filter(|h| h.kind == s.kind);
            if s.off {
                // What it held stays for when it shows again.
                if let Some(h) = last {
                    held.insert(s.name.clone(), h.clone());
                }
                continue;
            }
            let band =
                if key.pattern { f64::from(grid_line(size)) * 2.0 } else { s.soft * f64::from(size.1) };
            let make = |s: &Surface| {
                let same = |m: &&Made| {
                    (m.surface.kind, &m.surface.points, m.size, m.band) == (s.kind, &s.points, size, band)
                };
                match self.made.get(&s.name).filter(same) {
                    Some(m) => Ok(m.mesh.clone()),
                    None => surfaces::mesh(s, size, band).map(Arc::new),
                }
            };
            let (shape, mesh) = match (make(s), last) {
                (Ok(mesh), _) => (s.clone(), mesh),
                (Err(Problem::Crossed), Some(last)) => {
                    let mut shape = s.clone();
                    shape.points.clone_from(&last.points);
                    let Ok(mesh) = make(&shape) else { continue };
                    problems.push(format!("the corners of `{}` cross, so it stays as it was", s.name));
                    (shape, mesh)
                }
                (Err(Problem::Crossed), None) => {
                    problems.push(format!("the corners of `{}` cross, so it does not show", s.name));
                    continue;
                }
                (Err(Problem::Flat), _) => {
                    problems.push(format!("the points of `{}` enclose nothing", s.name));
                    continue;
                }
            };
            if let (Some(need), Some(of)) = (needs.get_mut(s.input), surfaces::demand(&shape, size)) {
                let of = [of[0] / f64::from(size.0.max(1)), of[1] / f64::from(size.1.max(1))];
                *need = Some(need.map_or(of, |n| [n[0].max(of[0]), n[1].max(of[1])]));
            }
            let name = if key.pattern {
                let (letters, width) = letters::place(&s.name);
                let [w, h] = surfaces::extent(&shape, size).map(|v| (v as f32).max(1.0));
                // A fifth of the surface high, or as wide as fits.
                let em = (h * 0.22).min(w * 0.8 / (width + 0.5)).max(0.1);
                (letters, width, [w / em, h / em])
            } else {
                Default::default()
            };
            let color = surfaces::color(&groups, s).map(srgb_to_linear);
            ready.push(Ready { surface: i, name, color });
            held.insert(s.name.clone(), shape.clone());
            made.insert(s.name.clone(), Made { surface: shape, size, band, mesh: mesh.clone() });
            meshes.push(mesh);
        }
        let views: Vec<Mesh<'_>> = meshes
            .iter()
            .map(|m| Mesh { vertices: &m.vertices, core: &m.core, edge: &m.edge, outline: &m.outline })
            .collect();
        self.drawer.set_meshes(gpu, &views)?;
        (self.made, self.held, self.ready, self.problems, self.needs) = (made, held, ready, problems, needs);
        self.list = list;
        self.key = Some(key);
        Ok(())
    }
}

/// `problems` as one warning that names the first few.
fn warn(cx: &CookContext<'_>, problems: &[String]) {
    for p in problems.iter().take(NAMED) {
        cx.warn(p.clone());
    }
    if problems.len() > NAMED {
        cx.warn(format!("{} more", problems.len() - NAMED));
    }
}

impl Operator for SurfaceMapper {
    fn gpu_bytes(&self) -> u64 {
        self.ring.bytes() + self.drawer.bytes() + self.sheet.as_ref().map_or(0, Tex::bytes)
    }

    fn trim(&mut self) {
        self.ring.trim();
        self.drawer.trim();
    }

    fn density(&self, _def: &NodeDef, _desc: &NodeDesc, input: usize) -> Density {
        match self.needs.get(input).copied().flatten() {
            Some(need) => Density::needs(need),
            None => Density::Unrelated,
        }
    }

    fn sets_size(&self, _def: &NodeDef, _desc: &NodeDesc) -> bool {
        true
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = gpu(cx)?;
        let size = (side(cx, "width")?, side(cx, "height")?);
        let mut format = super::format::asked(cx, gpu)?;
        if format == FLOAT_FORMAT && !gpu.float_blending() {
            cx.warn("format 32f: this GPU cannot blend 32-bit floats, so the node writes 16f");
            format = FORMAT;
        }
        let pattern = cx.bool("pattern")?;
        self.update(gpu, Key { text: cx.text(SURFACES)?.to_string(), size, pattern })?;
        if !pattern {
            self.sheet = None;
        } else if self.sheet.is_none() {
            self.sheet = Some(letters::upload(gpu)?);
        }
        let mut problems = self.problems.clone();
        let chans = cx.input_as::<Chans>(LEVEL);
        let mut draws = Vec::with_capacity(self.ready.len());
        let mut awaited = false;
        for (mesh, ready) in self.ready.iter().enumerate() {
            let Some(s) = self.list.get(ready.surface) else { continue };
            if let Some(sheet) = &self.sheet {
                let (letters, width, em) = &ready.name;
                let content = Content::Grid(Grid {
                    color: ready.color,
                    line: grid_line(size),
                    em: *em,
                    width: *width,
                    letters,
                    sheet,
                });
                draws.push(Draw { mesh, content, level: 1.0, soft: 0.0 });
                continue;
            }
            let level = level(chans, &s.name, s.group.as_deref());
            if level <= 0.0 {
                continue;
            }
            if cx.def().inputs.get(s.input).copied().flatten().is_none() {
                problems.push(format!("nothing is wired to in{}, which `{}` shows", s.input, s.name));
                continue;
            }
            // Wired without a picture yet: it comes with a later cook.
            let Some(tex) = cx.input_as::<Tex>(s.input) else {
                awaited = true;
                continue;
            };
            draws.push(Draw {
                mesh,
                content: Content::Picture { tex, part: s.part.map(|v| v as f32) },
                level: level as f32,
                soft: (s.soft * f64::from(size.1)) as f32,
            });
        }
        warn(cx, &problems);
        if awaited && draws.is_empty() && !self.drawn {
            return Err(waiting(cx));
        }
        let target = self.ring.next_in(gpu, size.0, size.1, format, SURFACE_MAPPER)?;
        self.drawer.render(gpu, &target, &draws)?;
        self.drawn = true;
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Tex, target)]))
    }
}
