//! `mat` nodes: materials as in TouchDesigner, put on geometry by `geo.assign_material`. `mat.constant`
//! shows its colour as it is, with or without lights; `mat.phong` and `mat.pbr` (metallic and rough
//! as in glTF) answer the render's lights and are black without them. `mat.wireframe` draws only
//! the edges, unlit; `mat.occluder` draws nothing (or black) but hides what is behind it.
//! `mat.shader` takes its look from a WGSL file of the project ([`shader`]).
//!
//! A material replaces the file's colours and textures: its colour, times its texture input
//! where connected. The data on a `mat` connection is a [`Mat`]: the
//! material and a picture of it on a sphere.
//!
//! A material with a wired texture waits until the picture exists, so its geometry never shows
//! plain white for the frames a shader takes to compile. A texture input that has failed does
//! not hold the geometry back: the material then draws without the picture and warns. The same
//! holds for the other pictures: a height map, whose brightness says how far a surface stands out,
//! and those of a lit material's other properties (`normal_map` and on), each of which takes the
//! place of its param.

use std::sync::Arc;
use std::time::{Duration, Instant};

use half::f16;
use penumbra_core::{Curve, Error, ParamSpec, Unit};
use penumbra_gpu::environment::EnvironmentMaps;
use penumbra_gpu::geo::{Faces, MAX_NORMAL_STRENGTH, MAX_TILES, Material, Model, Shading, Wire};
use penumbra_gpu::image::Decoded;
use penumbra_gpu::render::{Environment, Light, LightKind, MAX_HEIGHT, Renderer};
use penumbra_gpu::{Geo, Gpu, Mat, Tex};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDesc, NodeTypes, Operator,
};
use penumbra_mesh::prim;

mod shader;

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    types.register(FnNodeType::new(
        NodeDesc::new(
            "mat.constant",
            "Shows a surface in its own colour, unaffected by lights. Use it for projection content that should stay the same brightness as lighting changes.",
        )
        .param(color())
        .param(blend())
        .param(height())
        .param(height_base())
        .param(sheet_side("sheet_columns", COLUMNS_DOC))
        .param(sheet_side("sheet_rows", ROWS_DOC))
        .input("texture", DataKind::Tex)
        .input("height_map", DataKind::Tex)
        .describe_input("height_map", "A picture that moves the surface, still or moving: white stands out by `height`, black stays. This material has no light and shade, so the relief shows in its outline and where it hides what is behind it. The model needs texture coordinates, but not many triangles")
        .output("out", DataKind::Mat),
        || Box::new(MatNode::new(Shading::Constant)) as Box<dyn Operator>,
    ))?;
    types.register(FnNodeType::new(
        NodeDesc::new(
            "mat.pbr",
            "Simulates materials such as metal or plastic under scene lights. Adjust roughness for a matte or glossy finish. Add light.environment for reflections.",
        )
        .param(color())
        .param(
            ParamSpec::float("metallic", 0.0)
                .clamp(0.0, 1.0)
                .doc("0: plastic, paint, glass; 1: metal, whose colour tints its reflections. Does nothing while `metallic_map` is wired"),
        )
        .param(
            ParamSpec::float("roughness", 0.5)
                .clamp(0.0, 1.0)
                .doc("0: a mirror; 1: matte. Does nothing while `roughness_map` is wired"),
        )
        .param(blend())
        .param(height())
        .param(height_base().applies_when("relief", &["moved"]))
        .param(relief())
        .param(normal_strength())
        .param(normal_y())
        .param(emit())
        .param(sheet_side("sheet_columns", COLUMNS_DOC))
        .param(sheet_side("sheet_rows", ROWS_DOC))
        .input("texture", DataKind::Tex)
        .input("height_map", DataKind::Tex)
        .describe_input("height_map", HEIGHT_MAP_DOC)
        .input("normal_map", DataKind::Tex)
        .describe_input("normal_map", NORMAL_MAP_DOC)
        .input("occlusion_map", DataKind::Tex)
        .describe_input("occlusion_map", OCCLUSION_MAP_DOC)
        .input("emit_map", DataKind::Tex)
        .describe_input("emit_map", EMIT_MAP_DOC)
        .input("roughness_map", DataKind::Tex)
        .describe_input("roughness_map", "The roughness at each place, in place of `roughness`: 0 a mirror, 1 matte. The green channel counts, so a grey picture and a packed glTF one both work")
        .input("metallic_map", DataKind::Tex)
        .describe_input("metallic_map", "Where the surface is metal, in place of `metallic`: 0 none, 1 metal. The blue channel counts, so a grey picture and a packed glTF one both work")
        .output("out", DataKind::Mat),
        || Box::new(MatNode::new(Shading::Pbr)) as Box<dyn Operator>,
    ))?;
    types.register(FnNodeType::new(
        NodeDesc::new("mat.phong", "Adds a shiny highlight to a lit surface. Without lights it looks black.")
            .param(color())
            .param(
                ParamSpec::color("specular", [0.5, 0.5, 0.5, 1.0])
                    .doc("The highlight's colour; alpha is unused"),
            )
            .param(
                ParamSpec::float("shininess", 32.0)
                    .clamp(1.0, 4096.0)
                    .range(1.0, 512.0)
                    .curve(Curve::Log)
                    .doc("Higher: a smaller, sharper highlight"),
            )
            .param(blend())
            .param(height())
            .param(height_base().applies_when("relief", &["moved"]))
            .param(relief())
            .param(normal_strength())
            .param(normal_y())
            .param(emit())
            .param(sheet_side("sheet_columns", COLUMNS_DOC))
            .param(sheet_side("sheet_rows", ROWS_DOC))
            .input("texture", DataKind::Tex)
            .input("height_map", DataKind::Tex)
            .describe_input("height_map", HEIGHT_MAP_DOC)
            .input("normal_map", DataKind::Tex)
            .describe_input("normal_map", NORMAL_MAP_DOC)
            .input("occlusion_map", DataKind::Tex)
            .describe_input("occlusion_map", OCCLUSION_MAP_DOC)
            .input("emit_map", DataKind::Tex)
            .describe_input("emit_map", EMIT_MAP_DOC)
            .output("out", DataKind::Mat),
        || Box::new(MatNode::new(Shading::Phong)) as Box<dyn Operator>,
    ))?;
    types.register(FnNodeType::new(
        NodeDesc::new("mat.wireframe", "Draws the edges of a model as lines. Leave the faces open, fill them with colour or hide the lines behind them.")
            .param(
                ParamSpec::color("color", [1.0; 4])
                    .doc("The lines' colour: linear RGBA, straight alpha; times the texture input"),
            )
            .param(
                ParamSpec::float("line_width", 1.5)
                    .clamp(0.1, 64.0)
                    .range(0.5, 8.0)
                    .unit(Unit::Pixels)
                    .doc("The lines' width in pixels of the render"),
            )
            .param(
                ParamSpec::choice("edges", &["polygons", "triangles"])
                    .doc("Which edges get a line")
                    .choice_doc(
                        "polygons",
                        "only the outlines of the file's polygons (OBJ faces); in a mesh of plain triangles, diagonals across flat faces are left out too",
                    )
                    .choice_doc("triangles", "every edge"),
            )
            .param(
                ParamSpec::choice("faces", &["open", "filled", "hidden"])
                    .doc("What the faces between the lines show")
                    .choice_doc("open", "nothing: the lines behind show through")
                    .choice_doc("filled", "the fill colour, hiding what lies behind")
                    .choice_doc("hidden", "the lines as filled faces would leave them, but the faces are see-through"),
            )
            .param(
                ParamSpec::color("fill", [0.0, 0.0, 0.0, 1.0])
                    .doc("The faces' colour where `faces` is filled: linear RGBA, straight alpha"),
            )
            .param(blend().applies_when("faces", &["open", "filled"]))
            .param(
                ParamSpec::bool("shadows", true)
                    .doc("Lines and filled faces cast shadows from the lights that cast them; off: none"),
            )
            .input("texture", DataKind::Tex)
            .output("out", DataKind::Mat),
        || Box::new(MatNode::wire()) as Box<dyn Operator>,
    ))?;
    types.register(FnNodeType::new(
        NodeDesc::new(
            "mat.occluder",
            "Hides geometry behind an object that can cast shadows. Show the background or black in the object's place to keep projected content off a real object.",
        )
        .param(
            ParamSpec::choice("shows", &["background", "black"])
                .doc("What shows where it stands")
                .choice_doc("background", "the render's background, as if nothing were there")
                .choice_doc(
                    "black",
                    "opaque black, with its distance in the render's data output: it also hides a picture laid under the render, such as a sky, and fades with distance like any surface",
                ),
        )
        .param(
            ParamSpec::float("opacity", 1.0)
                .clamp(0.0, 1.0)
                .doc("How much of the black shows where `shows` is black: 1 opaque; towards 0 a picture laid under the render shows through, and the occluder still hides what is behind it. The `opacity` of a point or a copy does nothing to an occluder"),
        )
        .output("out", DataKind::Mat),
        || Box::new(MatNode::new(Shading::Occluder)) as Box<dyn Operator>,
    ))?;
    types.register(FnNodeType::new(
        NodeDesc::new("mat.null", "Passes a material through unchanged. Connect other nodes here so you can replace the material with one wire.")
            .input("in", DataKind::Mat)
            .output("out", DataKind::Mat),
        || Box::new(crate::Null) as Box<dyn Operator>,
    ))?;
    shader::register(types)
}

/// Input of the height map.
const HEIGHT_MAP: usize = 1;

const HEIGHT_MAP_DOC: &str = "A picture that gives the surface a relief, still or moving: white stands out by `height`, black stays. The surface really moves, and outlines, shadows and the `data` output follow; `relief` can keep it in place. The model needs texture coordinates, but not many triangles";

/// Inputs of the other maps; the last two on `mat.pbr` only.
const NORMAL_MAP: usize = 2;
const OCCLUSION_MAP: usize = 3;
const EMIT_MAP: usize = 4;
const ROUGHNESS_MAP: usize = 5;
const METALLIC_MAP: usize = 6;

const NORMAL_MAP_DOC: &str = "A normal map: fine bumps and grooves for the light, as texture sites and bakers make them. Outlines and shadows stay. With a height map its detail lies on the relief. The model needs texture coordinates";
const OCCLUSION_MAP_DOC: &str = "How much light from all around reaches each place: black in joints and corners, white in the open. It dims light.ambient and light.environment only. The red channel counts, so a grey picture and a packed glTF one both work";
const EMIT_MAP_DOC: &str =
    "The light the surface gives off, in the picture's colours, in place of `emit`. Black gives off none";

fn blend() -> ParamSpec {
    ParamSpec::choice("blend", &crate::pts::to_geo::BLENDS)
        .doc("How the surface meets what lies behind it")
        .choice_doc("over", "it covers it: opaque where the colour is, see-through where its alpha says")
        .choice_doc("add", "its colour is added to it, so the picture grows brighter where surfaces overlap: holograms, light beams, glowing glass. A closed model shows its far side too. Drawn after everything else, hidden by what stands in front, casting no shadow and left out of the `data` output. It covers nothing: the render stays see-through there, and tex.composite over a picture adds its light to it")
}

fn height() -> ParamSpec {
    ParamSpec::float("height", 0.1)
        .clamp(-f64::from(MAX_HEIGHT), f64::from(MAX_HEIGHT))
        .range(-1.0, 1.0)
        .unit(Unit::Metres)
        .applies_when_wired("height_map")
        .doc("How far white in the height map stands out, measured at the model's own size: scaling the model scales it too. Below 0 white goes in; 0 is flat")
}

fn height_base() -> ParamSpec {
    ParamSpec::float("height_base", 0.0)
        .clamp(0.0, 1.0)
        .more()
        .applies_when_wired("height_map")
        .doc("The brightness that stays on the surface: darker goes in, brighter stands out. 0.5 moves it as far in as out")
}

/// Choices of `relief`.
const RELIEFS: [&str; 2] = ["moved", "shading"];

fn relief() -> ParamSpec {
    ParamSpec::choice("relief", &RELIEFS)
        .more()
        .applies_when_wired("height_map")
        .doc("What the height map changes")
        .choice_doc(
            "moved",
            "the surface itself. A model whose vertices are new in every frame, as an animated file's are, is only shaded",
        )
        .choice_doc(
            "shading",
            "only light and shade: outlines and shadows stay the model's. For projection onto a real object, where a moved surface would shift the picture on it",
        )
}

fn normal_strength() -> ParamSpec {
    ParamSpec::float("normal_strength", 1.0)
        .clamp(-f64::from(MAX_NORMAL_STRENGTH), f64::from(MAX_NORMAL_STRENGTH))
        .range(0.0, 2.0)
        .more()
        .applies_when_wired("normal_map")
        .doc("How steep the normal map's bumps look: 1 as in the picture, 0 flat, 2 twice as steep. Below 0 bumps become dents")
}

/// Choices of `normal_y`.
const NORMAL_YS: [&str; 2] = ["up", "down"];

fn normal_y() -> ParamSpec {
    ParamSpec::choice("normal_y", &NORMAL_YS)
        .more()
        .applies_when_wired("normal_map")
        .doc("Which way green points in the normal map. Switch it where bumps look lit from below")
        .choice_doc("up", "as in glTF, OpenGL and Blender")
        .choice_doc("down", "as in maps made for DirectX or Unreal")
}

fn emit() -> ParamSpec {
    ParamSpec::color("emit", [0.0, 0.0, 0.0, 1.0])
        .more()
        .doc("Light the surface gives off by itself; alpha is unused. The `glow` of a point or a copy multiplies it. Does nothing while `emit_map` is wired")
}

const COLUMNS_DOC: &str = "Above 1 the picture is a sheet of this many tiles side by side, and each copy of the model shows one tile: the point's `tile` in geo.from_pts, else one after the other from the top left. The sheet may be a video. Every map on this material is cut the same way";
const ROWS_DOC: &str = "How many rows of tiles the sheet has";

/// The params that say a material's pictures are a sheet, which [`sheet`] reads.
fn sheet_side(name: &str, doc: &str) -> ParamSpec {
    ParamSpec::int(name, 1).clamp(1.0, f64::from(MAX_TILES)).range(1.0, 16.0).more().doc(doc)
}

fn sheet(cx: &CookContext<'_>) -> Result<[u32; 2], CookError> {
    let side = |name: &str| Ok::<_, CookError>(cx.int(name)?.clamp(1, i64::from(MAX_TILES)) as u32);
    Ok([side("sheet_columns")?, side("sheet_rows")?])
}

fn color() -> ParamSpec {
    ParamSpec::color("color", [1.0; 4])
        .doc("Linear RGBA, straight alpha; replaces the file's colour; times the texture input")
}

fn rgba(cx: &CookContext<'_>, name: &str) -> Result<[f32; 4], CookError> {
    match cx.param(name).and_then(|v| v.components()) {
        Some(&[r, g, b, a]) => Ok([r, g, b, a].map(|c| c as f32)),
        Some(&[r, g, b]) => Ok([r as f32, g as f32, b as f32, 1.0]),
        _ => Err(CookError::failed(format!("`{name}` must be a colour"))),
    }
}

struct MatNode {
    shading: Shading,
    /// `mat.wireframe`.
    wire: bool,
    /// The sphere the picture shows, uploaded once.
    sphere: Option<Arc<Model>>,
    /// Surroundings for a pbr material's picture, baked once: metal shows nothing but its
    /// reflections.
    studio: Option<Arc<EnvironmentMaps>>,
    renderer: Renderer,
    /// The last picture of the material and when it was made.
    picture: Option<(Tex, Instant)>,
    /// A new texture came since the picture was made.
    behind: bool,
    /// The picture was made before the sphere was split finely enough for the height map to move it.
    unmoved: bool,
}

/// The most triangles of the picture's sphere where a height map moves it: the picture is small.
const PICTURE_TRIANGLES: usize = 1 << 16;

/// How often at most a new texture alone makes the picture again.
const PICTURE_EVERY: Duration = Duration::from_millis(500);

impl MatNode {
    fn new(shading: Shading) -> Self {
        Self {
            shading,
            wire: false,
            sphere: None,
            studio: None,
            renderer: Renderer::new(),
            picture: None,
            behind: false,
            unmoved: false,
        }
    }

    fn wire() -> Self {
        Self { wire: true, ..Self::new(Shading::Constant) }
    }

    /// A grey studio: bright above, fading to the horizon, a dark floor.
    fn studio(&mut self, gpu: &Gpu) -> Result<Arc<EnvironmentMaps>, Error> {
        if let Some(s) = &self.studio {
            return Ok(s.clone());
        }
        let (w, h) = (64u32, 32u32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            // 1 straight up, 0 at the horizon.
            let up = 1.0 - (y as f32 + 0.5) / (h as f32 / 2.0);
            let v = if up > 0.0 { 0.25 + 0.75 * up.powf(0.7) } else { 0.04 };
            for _ in 0..w {
                rgba.extend([f16::from_f32(v), f16::from_f32(v), f16::from_f32(v), f16::ONE]);
            }
        }
        let picture = gpu.upload(&Decoded { width: w, height: h, rgba, source: String::new() }, "studio")?;
        let maps = Arc::new(EnvironmentMaps::bake(gpu, &picture, 128)?);
        self.studio = Some(maps.clone());
        Ok(maps)
    }

    fn sphere(&mut self, gpu: &Gpu) -> Result<Arc<Model>, Error> {
        if let Some(s) = &self.sphere {
            return Ok(s.clone());
        }
        // A wireframe's picture reads better with fewer, larger faces.
        let segments = if self.wire { 16 } else { 48 };
        let (model, _) = Model::upload(gpu, prim::sphere(0.5, segments)?, "material sphere")?;
        let model = Arc::new(model.with_relief_of(PICTURE_TRIANGLES));
        self.sphere = Some(model.clone());
        Ok(model)
    }
}

impl Operator for MatNode {
    fn gpu_bytes(&self) -> u64 {
        self.sphere.as_ref().map_or(0, |m| m.bytes())
            + self.studio.as_ref().map_or(0, |m| m.bytes())
            + self.renderer.bytes()
    }

    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let gpu = crate::gpu(cx)?;
        let mut material = Material { shading: self.shading, ..Material::constant() };
        if self.shading == Shading::Occluder {
            material.cover = match cx.text("shows")? {
                "background" => false,
                "black" => true,
                other => return Err(CookError::failed(format!("unknown shows `{other}`"))),
            };
            let opacity = cx.float("opacity")? as f32;
            material.opacity = if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 1.0 };
        } else {
            material.color = rgba(cx, "color")?;
        }
        if self.wire {
            let polygons = match cx.text("edges")? {
                "polygons" => true,
                "triangles" => false,
                other => return Err(CookError::failed(format!("unknown edges `{other}`"))),
            };
            let faces = match cx.text("faces")? {
                "open" => Faces::Open,
                "filled" => Faces::Filled,
                "hidden" => Faces::Hidden,
                other => return Err(CookError::failed(format!("unknown faces `{other}`"))),
            };
            let fill = rgba(cx, "fill")?;
            material.wire = Some(Wire { width: cx.float("line_width")? as f32, polygons, faces, fill });
            material.shadows = cx.bool("shadows")?;
        }
        if self.shading != Shading::Occluder {
            material.add = cx.text("blend")? == "add";
        }
        if self.shading == Shading::Phong {
            let [r, g, b, _] = rgba(cx, "specular")?;
            material.specular = [r, g, b];
            material.shininess = cx.float("shininess")? as f32;
            let [r, g, b, _] = rgba(cx, "emit")?;
            material.emit = [r, g, b];
        }
        if self.shading == Shading::Pbr {
            material.metallic = cx.float("metallic")? as f32;
            material.roughness = cx.float("roughness")? as f32;
            let [r, g, b, _] = rgba(cx, "emit")?;
            material.emit = [r, g, b];
        }
        texture(cx, &mut material)?;
        if !self.wire && self.shading != Shading::Occluder {
            material.sheet = sheet(cx)?;
            // Shading alone does nothing on a constant material.
            material.moved = self.shading == Shading::Constant
                || match cx.text("relief")? {
                    "moved" => true,
                    "shading" => false,
                    other => return Err(CookError::failed(format!("unknown relief `{other}`"))),
                };
            material.height_base = cx.float("height_base")? as f32;
            material.height = cx.float("height")? as f32;
            material.height_map = wired_picture(cx, HEIGHT_MAP, "height_map")?;
        }
        if matches!(self.shading, Shading::Phong | Shading::Pbr) {
            material.normal_down = match cx.text("normal_y")? {
                "up" => false,
                "down" => true,
                other => return Err(CookError::failed(format!("unknown normal_y `{other}`"))),
            };
            material.normal_strength = cx.float("normal_strength")? as f32;
            material.normal_map = wired_picture(cx, NORMAL_MAP, "normal_map")?;
            material.occlusion_map = wired_picture(cx, OCCLUSION_MAP, "occlusion_map")?;
            material.emit_map = wired_picture(cx, EMIT_MAP, "emit_map")?;
        }
        if self.shading == Shading::Pbr {
            material.roughness_map = wired_picture(cx, ROUGHNESS_MAP, "roughness_map")?;
            material.metallic_map = wired_picture(cx, METALLIC_MAP, "metallic_map")?;
        }
        self.publish(cx, gpu, Arc::new(material), false, false)
    }
}

/// Takes the picture on input 0 (`texture`) into `material`, as [`wired_picture`].
fn texture(cx: &CookContext<'_>, material: &mut Material) -> Result<(), CookError> {
    material.texture = wired_picture(cx, 0, "texture")?;
    Ok(())
}

/// The picture on `input`, called `name`. Pending while a wired picture is still on its way, so
/// geometry never shows plain white, or flat, for the frames a shader takes to compile. `None`
/// with a warning where it failed.
fn wired_picture(cx: &CookContext<'_>, input: usize, name: &str) -> Result<Option<Tex>, CookError> {
    let picture = cx.input_as::<Tex>(input).cloned();
    if picture.is_none() && cx.def().inputs.get(input).is_some_and(Option::is_some) {
        if !cx.input_stuck(input) {
            cx.warn(format!("waiting for the picture on `{name}`: geometry with this material stays hidden until it arrives"));
            return Err(CookError::Pending);
        }
        cx.warn(format!("the picture on `{name}` failed upstream: this material draws without it"));
    }
    Ok(picture)
}

impl MatNode {
    /// `material` as the node's output, with a picture of it. `redo` makes the picture again at
    /// once, as a change of a param does; `moving` counts as a new input, for a material that
    /// changes with the clock.
    fn publish(
        &mut self,
        cx: &CookContext<'_>,
        gpu: &Gpu,
        material: Arc<Material>,
        redo: bool,
        moving: bool,
    ) -> Result<Cooked, CookError> {
        // The picture is made again at once for a change of a param, and at most every
        // PICTURE_EVERY for a new texture alone: an animated texture input made a sphere
        // render on every frame that nobody looked at. A change left out is caught up later.
        let arrived = self.unmoved && self.renderer.relief_arrived();
        let settings = redo || arrived || cx.params_changed() || cx.first_cook() || self.picture.is_none();
        let fresh = cx.inputs_changed() || moving;
        let due = self.picture.as_ref().is_none_or(|(_, at)| at.elapsed() >= PICTURE_EVERY);
        if settings || ((fresh || self.behind) && due) {
            self.picture = match self.picture(gpu, &material) {
                Ok(t) => Some((t, Instant::now())),
                Err(e) => {
                    log::warn!("material preview: {e}");
                    None
                }
            };
            self.behind = false;
            self.unmoved = self.renderer.waits();
            if self.unmoved {
                let waker = cx.waker();
                self.renderer.on_relief(Arc::new(move || waker.wake()));
            }
        } else if fresh || self.behind {
            self.behind = true;
            cx.waker().wake();
            if !fresh {
                return Ok(Cooked::Unchanged);
            }
        }
        let preview = self.picture.as_ref().map(|(t, _)| t.clone());
        Ok(Cooked::Outputs(vec![Data::new(DataKind::Mat, Mat { material, preview })]))
    }

    /// The material on the preview sphere.
    fn picture(&mut self, gpu: &Gpu, material: &Arc<Material>) -> Result<Tex, Error> {
        // An occluder's picture would be empty: a dark matte sphere, a hole, stands in for it.
        let shown = if self.shading == Shading::Occluder {
            Arc::new(Material {
                shading: Shading::Phong,
                color: [0.06, 0.06, 0.06, 1.0],
                specular: [0.0; 3],
                ..Material::constant()
            })
        } else {
            material.clone()
        };
        let mut geo = Geo::single(self.sphere(gpu)?);
        for item in &mut geo.items {
            item.material = Some(shown.clone());
        }
        let mut extra = Vec::new();
        if self.shading == Shading::Pbr {
            match self.studio(gpu) {
                Ok(maps) => {
                    let mut light = Light::ambient([0.35; 3]);
                    light.kind = LightKind::Environment;
                    light.environment = Some(Environment { maps, turn: 0.0 });
                    extra.push(light);
                }
                Err(e) => log::warn!("material preview: {e}"),
            }
        }
        crate::geo::preview_lit(gpu, &mut self.renderer, &geo, crate::geo::Preview::Material, &extra)
    }
}
