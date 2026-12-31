//! `geo` nodes and `tex.render` on WARP: golden pictures of a three-part scene, the data pass,
//! a calibrated camera rendering where `calib` projects, mesh files written from code; materials
//! and lights by golden picture and by the numbers.

use std::path::Path;
use std::time::{Duration, Instant};

use penumbra_calib::{Camera, Intrinsics, Pose};
use penumbra_core::{Table, Value};
use penumbra_gpu::{Geo, Pixels, Tex};
use penumbra_graph::Port;
use penumbra_mesh::{prim, write};

use super::{Rig, connect, create, golden, gpu, scratch, set};

/// Writes larger pictures to `PENUMBRA_LOOK` (a directory), for looking at by eye; then
/// renders at `back` again.
fn look(rig: &mut Rig, path: &str, name: &str, back: (i64, i64)) {
    let Some(dir) = std::env::var_os("PENUMBRA_LOOK") else { return };
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir).unwrap();
    rig.edit(&[
        set(&format!("{path}.width"), Value::Int(960)),
        set(&format!("{path}.height"), Value::Int(540)),
    ]);
    let v = rig.version(path);
    let tex = rig.cook_until_new(path, v);
    std::fs::write(dir.join(format!("{name}.png")), rig.gpu.read(&tex).unwrap().to_png().unwrap()).unwrap();
    rig.edit(&[
        set(&format!("{path}.width"), Value::Int(back.0)),
        set(&format!("{path}.height"), Value::Int(back.1)),
    ]);
    let v = rig.version(path);
    rig.cook_until_new(path, v);
}

/// A box, a sphere to its right and a wall behind them.
fn scene() -> Vec<penumbra_graph::Op> {
    vec![
        create("/box", "geo.primitive", &[("size", Value::Vec3([1.0, 1.0, 1.0]))]),
        create("/ball", "geo.primitive", &[("shape", "sphere".into()), ("size", Value::Vec3([1.0; 3]))]),
        create("/ball_at", "geo.transform", &[("translate", Value::Vec3([1.3, -0.3, 0.0]))]),
        create(
            "/wall",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([5.0, 1.0, 3.0]))],
        ),
        create("/wall_at", "geo.transform", &[("translate", Value::Vec3([0.4, 1.0, 0.5]))]),
        create("/scene", "geo.merge", &[]),
        connect("/ball", "/ball_at", 0),
        connect("/wall", "/wall_at", 0),
        connect("/box", "/scene", 0),
        connect("/ball_at", "/scene", 1),
        connect("/wall_at", "/scene", 2),
    ]
}

/// A rig on `ops` with a camera for every render: each `tex.render` created there without a
/// camera wired in gets a `view.camera` named `<render>_camera`, wired into `camera`, carrying
/// the camera params given to the render (`position`, `fov`, ...).
pub(super) fn rig(gpu: penumbra_gpu::Gpu, dir: Option<&Path>, ops: &[penumbra_graph::Op]) -> Rig {
    Rig::new(gpu, dir, &with_cameras(ops))
}

fn with_cameras(ops: &[penumbra_graph::Op]) -> Vec<penumbra_graph::Op> {
    use penumbra_graph::Op;
    let wired: Vec<String> = ops
        .iter()
        .filter_map(|o| match o {
            Op::Connect { to, input: 3, .. } => Some(to.to_string()),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for op in ops {
        match op {
            Op::Create { path, kind, params } if kind == "tex.render" => {
                let (camera, own): (std::collections::BTreeMap<_, _>, std::collections::BTreeMap<_, _>) =
                    params
                        .clone()
                        .into_iter()
                        .partition(|(k, _)| crate::view::CAMERA_PARAMS.contains(&k.as_str()));
                out.push(Op::Create { path: path.clone(), kind: kind.clone(), params: own });
                let render = path.to_string();
                if !wired.contains(&render) {
                    let cam = format!("{render}_camera");
                    out.push(Op::Create {
                        path: cam.parse().unwrap(),
                        kind: "view.camera".into(),
                        params: camera,
                    });
                    out.push(connect(&cam, &render, 3));
                }
            }
            other => out.push(other.clone()),
        }
    }
    out
}

pub(super) fn render(path: &str, params: &[(&str, Value)]) -> penumbra_graph::Op {
    let mut p: Vec<(&str, Value)> = super::size().to_vec();
    p.extend(params.iter().cloned());
    create(path, "tex.render", &p)
}

fn data(rig: &Rig, path: &str) -> Pixels {
    let tex =
        rig.cooker.output(Port { node: rig.id(path), output: 1 }).unwrap().get::<Tex>().unwrap().clone();
    rig.gpu.read(&tex).unwrap()
}

fn at(px: &Pixels, x: u32, y: u32) -> [f32; 4] {
    px.data[(y * px.width + x) as usize]
}

#[test]
fn a_scene_of_parts_renders_with_depth_and_a_data_pass() {
    let Some(gpu) = gpu() else { return };
    let mut ops = scene();
    ops.push(render("/parts", &[("surface", "parts".into())]));
    ops.push(connect("/scene", "/parts", 0));
    ops.push(create(
        "/noise",
        "tex.noise",
        &[("color", Value::Bool(true)), ("frequency", Value::Float(3.0))],
    ));
    ops.push(render("/textured", &[]));
    ops.push(connect("/scene", "/textured", 0));
    ops.push(connect("/noise", "/textured", 1));
    // The scene in phong, warm from the upper left, a cool spot from the right, a little
    // ambient.
    ops.extend([
        create("/phong", "mat.phong", &[("color", Value::Vec4([0.9, 0.85, 0.8, 1.0]))]),
        create("/shiny", "geo.assign_material", &[]),
        connect("/scene", "/shiny", 0),
        connect("/phong", "/shiny", 1),
        create(
            "/sun",
            "light.directional",
            &[("position", Value::Vec3([-3.0, -3.0, 4.0])), ("color", Value::Vec4([1.0, 0.9, 0.75, 1.0]))],
        ),
        create(
            "/spot",
            "light.spot",
            &[
                ("position", Value::Vec3([3.0, -2.0, 1.5])),
                ("target", Value::Vec3([0.5, 1.0, 0.5])),
                ("angle", Value::Float(30.0)),
                ("color", Value::Vec4([0.3, 0.5, 1.0, 1.0])),
                ("intensity", Value::Float(1.5)),
            ],
        ),
        create("/fill", "light.ambient", &[("intensity", Value::Float(0.15))]),
        create("/lights", "light.merge", &[]),
        connect("/sun", "/lights", 0),
        connect("/spot", "/lights", 1),
        connect("/fill", "/lights", 2),
    ]);
    ops.push(render("/lit", &[]));
    ops.push(connect("/shiny", "/lit", 0));
    ops.push(connect("/lights", "/lit", 2));
    let mut rig = rig(gpu, None, &ops);
    for name in ["parts", "textured", "lit"] {
        let px = rig.pixels(&format!("/{name}"));
        // Anisotropic filtering is driver-defined; lavapipe and WARP have separate references.
        let reference = if name == "textured" && cfg!(target_os = "linux") {
            "render_textured_lavapipe".to_string()
        } else {
            format!("render_{name}")
        };
        golden(&reference, &px);
        look(&mut rig, &format!("/{name}"), &format!("render_{name}"), (super::W, super::H));
    }
    // The merge numbers the parts on: box 0, sphere 1, wall 2.
    let scene =
        rig.cooker.output(Port { node: rig.id("/scene"), output: 0 }).unwrap().get::<Geo>().unwrap().clone();
    assert_eq!(scene.part_names(), ["box", "sphere", "plane"]);
    // The picture is made by whoever shows it (the cook thread, node.snapshot), not on every cook.
    assert!(scene.preview.is_none());
    let mut renderer = penumbra_gpu::render::Renderer::new();
    let picture =
        crate::geo::preview(&rig.gpu, &mut renderer, &scene, crate::geo::Preview::Geometry).unwrap();
    assert_eq!(picture.size(), crate::geo::PREVIEW);
    // The data pass: the box (part id 0, stored as 1) in front of the wall, nothing in the top
    // corner? The wall covers it; the bottom left corner sees nothing.
    rig.cook("/parts");
    let d = data(&rig, "/parts");
    let ids: std::collections::BTreeSet<u32> = d.data.iter().map(|p| p[2].round() as u32).collect();
    assert_eq!(ids, [0, 1, 2, 3].into());
    // Depth grows from the box to the wall behind it.
    let box_depth = d.data.iter().filter(|p| p[2].round() as u32 == 1).map(|p| p[3]).fold(f32::MAX, f32::min);
    let wall_depth = d.data.iter().filter(|p| p[2].round() as u32 == 3).map(|p| p[3]).fold(0.0, f32::max);
    assert!(box_depth > 3.0 && box_depth < wall_depth, "{box_depth} {wall_depth}");
    // Where nothing is drawn, everything is 0.
    assert!(d.data.iter().filter(|p| p[2] == 0.0).all(|p| *p == [0.0; 4]));
}

#[test]
fn a_calibrated_camera_renders_where_calib_projects() {
    let Some(gpu) = gpu() else { return };
    // A projector with lens shift (principal point near the bottom), 4 m in front of a box.
    let mut intrinsics = Intrinsics::from_throw_ratio([1920, 1080], 1.2);
    intrinsics.principal = [960.0, 1000.0];
    let pose = Pose::look_at([0.8, -4.0, 1.2], [0.0, 0.0, 0.6], [0.0, 0.0, 1.0]).unwrap();
    let camera = Camera { intrinsics, pose };
    let json = serde_json::to_string(&camera).unwrap();
    let mut ops = scene();
    // Rendered at a quarter of the calibration's size: the camera is scaled to it.
    ops.push(create(
        "/projector",
        "tex.render",
        &[
            ("width", Value::Int(480)),
            ("height", Value::Int(270)),
            ("calibration", json.as_str().into()),
            ("surface", "parts".into()),
        ],
    ));
    ops.push(connect("/scene", "/projector", 0));
    let mut rig = rig(gpu, None, &ops);
    rig.pixels("/projector");
    look(&mut rig, "/projector", "render_projector", (480, 270));
    let d = data(&rig, "/projector");
    // Points on the box's top face and on the wall land where calib projects them, with the
    // depth calib computes. (The lens shift puts the picture above the axis, so the box's front
    // is below it.)
    let mut checked = 0;
    for (point, part) in [
        ([0.1, -0.2, 0.5], 1.0),
        ([-0.2, 0.2, 0.5], 1.0),
        ([-1.0, 1.0, 1.5], 3.0),
        ([1.5, 1.0, 1.0], 3.0),
        ([0.4, 1.0, 1.9], 3.0),
    ] {
        let [u, v] = camera.project(point).unwrap();
        assert!((0.0..1920.0).contains(&u) && (0.0..1080.0).contains(&v), "{point:?} at {u}, {v}");
        let (x, y) = ((u / 4.0) as u32, (v / 4.0) as u32);
        let p = at(&d, x, y);
        assert_eq!(p[2], part, "{point:?} at {x}, {y}: {p:?}");
        let depth = camera.depth(point) as f32;
        assert!((p[3] - depth).abs() < 0.02 * depth, "{point:?}: depth {} vs {depth}", p[3]);
        checked += 1;
    }
    assert_eq!(checked, 5);
    // A camera that is not one: an error naming the param.
    rig.edit(&[set("/projector_camera.calibration", "{\"nope\": 1}".into())]);
    rig.cook("/projector");
    let s = rig.cooker.status(rig.id("/projector_camera")).unwrap();
    assert!(s.error.as_deref().is_some_and(|e| e.contains("`calibration`")), "{s:?}");
}

#[test]
fn a_render_sees_through_its_camera_node_and_needs_one() {
    let Some(gpu) = gpu() else { return };
    let look_from = [
        ("position", Value::Vec3([1.5, -4.0, 2.0])),
        ("target", Value::Vec3([0.3, 0.0, 0.4])),
        ("fov", Value::Float(50.0)),
        ("roll", Value::Float(30.0)),
    ];
    let mut ops = scene();
    // Two renders, each with a camera node seeing alike.
    ops.push(render("/a", &[&look_from[..], &[("surface", "parts".into())]].concat()));
    ops.push(render("/wired", &[("surface", "parts".into())]));
    ops.push(create("/cam", "view.camera", &look_from));
    ops.push(connect("/scene", "/a", 0));
    ops.push(connect("/scene", "/wired", 0));
    ops.push(connect("/cam", "/wired", 3));
    let mut rig = rig(gpu, None, &ops);
    rig.pixels("/a");
    rig.pixels("/wired");
    let (a, wired) = (data(&rig, "/a"), data(&rig, "/wired"));
    assert!(a.data.iter().any(|p| p[2] == 3.0), "the wall is in the picture");
    assert!(a.data == wired.data, "the same camera params see alike");
    // The roll is in the picture.
    rig.edit(&[set("/a_camera.roll", Value::Float(0.0))]);
    let v = rig.version("/a");
    rig.cook_until_new("/a", v);
    assert!(data(&rig, "/a").data != wired.data);
    // Moving the camera node moves the wired render.
    let v = rig.version("/wired");
    rig.edit(&[set("/cam.position", Value::Vec3([-1.5, -4.0, 2.0]))]);
    rig.cook_until_new("/wired", v);
    assert!(data(&rig, "/wired").data != wired.data);
    // A calibrated camera on the camera node, as calib projects it.
    let mut intrinsics = Intrinsics::from_throw_ratio([1920, 1080], 1.2);
    intrinsics.principal = [960.0, 1000.0];
    let pose = Pose::look_at([0.8, -4.0, 1.2], [0.0, 0.0, 0.6], [0.0, 0.0, 1.0]).unwrap();
    let camera = Camera { intrinsics, pose };
    let json = serde_json::to_string(&camera).unwrap();
    let v = rig.version("/wired");
    rig.edit(&[set("/cam.calibration", json.as_str().into())]);
    let tex = rig.cook_until_new("/wired", v);
    let d = data(&rig, "/wired");
    let point = [0.1, -0.2, 0.5];
    let [u, vv] = camera.project(point).unwrap();
    let (x, y) = (u * f64::from(tex.width()) / 1920.0, vv * f64::from(tex.height()) / 1080.0);
    let p = at(&d, x as u32, y as u32);
    assert_eq!(p[2], 1.0, "the box's top at {u}, {vv}: {p:?}");
    // The calibration wins over an orthographic projection.
    let v = rig.version("/wired");
    rig.edit(&[set("/cam.projection", "orthographic".into())]);
    rig.cook_until_new("/wired", v);
    assert!(data(&rig, "/wired").data == d.data, "a calibration stays perspective");
    // A camera node that fails leaves the render with an error.
    rig.edit(&[set("/cam.calibration", "{\"nope\": 1}".into())]);
    rig.cook("/wired");
    let s = rig.cooker.status(rig.id("/cam")).unwrap();
    assert!(s.error.as_deref().is_some_and(|e| e.contains("`calibration`")), "{s:?}");
    // Without a camera the render says so and draws nothing.
    rig.edit(&[penumbra_graph::Op::Disconnect { to: "/wired".parse().unwrap(), input: 3 }]);
    rig.cook("/wired");
    let s = rig.cooker.status(rig.id("/wired")).unwrap();
    assert!(s.error.as_deref().is_some_and(|e| e.contains("view.camera")), "{s:?}");
    rig.edit(&[create("/bare", "tex.render", &[])]);
    rig.cook("/bare");
    let s = rig.cooker.status(rig.id("/bare")).unwrap();
    assert!(s.error.as_deref().is_some_and(|e| e.contains("geo input") && e.contains("camera")), "{s:?}");
}

/// An orthographic camera keeps sizes at any depth: two equal boxes, one far behind the other,
/// stand equally high in its picture (and not in a perspective one); a parallel projector
/// lights them alike.
#[test]
fn an_orthographic_camera_keeps_sizes_at_any_depth() {
    let Some(gpu) = gpu() else { return };
    let ops = vec![
        create("/near_box", "geo.primitive", &[("size", Value::Vec3([0.5, 0.5, 0.5]))]),
        create("/far_box", "geo.primitive", &[("size", Value::Vec3([0.5, 0.5, 0.5]))]),
        create("/near_at", "geo.transform", &[("translate", Value::Vec3([-0.6, 0.0, 0.0]))]),
        create("/far_at", "geo.transform", &[("translate", Value::Vec3([0.6, 6.0, 0.0]))]),
        connect("/near_box", "/near_at", 0),
        connect("/far_box", "/far_at", 0),
        create("/boxes", "geo.merge", &[]),
        connect("/near_at", "/boxes", 0),
        connect("/far_at", "/boxes", 1),
        render(
            "/ortho",
            &[
                ("surface", "parts".into()),
                ("antialias", Value::Bool(false)),
                ("position", Value::Vec3([0.0, -4.0, 0.0])),
                ("target", Value::Vec3([0.0, 0.0, 0.0])),
                ("projection", "orthographic".into()),
                ("size", Value::Float(2.0)),
            ],
        ),
        connect("/boxes", "/ortho", 0),
        render(
            "/persp",
            &[
                ("surface", "parts".into()),
                ("antialias", Value::Bool(false)),
                ("position", Value::Vec3([0.0, -4.0, 0.0])),
                ("target", Value::Vec3([0.0, 0.0, 0.0])),
            ],
        ),
        connect("/boxes", "/persp", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    rig.pixels("/ortho");
    rig.pixels("/persp");
    // Rows covered per box (part 1 left, part 2 right), and how many pixels.
    let heights = |px: &Pixels| -> [(u32, u32); 2] {
        [1.0, 2.0].map(|part| {
            let rows = (0..px.height).filter(|y| (0..px.width).any(|x| at(px, x, *y)[2] == part)).count();
            let count = px.data.iter().filter(|p| p[2] == part).count();
            (rows as u32, count as u32)
        })
    };
    let ortho = data(&rig, "/ortho");
    let [(near_rows, near_px), (far_rows, far_px)] = heights(&ortho);
    // 0.5 of 2 m high: a quarter of the picture.
    let expected = super::H as f64 / 4.0;
    assert!((f64::from(near_rows) - expected).abs() <= 1.5, "{near_rows} rows, expected {expected}");
    assert!(
        near_rows.abs_diff(far_rows) <= 1 && near_px.abs_diff(far_px) <= near_px / 20,
        "{near_rows} {far_rows}"
    );
    // The depth pass still measures the distance along the view: the far box's front face.
    let depth = ortho.data.iter().filter(|p| p[2] == 2.0).map(|p| p[3]).fold(0.0f32, f32::max);
    assert!((depth - 9.75).abs() < 0.05, "far box's front at {depth}");
    let persp = data(&rig, "/persp");
    let [(near_rows, _), (far_rows, _)] = heights(&persp);
    assert!(far_rows * 2 < near_rows, "perspective: the far box is smaller ({near_rows} vs {far_rows})");
    look(&mut rig, "/ortho", "render_ortho", (super::W, super::H));
}

#[test]
fn mesh_files_load_with_their_parts_and_reload() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-files");
    let mut red = prim::cuboid([1.0, 1.0, 1.0]).unwrap();
    red.materials = vec![penumbra_mesh::Material::plain("red", [0.8, 0.05, 0.05, 1.0])].into();
    red.parts = vec!["body".into()].into();
    let mut head = prim::moved(prim::sphere(0.45, 24).unwrap(), [0.0, 0.0, 0.95]);
    head.parts = vec!["head".into()].into();
    let model = write::combine(&[red, head]);
    std::fs::write(dir.join("figure.obj"), write::to_obj(&model, None)).unwrap();
    std::fs::write(dir.join("figure.stl"), write::to_stl(&model)).unwrap();
    std::fs::write(dir.join("figure.glb"), write::to_glb(&model)).unwrap();
    std::fs::write(dir.join("broken.glb"), &write::to_glb(&model)[..200]).unwrap();
    let ops = vec![
        create("/obj", "geo.file", &[("file", "figure.obj".into())]),
        create("/stl", "geo.file", &[("file", "figure.stl".into())]),
        create("/glb", "geo.file", &[("file", "figure.glb".into())]),
        create("/broken", "geo.file", &[("file", "broken.glb".into())]),
        render("/view", &[("surface", "material".into())]),
        connect("/glb", "/view", 0),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    let geo = |rig: &mut Rig, path: &str| -> (Geo, Table) {
        let id = rig.id(path);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            rig.cooker.cook(&rig.net, rig.clock.now(), &[id], &[]);
            if let (Some(g), Some(t)) = (
                rig.cooker.output(Port { node: id, output: 0 }).and_then(|d| d.get::<Geo>().cloned()),
                rig.cooker.output(Port { node: id, output: 1 }).and_then(|d| d.get::<Table>().cloned()),
            ) {
                return (g, t);
            }
            assert!(std::time::Instant::now() < deadline, "{path}: {:?}", rig.cooker.status(id));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    for path in ["/obj", "/glb"] {
        let (g, t) = geo(&mut rig, path);
        assert_eq!(g.part_names(), ["body", "head"], "{path}");
        assert_eq!(g.triangle_count(), model.triangle_count());
        assert_eq!(t.rows()[0][..3], ["id", "name", "triangles"]);
        assert_eq!(t.rows()[1][..3], ["0", "body", "12"]);
        let s = rig.cooker.status(rig.id(path)).unwrap();
        assert_eq!((s.error, s.warning), (None, None), "{path}");
    }
    let (g, _) = geo(&mut rig, "/stl");
    assert_eq!(g.part_names(), ["figure"]);
    let px = rig.pixels("/view");
    golden("render_glb_material", &px);
    look(&mut rig, "/view", "render_glb_material", (super::W, super::H));
    if let Some(dir) = std::env::var_os("PENUMBRA_LOOK") {
        let g = geo(&mut rig, "/glb").0;
        let mut renderer = penumbra_gpu::render::Renderer::new();
        let prev = crate::geo::preview(&rig.gpu, &mut renderer, &g, crate::geo::Preview::Geometry).unwrap();
        std::fs::write(
            Path::new(&dir).join("geo_preview.png"),
            rig.gpu.read(&prev).unwrap().to_png().unwrap(),
        )
        .unwrap();
    }
    // A broken file is an error, not a crash, and names the file.
    let id = rig.id("/broken");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let error = loop {
        rig.cooker.cook(&rig.net, rig.clock.now(), &[id], &[]);
        if let Some(e) = rig.cooker.status(id).unwrap().error {
            break e;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(error.contains("broken.glb"), "{error}");
    // Rewriting the file reloads it: now only the head.
    let mut only_head = prim::sphere(0.5, 12).unwrap();
    only_head.parts = vec!["head".into()].into();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.join("figure.obj"), write::to_obj(&only_head, None)).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let (g, _) = geo(&mut rig, "/obj");
        if g.part_names() == ["head"] {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no reload");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn fbx_files_load_with_their_transforms_baked_in_metres() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-fbx");
    let scene = fbx_reader::write::to_bytes(7400, &fbx_reader::write::example_scene(), true);
    std::fs::write(dir.join("towers.fbx"), scene).unwrap();
    let ops = vec![
        create("/fbx", "geo.file", &[("file", "towers.fbx".into())]),
        render(
            "/view",
            &[
                ("surface", "material".into()),
                ("position", Value::Vec3([2.5, -3.5, 2.2])),
                ("target", Value::Vec3([0.0, 0.0, 0.9])),
            ],
        ),
        connect("/fbx", "/view", 0),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    let id = rig.id("/fbx");
    let deadline = Instant::now() + Duration::from_secs(20);
    let geo = loop {
        rig.cooker.cook(&rig.net, rig.clock.now(), &[id], &[]);
        if let Some(g) = rig.cooker.output(Port { node: id, output: 0 }).and_then(|d| d.get::<Geo>().cloned())
        {
            break g;
        }
        assert!(Instant::now() < deadline, "{:?}", rig.cooker.status(id));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(geo.part_names(), ["base", "top"]);
    assert_eq!(geo.triangle_count(), 24);
    let s = rig.cooker.status(id).unwrap();
    assert_eq!((s.error, s.warning), (None, None));
    // The red base fills the middle of the picture.
    let px = rig.pixels("/view");
    let [r, g, b, _] = at(&px, px.width / 2, px.height * 3 / 4);
    assert!(r > 0.1 && r > 3.0 * g && r > 3.0 * b, "{r} {g} {b}");
    look(&mut rig, "/view", "render_fbx", (super::W, super::H));
}

/// A wall 2 m square seen head on by two cameras sharing one texture, the near one twice as
/// close: what each asks of the texture, the most of both as its need, the overlay per pixel.
#[test]
fn render_nodes_ask_of_their_texture_what_their_cameras_see() {
    use crate::out::{BoardState, DisplayInfo, ProjectorState};
    use crate::res::{Scene, Verdict, analyze};
    use crate::tex::render::Renders;
    let Some(gpu) = gpu() else { return };
    // At this distance the wall fills half the height of a 40 degree view.
    let far = 2.0 / 20f64.to_radians().tan();
    let camera = |path: &str, y: f64| {
        create(
            path,
            "tex.render",
            &[
                ("width", Value::Int(192)),
                ("height", Value::Int(108)),
                ("position", Value::Vec3([0.0, -y, 0.0])),
                ("fov", Value::Float(40.0)),
            ],
        )
    };
    let dims = |w: i64, h: i64| [("width", Value::Int(w)), ("height", Value::Int(h))];
    let mut rig = rig(
        gpu,
        None,
        &[
            create(
                "/wall",
                "geo.primitive",
                &[("shape", "plane".into()), ("size", Value::Vec3([2.0, 1.0, 2.0]))],
            ),
            create("/tex", "tex.constant", &dims(32, 32)),
            camera("/far", far),
            camera("/near", far / 2.0),
            create("/p_far", "out.projector", &[]),
            create("/p_near", "out.projector", &[]),
            connect("/wall", "/far", 0),
            connect("/tex", "/far", 1),
            connect("/wall", "/near", 0),
            connect("/tex", "/near", 1),
            connect("/far", "/p_far", 0),
            // The near one through a mapper (one to one): the render draws the overlay, not it.
            create("/m", "tex.mapper", &dims(192, 108)),
            connect("/near", "/m", 0),
            connect("/m", "/p_near", 0),
        ],
    );
    let renders = Renders::new();
    rig.cooker.provide(renders.clone());
    let shown = ProjectorState { display: Some("d".into()), ..ProjectorState::default() };
    let board = BoardState {
        managed: true,
        displays: vec![DisplayInfo {
            id: "d".into(),
            monitor: "test".into(),
            size: [192, 108],
            ..DisplayInfo::default()
        }],
        projectors: [(rig.id("/p_far"), shown.clone()), (rig.id("/p_near"), shown)].into(),
        ..BoardState::default()
    };
    let analysis = |rig: &Rig| {
        analyze(&Scene {
            net: &rig.net,
            types: &rig.types,
            cooker: &rig.cooker,
            board: Some(&board),
            max_side: 16384,
        })
    };
    // Cooks until both fields are in (they come back without waiting, after a poll).
    let settle = |rig: &mut Rig| {
        let ids = [rig.id("/p_far"), rig.id("/p_near")];
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            rig.cooker.cook(&rig.net, rig.clock.now(), &ids, &[]);
            rig.clock.advance(1);
            rig.gpu.poll();
            renders.collect();
            let report = analysis(rig);
            if report.pending.is_empty() && !report.nodes.is_empty() {
                return report;
            }
            assert!(Instant::now() < deadline, "the fields did not arrive: {:?}", report.pending);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // Inactive: nothing measures, the texture has no need yet.
    rig.cooker.cook(&rig.net, rig.clock.now(), &[rig.id("/p_far"), rig.id("/p_near")], &[]);
    let before = analysis(&rig);
    let mut pending = before.pending.clone();
    pending.sort();
    assert_eq!(pending, ["/far", "/near"], "{before:?}");
    assert!(before.nodes.iter().all(|n| n.path != "/tex"), "{before:?}");

    renders.set_active(true);
    let report = settle(&mut rig);
    let close =
        |a: [f64; 2], b: [f64; 2]| (a[0] / b[0] - 1.0).abs() < 0.03 && (a[1] / b[1] - 1.0).abs() < 0.03;
    // The far camera sees the wall 54 pixels square, the near one 108.
    let (f, _) = renders.field(rig.id("/far")).unwrap();
    let (n, current) = renders.field(rig.id("/near")).unwrap();
    assert!(current && f.covered() > 2000, "{}", f.covered());
    let df = f.demand([192.0, 108.0]).unwrap();
    let dn = n.demand([192.0, 108.0]).unwrap();
    assert!(close(df, [54.0, 54.0]), "{df:?}");
    assert!(close(dn, [108.0, 108.0]), "{dn:?}");
    // Shown at half its size, a picture asks half.
    assert!(close(n.demand([96.0, 54.0]).unwrap(), [54.0, 54.0]));
    let node = |r: &crate::res::Report, p: &str| r.nodes.iter().find(|n| n.path == p).unwrap().clone();
    let t = node(&report, "/tex");
    assert!((107..=111).contains(&t.needed[0]) && (107..=111).contains(&t.needed[1]), "{t:?}");
    assert_eq!((t.verdict, t.suggested), (Verdict::Coarse, Some([128, 128])), "{t:?}");
    assert_eq!(node(&report, "/near").verdict, Verdict::Ok);

    // The overlay, per render node: both red on a texture far too coarse.
    let centre = |rig: &Rig, p: &str| {
        let px = rig.gpu.read(&rig.tex(p).unwrap()).unwrap();
        px.get(px.width / 2, px.height / 2).unwrap()
    };
    let is_red = |c: [f32; 4]| c[0] > 0.2 && c[0] > 4.0 * c[1].max(c[2]);
    let is_green = |c: [f32; 4]| c[1] > 0.2 && c[1] > 2.0 * c[0].max(c[2]);
    let is_blue = |c: [f32; 4]| c[2] > 0.2 && c[2] > 2.0 * c[0].max(c[1]);
    assert!(report.overlays.contains_key(&rig.id("/far")) && report.overlays.contains_key(&rig.id("/near")));
    assert!(!report.overlays.contains_key(&rig.id("/m")), "the render behind it draws");
    renders.set_overlays(report.overlays.clone());
    settle(&mut rig);
    assert!(is_red(centre(&rig, "/near")), "{:?}", centre(&rig, "/near"));
    assert!(is_red(centre(&rig, "/far")), "{:?}", centre(&rig, "/far"));
    // Grown to the suggestion: about right for the near camera, twice what the far one shows.
    rig.edit(&[set("/tex.width", Value::Int(128)), set("/tex.height", Value::Int(128))]);
    let after = settle(&mut rig);
    assert_eq!(node(&after, "/tex").verdict, Verdict::Ok);
    renders.set_overlays(after.overlays.clone());
    settle(&mut rig);
    assert!(is_green(centre(&rig, "/near")), "{:?}", centre(&rig, "/near"));
    assert!(is_blue(centre(&rig, "/far")), "{:?}", centre(&rig, "/far"));
    // Moving a camera makes its field outdated until it is measured again.
    rig.edit(&[set("/far_camera.position", Value::Vec3([0.5, -far, 0.0]))]);
    rig.cooker.cook(&rig.net, rig.clock.now(), &[rig.id("/p_far")], &[]);
    assert_eq!(renders.field(rig.id("/far")).map(|(_, c)| c), Some(false));
    settle(&mut rig);
    assert_eq!(renders.field(rig.id("/far")).map(|(_, c)| c), Some(true));
}

/// A wall 2 m square facing -y, seen head on from 4 m: the centre pixel's colour under each
/// material and light, against what the shading model says.
#[test]
fn materials_answer_lights_by_the_numbers() {
    let Some(gpu) = gpu() else { return };
    let wall = create(
        "/wall",
        "geo.primitive",
        &[("shape", "plane".into()), ("size", Value::Vec3([2.0, 1.0, 2.0]))],
    );
    let cam = |path: &str| {
        render(path, &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("fov", Value::Float(40.0))])
    };
    let dir =
        |path: &str, from: [f64; 3]| create(path, "light.directional", &[("position", Value::Vec3(from))]);
    let mut ops = vec![
        wall,
        create("/flat_mat", "mat.phong", &[("specular", Value::Vec4([0.0, 0.0, 0.0, 1.0]))]),
        create("/flat", "geo.assign_material", &[]),
        connect("/wall", "/flat", 0),
        connect("/flat_mat", "/flat", 1),
        create("/shiny_mat", "mat.phong", &[("specular", Value::Vec4([0.5, 0.5, 0.5, 1.0]))]),
        create("/shiny", "geo.assign_material", &[]),
        connect("/wall", "/shiny", 0),
        connect("/shiny_mat", "/shiny", 1),
        create(
            "/green",
            "tex.constant",
            &[
                ("width", Value::Int(4)),
                ("height", Value::Int(4)),
                ("color", Value::Vec4([0.0, 1.0, 0.0, 1.0])),
            ],
        ),
        create("/red_mat", "mat.constant", &[("color", Value::Vec4([1.0, 0.0, 0.0, 1.0]))]),
        create("/red", "geo.assign_material", &[]),
        connect("/wall", "/red", 0),
        connect("/red_mat", "/red", 1),
        create("/tex_mat", "mat.constant", &[]),
        connect("/green", "/tex_mat", 0),
        create("/textured", "geo.assign_material", &[]),
        connect("/wall", "/textured", 0),
        connect("/tex_mat", "/textured", 1),
        // Lights: head on, from 60 degrees, ambient, a point at 2 m fading, two halves merged.
        dir("/head_on", [0.0, -5.0, 0.0]),
        dir("/slanted", [0.0, -1.0, 3f64.sqrt()]),
        create("/ambient", "light.ambient", &[("intensity", Value::Float(0.2))]),
        create(
            "/point",
            "light.point",
            &[("position", Value::Vec3([0.0, -2.0, 0.0])), ("falloff", "inverse square".into())],
        ),
        create("/half_a", "light.ambient", &[("intensity", Value::Float(0.5))]),
        create("/half_b", "light.ambient", &[("intensity", Value::Float(0.5))]),
        create("/both", "light.merge", &[]),
        connect("/half_a", "/both", 0),
        connect("/half_b", "/both", 3),
        // A narrow spot: the centre lit, a corner of the wall outside its cone.
        create(
            "/spot",
            "light.spot",
            &[
                ("position", Value::Vec3([0.0, -3.0, 0.0])),
                ("angle", Value::Float(30.0)),
                ("softness", Value::Float(0.0)),
            ],
        ),
    ];
    // (render, geo, lights)
    let cases: [(&str, &str, Option<&str>); 11] = [
        ("/plain", "/wall", None),
        ("/plain_lit", "/wall", Some("/head_on")),
        ("/dark", "/flat", None),
        ("/head", "/flat", Some("/head_on")),
        ("/slant", "/flat", Some("/slanted")),
        ("/amb", "/flat", Some("/ambient")),
        ("/near", "/flat", Some("/point")),
        ("/merged", "/flat", Some("/both")),
        ("/highlight", "/shiny", Some("/head_on")),
        ("/cone", "/flat", Some("/spot")),
        ("/red_only", "/red", Some("/head_on")),
    ];
    for (path, geo, lights) in cases {
        ops.push(cam(path));
        ops.push(connect(geo, path, 0));
        if let Some(l) = lights {
            ops.push(connect(l, path, 2));
        }
    }
    ops.push(cam("/green_tex"));
    ops.push(connect("/textured", "/green_tex", 0));
    let mut rig = rig(gpu, None, &ops);
    let centre = |rig: &mut Rig, path: &str| {
        let px = rig.pixels(path);
        at(&px, px.width / 2, px.height / 2)
    };
    let near = |got: [f32; 4], want: [f32; 3], path: &str| {
        let ok = got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.02) && (got[3] - 1.0).abs() < 1e-3;
        assert!(ok, "{path}: {got:?}, want {want:?}");
    };
    // No material: the file's colour as it is, lights or not.
    near(centre(&mut rig, "/plain"), [1.0; 3], "/plain");
    near(centre(&mut rig, "/plain_lit"), [1.0; 3], "/plain_lit");
    // Phong: black without a light, then n.l of each light.
    near(centre(&mut rig, "/dark"), [0.0; 3], "/dark");
    near(centre(&mut rig, "/head"), [1.0; 3], "/head");
    near(centre(&mut rig, "/slant"), [0.5; 3], "/slant");
    near(centre(&mut rig, "/amb"), [0.2; 3], "/amb");
    near(centre(&mut rig, "/near"), [0.25; 3], "/near");
    near(centre(&mut rig, "/merged"), [1.0; 3], "/merged");
    // The highlight adds the specular colour where the light reflects into the camera.
    near(centre(&mut rig, "/highlight"), [1.5; 3], "/highlight");
    // A constant material's colour, unlit; its texture input replaces the file's.
    near(centre(&mut rig, "/red_only"), [1.0, 0.0, 0.0], "/red_only");
    near(centre(&mut rig, "/green_tex"), [0.0, 1.0, 0.0], "/green_tex");
    // The spot: 15 degrees half angle from 3 m reaches 0.8 m; the wall's corner (1.4 m off
    // the axis) is dark, the centre lit.
    let px = rig.pixels("/cone");
    near(at(&px, px.width / 2, px.height / 2), [1.0; 3], "/cone centre");
    let f = 0.5 * px.height as f64 / 20f64.to_radians().tan();
    let corner = |x: f64, z: f64| {
        let u = (0.5 * px.width as f64 + f * x / 4.0) as u32;
        let v = (0.5 * px.height as f64 - f * z / 4.0) as u32;
        at(&px, u, v)
    };
    near(corner(0.95, 0.95), [0.0; 3], "/cone corner");
    near(corner(0.5, 0.0), [1.0; 3], "/cone inside");
    // The materials' pictures, for looking at by eye.
    if let Some(dir) = std::env::var_os("PENUMBRA_LOOK") {
        for path in ["/shiny_mat", "/red_mat", "/tex_mat"] {
            rig.cook(path);
            let out = rig.cooker.output(Port { node: rig.id(path), output: 0 }).unwrap();
            let prev = out.get::<penumbra_gpu::Mat>().unwrap().preview.clone().unwrap();
            let name = format!("mat_{}.png", path.trim_start_matches('/'));
            std::fs::write(Path::new(&dir).join(name), rig.gpu.read(&prev).unwrap().to_png().unwrap())
                .unwrap();
        }
    }
    // More than the render draws: a warning, not an error.
    let mut many = vec![create("/all", "light.merge", &[])];
    for k in 0..4 {
        let m = format!("/m{k}");
        many.push(create(&m, "light.merge", &[]));
        for i in 0..4 {
            let a = format!("/a{k}{i}");
            many.push(create(&a, "light.ambient", &[("intensity", Value::Float(0.01))]));
            many.push(connect(&a, &m, i));
        }
        many.push(connect(&m, "/all", k));
    }
    many.push(create("/extra", "light.ambient", &[]));
    many.push(create("/over", "light.merge", &[]));
    many.push(connect("/all", "/over", 0));
    many.push(connect("/extra", "/over", 1));
    rig.edit(&many);
    rig.edit(&[connect("/over", "/amb", 2)]);
    let v = rig.version("/amb");
    rig.cook_until_new("/amb", v);
    let s = rig.cooker.status(rig.id("/amb")).unwrap();
    assert!(s.warning.as_deref().is_some_and(|w| w.contains("17 lights")), "{s:?}");
    // geo.assign_material without a material names what is missing.
    rig.edit(&[create("/bare", "geo.assign_material", &[]), connect("/wall", "/bare", 0)]);
    rig.cook("/bare");
    let s = rig.cooker.status(rig.id("/bare")).unwrap();
    assert!(s.error.as_deref().is_some_and(|e| e.contains("material")), "{s:?}");
}

/// A material replaces the file's colour; without one the file's shows.
#[test]
fn a_material_replaces_the_files_colour() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-material-over-file");
    let mut red = prim::cuboid([1.0, 1.0, 1.0]).unwrap();
    red.materials = vec![penumbra_mesh::Material::plain("red", [0.8, 0.05, 0.05, 1.0])].into();
    std::fs::write(dir.join("red.glb"), write::to_glb(&red)).unwrap();
    let cam = |path: &str| {
        render(path, &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("fov", Value::Float(40.0))])
    };
    let ops = vec![
        create("/file", "geo.file", &[("file", "red.glb".into())]),
        create("/blue_mat", "mat.constant", &[("color", Value::Vec4([0.0, 0.0, 1.0, 1.0]))]),
        create("/blue", "geo.assign_material", &[]),
        connect("/file", "/blue", 0),
        connect("/blue_mat", "/blue", 1),
        cam("/as_file"),
        connect("/file", "/as_file", 0),
        cam("/as_mat"),
        connect("/blue", "/as_mat", 0),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    let centre = |rig: &mut Rig, path: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let px = rig.pixels(path);
            let c = at(&px, px.width / 2, px.height / 2);
            if c[3] > 0.5 || std::time::Instant::now() > deadline {
                return c;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let near = |got: [f32; 4], want: [f32; 3], path: &str| {
        let ok = got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.02);
        assert!(ok, "{path}: {got:?}, want {want:?}");
    };
    near(centre(&mut rig, "/as_file"), [0.8, 0.05, 0.05], "/as_file");
    near(centre(&mut rig, "/as_mat"), [0.0, 0.0, 1.0], "/as_mat");
}

/// A projector light throws its texture where its camera looks; directional, spot and projector
/// lights cast shadows, and what is transparent, or its material says so, casts none.
#[test]
fn projectors_throw_their_picture_and_lights_cast_shadows() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-projector");
    super::write_png16(&dir.join("ramp.png"));
    let cam = |path: &str| {
        render(path, &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("fov", Value::Float(40.0))])
    };
    let white = |path: &str, geo: &str| {
        vec![
            create(&format!("{path}_mat"), "mat.phong", &[("specular", Value::Vec4([0.0, 0.0, 0.0, 1.0]))]),
            create(path, "geo.assign_material", &[]),
            connect(geo, path, 0),
            connect(&format!("{path}_mat"), path, 1),
        ]
    };
    let mut ops = vec![
        // A wall 4 m wide at y = 0, facing the camera at y = -4.
        create(
            "/wall",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([4.0, 1.0, 2.0]))],
        ),
        // A box 1 m in front of the wall, and a see-through square there.
        create("/box", "geo.primitive", &[("size", Value::Vec3([0.3; 3]))]),
        create("/box_at", "geo.transform", &[("translate", Value::Vec3([0.0, -1.0, 0.0]))]),
        connect("/box", "/box_at", 0),
        create(
            "/glass",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([0.3, 1.0, 0.3]))],
        ),
        create("/glass_mat", "mat.constant", &[("color", Value::Vec4([1.0, 1.0, 1.0, 0.2]))]),
        create("/glass_on", "geo.assign_material", &[]),
        connect("/glass", "/glass_on", 0),
        connect("/glass_mat", "/glass_on", 1),
        create("/glass_at", "geo.transform", &[("translate", Value::Vec3([0.0, -1.0, 0.0]))]),
        connect("/glass_on", "/glass_at", 0),
        // The camera of the projector: where the render camera is, narrower.
        create(
            "/beamer",
            "view.camera",
            &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("fov", Value::Float(20.0))],
        ),
        create("/ramp", "tex.image_file", &[("file", "ramp.png".into())]),
        create("/projector", "light.projector", &[("shadows", Value::Bool(false))]),
        connect("/beamer", "/projector", 0),
        connect("/ramp", "/projector", 1),
        // From the front left at 45 degrees: the box's shadow falls about 1 m to its right.
        create(
            "/sun",
            "light.directional",
            &[("position", Value::Vec3([-3.0, -3.0, 0.0])), ("shadows", Value::Bool(true))],
        ),
        create(
            "/spot",
            "light.spot",
            &[
                ("position", Value::Vec3([-3.0, -3.0, 0.0])),
                ("angle", Value::Float(90.0)),
                ("softness", Value::Float(0.0)),
                ("shadows", Value::Bool(true)),
            ],
        ),
        create("/side_cam", "view.camera", &[("position", Value::Vec3([-3.0, -3.0, 0.0]))]),
        create("/side", "light.projector", &[]),
        connect("/side_cam", "/side", 0),
        create("/sun_plain", "light.directional", &[("position", Value::Vec3([-3.0, -3.0, 0.0]))]),
        create("/with_box", "geo.merge", &[]),
        create("/with_glass", "geo.merge", &[]),
    ];
    ops.extend(white("/lit_wall", "/wall"));
    ops.extend(white("/lit_box", "/box_at"));
    ops.extend([
        connect("/lit_wall", "/with_box", 0),
        connect("/lit_box", "/with_box", 1),
        connect("/lit_wall", "/with_glass", 0),
        connect("/glass_at", "/with_glass", 1),
    ]);
    // The box as a wireframe with filled faces, casting shadows and not.
    for (name, shadows) in [("wire_casting", true), ("wire_casting_none", false)] {
        let (mat, on, merged) = (format!("/{name}_mat"), format!("/{name}_on"), format!("/{name}"));
        ops.extend([
            create(&mat, "mat.wireframe", &[("faces", "filled".into()), ("shadows", Value::Bool(shadows))]),
            create(&on, "geo.assign_material", &[]),
            connect("/box_at", &on, 0),
            connect(&mat, &on, 1),
            create(&merged, "geo.merge", &[]),
            connect("/lit_wall", &merged, 0),
            connect(&on, &merged, 1),
        ]);
    }
    // (render, geo, light)
    let cases = [
        ("/thrown", "/lit_wall", "/projector"),
        ("/sun_shadow", "/with_box", "/sun"),
        ("/sun_none", "/with_box", "/sun_plain"),
        ("/spot_shadow", "/with_box", "/spot"),
        ("/side_shadow", "/with_box", "/side"),
        ("/glass_shadow", "/with_glass", "/sun"),
        ("/wire_shadow", "/wire_casting", "/sun"),
        ("/wire_shadow_none", "/wire_casting_none", "/sun"),
    ];
    for (path, geo, light) in cases {
        ops.push(cam(path));
        ops.push(connect(geo, path, 0));
        ops.push(connect(light, path, 2));
    }
    let mut rig = rig(gpu, Some(&dir), &ops);
    let wait = |rig: &mut Rig, path: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let px = rig.pixels(path);
            let s = rig.cooker.status(rig.id(path)).unwrap();
            assert!(s.error.is_none(), "{path}: {s:?}");
            if at(&px, px.width / 2, px.height / 2)[3] > 0.5 || Instant::now() > deadline {
                return px;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // Where a point (x, z) of the wall shows in a 96 x 64 picture from y = -4, fov 40.
    let px_of = |px: &Pixels, x: f64, z: f64| {
        let f = 0.5 * px.height as f64 / 20f64.to_radians().tan();
        let u = (0.5 * px.width as f64 + f * x / 4.0) as u32;
        let v = (0.5 * px.height as f64 - f * z / 4.0) as u32;
        at(px, u, v)
    };
    // The projector's picture fills a 20 degree frustum: 2.12 m by 1.41 m on the wall (48 x 32
    // texels). Red runs left to right, green top to bottom (sRGB ramps, linear here), the right
    // quarter is transparent: no light there.
    let px = wait(&mut rig, "/thrown");
    let half_w = 4.0 * 10f64.to_radians().tan() * 1.5;
    let (left, right) = (px_of(&px, -0.6 * half_w, 0.0), px_of(&px, 0.3 * half_w, 0.0));
    assert!(left[0] < 0.1 && right[0] > 0.25, "red ramp: {left:?} {right:?}");
    let (top, bottom) = (px_of(&px, -0.3, 0.25), px_of(&px, -0.3, -0.25));
    assert!(top[1] < 0.15 && bottom[1] > 0.3, "green ramp: {top:?} {bottom:?}");
    let clear = px_of(&px, 0.9 * half_w, 0.0);
    assert!(clear[0] < 0.01 && clear[1] < 0.01, "transparent quarter: {clear:?}");
    let outside = px_of(&px, 1.5, 0.0);
    assert!(outside[..3].iter().all(|c| *c < 0.01), "outside the frustum: {outside:?}");
    // The box's shadow: 0.7 to 1.3 m to its right from the directional light, 1 to 2.1 m from
    // the point-like ones; the wall elsewhere lit at 45 degrees or so.
    let lit = std::f32::consts::FRAC_1_SQRT_2;
    for (path, shadowed) in [
        ("/sun_shadow", true),
        ("/sun_none", false),
        ("/spot_shadow", true),
        ("/side_shadow", true),
        ("/glass_shadow", false),
        ("/wire_shadow", true),
        ("/wire_shadow_none", false),
    ] {
        let px = wait(&mut rig, path);
        let open = px_of(&px, -1.2, 0.0);
        let behind = px_of(&px, 1.15, 0.0);
        assert!(open[0] > 0.5 * lit, "{path} open wall: {open:?}");
        if shadowed {
            assert!(behind[0] < 0.05, "{path} behind the box: {behind:?}");
        } else {
            assert!(behind[0] > 0.6 * lit, "{path} behind: {behind:?}");
        }
        // No acne: the lit wall is even.
        let row: Vec<f32> = (0..8).map(|k| px_of(&px, -1.6 + 0.1 * f64::from(k), 0.3)[0]).collect();
        let (lo, hi) = row.iter().fold((f32::MAX, 0f32), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(hi - lo < 0.1, "{path} uneven lit wall: {row:?}");
    }
    look(&mut rig, "/thrown", "projector_thrown", (96, 64));
    look(&mut rig, "/sun_shadow", "shadow_sun", (96, 64));
    look(&mut rig, "/spot_shadow", "shadow_spot", (96, 64));
    look(&mut rig, "/side_shadow", "shadow_projector", (96, 64));
    look(&mut rig, "/wire_shadow", "shadow_wireframe", (96, 64));
    look(&mut rig, "/wire_shadow_none", "shadow_wireframe_none", (96, 64));
    // A projector needs a camera.
    rig.edit(&[create("/lonely", "light.projector", &[])]);
    rig.cook("/lonely");
    let s = rig.cooker.status(rig.id("/lonely")).unwrap();
    assert!(s.error.as_deref().is_some_and(|e| e.contains("camera")), "{s:?}");
}

/// See-through surfaces: drawn back to front whatever order the geometry comes in, over what is
/// opaque behind them; lights casting shadows pass through them, tinted.
#[test]
fn see_through_surfaces_sort_and_tint_the_light() {
    let Some(gpu) = gpu() else { return };
    let cam = |path: &str| {
        render(path, &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("fov", Value::Float(40.0))])
    };
    let pane = |path: &str, rgba: [f64; 4], y: f64| {
        vec![
            create(
                &format!("{path}_shape"),
                "geo.primitive",
                &[("shape", "plane".into()), ("size", Value::Vec3([0.6, 1.0, 0.6]))],
            ),
            create(&format!("{path}_mat"), "mat.constant", &[("color", Value::Vec4(rgba))]),
            create(&format!("{path}_on"), "geo.assign_material", &[]),
            connect(&format!("{path}_shape"), &format!("{path}_on"), 0),
            connect(&format!("{path}_mat"), &format!("{path}_on"), 1),
            create(path, "geo.transform", &[("translate", Value::Vec3([0.0, y, 0.0]))]),
            connect(&format!("{path}_on"), path, 0),
        ]
    };
    let mut ops = vec![
        create(
            "/wall",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([4.0, 1.0, 2.0]))],
        ),
        create("/wall_mat", "mat.phong", &[("specular", Value::Vec4([0.0, 0.0, 0.0, 1.0]))]),
        create("/lit_wall", "geo.assign_material", &[]),
        connect("/wall", "/lit_wall", 0),
        connect("/wall_mat", "/lit_wall", 1),
        // Nearest first, the opaque wall last: the worst order for drawing as it comes.
        create("/stack", "geo.merge", &[]),
        connect("/red", "/stack", 0),
        connect("/blue", "/stack", 1),
        connect("/wall", "/stack", 2),
        create("/glass", "geo.merge", &[]),
        connect("/lit_wall", "/glass", 0),
        connect("/red", "/glass", 1),
        create("/gauze_scene", "geo.merge", &[]),
        connect("/lit_wall", "/gauze_scene", 0),
        connect("/gauze", "/gauze_scene", 1),
        // From the front left at 45 degrees: a pane 1 m before the wall throws its shadow
        // 0.7 to 1.3 m to the right.
        create(
            "/sun",
            "light.directional",
            &[("position", Value::Vec3([-3.0, -3.0, 0.0])), ("shadows", Value::Bool(true))],
        ),
        create("/side_cam", "view.camera", &[("position", Value::Vec3([-3.0, -3.0, 0.0]))]),
        create("/side", "light.projector", &[]),
        connect("/side_cam", "/side", 0),
    ];
    // Ops reference the panes before they exist: put them first.
    let mut panes = pane("/red", [1.0, 0.0, 0.0, 0.5], -1.0);
    panes.extend(pane("/blue", [0.0, 0.0, 1.0, 0.5], -0.5));
    panes.extend(pane("/gauze", [1.0, 1.0, 1.0, 0.5], -1.0));
    panes.append(&mut ops);
    let mut ops = panes;
    // (render, geo, light)
    let cases = [
        ("/sorted", "/stack", None),
        ("/open", "/lit_wall", Some("/sun")),
        ("/through_red", "/glass", Some("/sun")),
        ("/open_side", "/lit_wall", Some("/side")),
        ("/through_gauze", "/gauze_scene", Some("/side")),
    ];
    for (path, geo, light) in cases {
        ops.push(cam(path));
        ops.push(connect(geo, path, 0));
        if let Some(l) = light {
            ops.push(connect(l, path, 2));
        }
    }
    let mut rig = rig(gpu, None, &ops);
    let px_of = |px: &Pixels, x: f64, z: f64| {
        let f = 0.5 * px.height as f64 / 20f64.to_radians().tan();
        let u = (0.5 * px.width as f64 + f * x / 4.0) as u32;
        let v = (0.5 * px.height as f64 - f * z / 4.0) as u32;
        at(px, u, v)
    };
    let near = |got: [f32; 4], want: [f32; 4], what: &str| {
        let ok = got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.02);
        assert!(ok, "{what}: {got:?}, want {want:?}");
    };
    // Blue over the white wall, red over that: (0.75, 0.25, 0.5). Drawn as they come, the
    // wall would be hidden (depth) or blue would lie over red (0.5, 0.25, 0.75).
    let px = rig.pixels("/sorted");
    near(px_of(&px, 0.0, 0.0), [0.75, 0.25, 0.5, 1.0], "red over blue over the wall");
    near(px_of(&px, 1.0, 0.0), [1.0; 4], "the wall beside");
    // Light through red glass of alpha 0.5: half of it passes, red.
    let (open, red) = (rig.pixels("/open"), rig.pixels("/through_red"));
    let (a, b) = (px_of(&open, 1.0, 0.0), px_of(&red, 1.0, 0.0));
    assert!(a[0] > 0.5, "lit: {a:?}");
    let ratio = [b[0] / a[0], b[1] / a[1], b[2] / a[2]];
    near([ratio[0], ratio[1], ratio[2], 1.0], [0.5, 0.0, 0.0, 1.0], "through red glass");
    // Beside the glass's shadow: as lit as without it.
    near(px_of(&red, -1.2, 0.0), px_of(&open, -1.2, 0.0), "beside the red glass's shadow");
    // A projector through white gauze of alpha 0.5: half its light, untinted.
    let (open, gauze) = (rig.pixels("/open_side"), rig.pixels("/through_gauze"));
    // From a point: its shadow lies 1.05 to 1.95 m to the right.
    let (a, b) = (px_of(&open, 1.5, 0.0), px_of(&gauze, 1.5, 0.0));
    assert!(a[0] > 0.3, "lit by the projector: {a:?}");
    let ratio = [b[0] / a[0], b[1] / a[1], b[2] / a[2]];
    near([ratio[0], ratio[1], ratio[2], 1.0], [0.5, 0.5, 0.5, 1.0], "through gauze");
    look(&mut rig, "/sorted", "sorted", (96, 64));
    look(&mut rig, "/through_red", "through_red", (96, 64));
    look(&mut rig, "/through_gauze", "through_gauze", (96, 64));
}

/// An environment picture of a sky, red where x > 0 and green where x < 0, black below the
/// horizon.
fn write_sky(path: &Path) {
    let (w, h) = (64u32, 32u32);
    let mut samples = Vec::new();
    for y in 0..h {
        for x in 0..w {
            // u = 0.5 looks along +x; u from 0.25 to 0.75 is the half where x > 0.
            let u = (x as f64 + 0.5) / w as f64;
            let sky = y < h / 2;
            let east = (0.25..0.75).contains(&u);
            let (r, g) = match (sky, east) {
                (false, _) => (0, 0),
                (true, true) => (65535, 0),
                (true, false) => (0, 65535),
            };
            samples.extend([r, g, 0, 65535u16]);
        }
    }
    let img =
        craft_image_codecs::Image::from_u16(w, h, craft_image_codecs::ChannelLayout::Rgba, &samples).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    std::fs::write(path, png).unwrap();
}

/// The environment light: matte surfaces get the sky's light by their normal, mirrors reflect it
/// where the reflection points, `turn` turns it counter-clockwise seen from above; pbr materials,
/// metallic and rough.
#[test]
fn an_environment_lights_and_reflects_by_its_picture() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-environment");
    write_sky(&dir.join("sky.png"));
    // From the front left, above: a floor's mirror reflection points along (1, 1, 1).
    let from_above = |path: &str| {
        render(path, &[("position", Value::Vec3([-4.0, -4.0, 4.0])), ("fov", Value::Float(30.0))])
    };
    let head_on = |path: &str| {
        render(path, &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("fov", Value::Float(30.0))])
    };
    let on = |path: &str, geo: &str, mat: &str, params: &[(&str, Value)]| {
        vec![
            create(&format!("{path}_mat"), mat, params),
            create(path, "geo.assign_material", &[]),
            connect(geo, path, 0),
            connect(&format!("{path}_mat"), path, 1),
        ]
    };
    let mut ops = vec![
        create("/sky", "tex.image_file", &[("file", "sky.png".into())]),
        create("/env", "light.environment", &[("size", Value::Int(64))]),
        connect("/sky", "/env", 0),
        create("/env_ccw", "light.environment", &[("size", Value::Int(64)), ("turn", Value::Float(90.0))]),
        connect("/sky", "/env_ccw", 0),
        create("/env_cw", "light.environment", &[("size", Value::Int(64)), ("turn", Value::Float(-90.0))]),
        connect("/sky", "/env_cw", 0),
        create(
            "/plane",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([2.0, 1.0, 2.0]))],
        ),
        create("/floor", "geo.transform", &[("rotate", Value::Vec3([90.0, 0.0, 0.0]))]),
        connect("/plane", "/floor", 0),
    ];
    let matte = [("specular", Value::Vec4([0.0, 0.0, 0.0, 1.0]))];
    ops.extend(on("/matte_floor", "/floor", "mat.phong", &matte));
    ops.extend(on("/matte_wall", "/plane", "mat.phong", &matte));
    let metal = |rough: f64| [("metallic", Value::Float(1.0)), ("roughness", Value::Float(rough))];
    ops.extend(on("/mirror", "/floor", "mat.pbr", &metal(0.0)));
    ops.extend(on("/brushed", "/floor", "mat.pbr", &metal(1.0)));
    ops.extend(on("/plastic", "/floor", "mat.pbr", &[("roughness", Value::Float(1.0))]));
    // (render, geo, light, camera from above)
    let cases = [
        ("/floor_lit", "/matte_floor", "/env", true),
        ("/wall_lit", "/matte_wall", "/env", false),
        ("/mirrored", "/mirror", "/env", true),
        ("/mirrored_ccw", "/mirror", "/env_ccw", true),
        ("/mirrored_cw", "/mirror", "/env_cw", true),
        ("/blurred", "/brushed", "/env", true),
        ("/plastic_lit", "/plastic", "/env", true),
    ];
    for (path, geo, light, above) in cases {
        ops.push(if above { from_above(path) } else { head_on(path) });
        ops.push(connect(geo, path, 0));
        ops.push(connect(light, path, 2));
    }
    let mut rig = rig(gpu, Some(&dir), &ops);
    let centre = |rig: &mut Rig, path: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let px = rig.pixels(path);
            let s = rig.cooker.status(rig.id(path)).unwrap();
            assert!(s.error.is_none(), "{path}: {s:?}");
            let c = at(&px, px.width / 2, px.height / 2);
            if c[3] > 0.5 || Instant::now() > deadline {
                return c;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let near = |got: [f32; 4], want: [f32; 3], tol: f32, what: &str| {
        let ok = got.iter().zip(want).all(|(g, w)| (g - w).abs() < tol);
        assert!(ok, "{what}: {got:?}, want {want:?}");
    };
    // A floor facing up gets the whole sky, half red, half green: (0.5, 0.5); a wall facing
    // the camera half of it, from above the horizon: (0.25, 0.25).
    near(centre(&mut rig, "/floor_lit"), [0.5, 0.5, 0.0], 0.04, "matte floor");
    near(centre(&mut rig, "/wall_lit"), [0.25, 0.25, 0.0], 0.04, "matte wall");
    // A mirror floor reflects along (1, 1, 1): the red half. Turned 90 degrees counter-clockwise
    // the red half covers +y too, turned the other way the green one comes round.
    let m = centre(&mut rig, "/mirrored");
    assert!(m[0] > 0.8 && m[1] < 0.1, "mirror: {m:?}");
    let m = centre(&mut rig, "/mirrored_ccw");
    assert!(m[0] > 0.8 && m[1] < 0.1, "mirror turned ccw: {m:?}");
    let m = centre(&mut rig, "/mirrored_cw");
    assert!(m[1] > 0.8 && m[0] < 0.1, "mirror turned cw: {m:?}");
    // Rough metal blurs the reflection: both halves, red still ahead.
    let b = centre(&mut rig, "/blurred");
    assert!(b[0] > 2.0 * b[1] && b[1] > 0.04, "rough metal: {b:?}");
    // Rough white plastic: about the matte floor, plus a little reflection.
    near(centre(&mut rig, "/plastic_lit"), [0.52, 0.52, 0.0], 0.08, "plastic");
    look(&mut rig, "/mirrored", "env_mirror", (96, 64));
    look(&mut rig, "/blurred", "env_rough_metal", (96, 64));
    // pbr materials' pictures, in a studio of their own, for looking at by eye.
    if let Some(look_dir) = std::env::var_os("PENUMBRA_LOOK") {
        for path in ["/mirror_mat", "/brushed_mat", "/plastic_mat"] {
            rig.cook(path);
            let out = rig.cooker.output(Port { node: rig.id(path), output: 0 }).unwrap();
            let prev = out.get::<penumbra_gpu::Mat>().unwrap().preview.clone().unwrap();
            let name = format!("mat_{}.png", path.trim_start_matches('/'));
            std::fs::write(Path::new(&look_dir).join(name), rig.gpu.read(&prev).unwrap().to_png().unwrap())
                .unwrap();
        }
    }
}

/// Ambient occlusion: a wall darkens beside a box standing on it, in its ambient light only;
/// open wall and the box's flat front stay as without it, direct light is left alone, and
/// without ambient light nothing changes.
#[test]
fn ambient_occlusion_darkens_creases_in_the_ambient_light() {
    let Some(gpu) = gpu() else { return };
    let cam = |path: &str, ao: bool| {
        render(
            path,
            &[
                ("position", Value::Vec3([0.0, -4.0, 0.0])),
                ("fov", Value::Float(40.0)),
                ("ao", Value::Bool(ao)),
                ("ao_radius", Value::Float(0.3)),
            ],
        )
    };
    // Wide and weak: nothing may go darker than the strength allows.
    let weak = render(
        "/weak",
        &[
            ("position", Value::Vec3([0.0, -4.0, 0.0])),
            ("fov", Value::Float(40.0)),
            ("ao", Value::Bool(true)),
            ("ao_radius", Value::Float(1.0)),
            ("ao_strength", Value::Float(0.3)),
        ],
    );
    let mut ops = vec![
        // A white wall at y = 0 facing the camera, and a 0.3 m box standing out of it.
        create(
            "/wall",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([4.0, 1.0, 2.0]))],
        ),
        create("/box", "geo.primitive", &[("size", Value::Vec3([0.3; 3]))]),
        create("/box_at", "geo.transform", &[("translate", Value::Vec3([0.0, -0.15, 0.0]))]),
        connect("/box", "/box_at", 0),
        create("/both", "geo.merge", &[]),
        connect("/wall", "/both", 0),
        connect("/box_at", "/both", 1),
        create("/white", "mat.phong", &[("specular", Value::Vec4([0.0, 0.0, 0.0, 1.0]))]),
        create("/scene", "geo.assign_material", &[]),
        connect("/both", "/scene", 0),
        connect("/white", "/scene", 1),
        // Half ambient, half from the camera's direction.
        create("/fill", "light.ambient", &[("intensity", Value::Float(0.5))]),
        create(
            "/sun",
            "light.directional",
            &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("intensity", Value::Float(0.5))],
        ),
        create("/lights", "light.merge", &[]),
        connect("/fill", "/lights", 0),
        connect("/sun", "/lights", 1),
    ];
    // (render, ambient occlusion, lights)
    let cases = [
        ("/plain", false, "/lights"),
        ("/ao", true, "/lights"),
        ("/sun_plain", false, "/sun"),
        ("/sun_ao", true, "/sun"),
    ];
    for (path, ao, lights) in cases {
        ops.push(cam(path, ao));
        ops.push(connect("/scene", path, 0));
        ops.push(connect(lights, path, 2));
    }
    ops.extend([weak, connect("/scene", "/weak", 0), connect("/lights", "/weak", 2)]);
    let mut rig = rig(gpu, None, &ops);
    // Where a point (x, z) of the wall shows in the picture, from y = -4 with fov 40.
    let px_of = |px: &Pixels, x: f64, z: f64| {
        let f = 0.5 * px.height as f64 / 20f64.to_radians().tan();
        let u = (0.5 * px.width as f64 + f * x / 4.0) as u32;
        let v = (0.5 * px.height as f64 - f * z / 4.0) as u32;
        at(px, u, v)
    };
    let plain = rig.pixels("/plain");
    let ao = rig.pixels("/ao");
    for path in ["/plain", "/ao"] {
        let s = rig.cooker.status(rig.id(path)).unwrap();
        assert!(s.error.is_none() && s.warning.is_none(), "{path}: {s:?}");
    }
    // Without occlusion the wall is evenly 1 (half ambient, half head on).
    let open = px_of(&plain, -1.2, 0.3)[0];
    assert!((open - 1.0).abs() < 0.03, "plain wall: {open}");
    // Beside the box: darker, but never below the direct half; alike on all four sides.
    let sides = [(-0.2, 0.0), (0.2, 0.0), (0.0, 0.2), (0.0, -0.2)].map(|(x, z)| px_of(&ao, x, z)[0]);
    for v in sides {
        assert!((0.5..0.95).contains(&v), "beside the box: {sides:?}");
    }
    let (lo, hi) = sides.iter().fold((f32::MAX, 0f32), |(a, b), v| (a.min(*v), b.max(*v)));
    assert!(hi - lo < 0.03, "uneven around the box: {sides:?}");
    // Far from it and on the box's flat front: as without.
    for (what, x, z) in [("open wall", -1.2, 0.3), ("open wall", 1.3, -0.6), ("box front", 0.0, 0.0)] {
        let (a, b) = (px_of(&ao, x, z)[0], px_of(&plain, x, z)[0]);
        assert!((a - b).abs() < 0.03, "{what} at {x} {z}: {a} with, {b} without");
    }
    // Strength 0.3 takes at most 30 % of the ambient half, wherever the radius reaches.
    let px = rig.pixels("/weak");
    let darkest = px.data.iter().filter(|c| c[3] > 0.99).map(|c| c[0]).fold(f32::MAX, f32::min);
    assert!((0.85 - 1e-3..0.99).contains(&darkest), "weak: darkest {darkest}");
    // Direct light alone: nothing to dim, and a warning.
    let (sun_plain, sun_ao) = (rig.pixels("/sun_plain"), rig.pixels("/sun_ao"));
    let (a, b) = (px_of(&sun_ao, 0.2, 0.0)[0], px_of(&sun_plain, 0.2, 0.0)[0]);
    assert!((a - b).abs() < 1e-3, "direct light only: {a} with, {b} without");
    let s = rig.cooker.status(rig.id("/sun_ao")).unwrap();
    assert!(s.warning.as_deref().is_some_and(|w| w.contains("ambient")), "{s:?}");
    look(&mut rig, "/ao", "ambient_occlusion", (super::W, super::H));
    look(&mut rig, "/plain", "ambient_occlusion_off", (super::W, super::H));
}

/// A wireframe shows its edges only (a quad's diagonal only when asked for every triangle);
/// an occluder shows nothing, also in the data pass, and hides what is behind it even where
/// that was merged in before it.
#[test]
fn wireframes_show_edges_and_occluders_hide() {
    let Some(gpu) = gpu() else { return };
    let cam = |path: &str| {
        render(path, &[("position", Value::Vec3([0.0, -2.5, 0.0])), ("fov", Value::Float(40.0))])
    };
    let ops = vec![
        create("/box", "geo.primitive", &[("size", Value::Vec3([1.0, 1.0, 1.0]))]),
        create("/quads_mat", "mat.wireframe", &[("line_width", Value::Float(3.0))]),
        create("/quads", "geo.assign_material", &[]),
        connect("/box", "/quads", 0),
        connect("/quads_mat", "/quads", 1),
        cam("/quads_seen"),
        connect("/quads", "/quads_seen", 0),
        create(
            "/tris_mat",
            "mat.wireframe",
            &[("line_width", Value::Float(3.0)), ("edges", "triangles".into())],
        ),
        create("/tris", "geo.assign_material", &[]),
        connect("/box", "/tris", 0),
        connect("/tris_mat", "/tris", 1),
        cam("/tris_seen"),
        connect("/tris", "/tris_seen", 0),
        // A red wall behind an occluding box, the wall merged in first.
        create(
            "/wall",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([5.0, 1.0, 3.0]))],
        ),
        create("/wall_at", "geo.transform", &[("translate", Value::Vec3([0.0, 1.0, 0.0]))]),
        connect("/wall", "/wall_at", 0),
        create("/red", "mat.constant", &[("color", Value::Vec4([1.0, 0.0, 0.0, 1.0]))]),
        create("/red_wall", "geo.assign_material", &[]),
        connect("/wall_at", "/red_wall", 0),
        connect("/red", "/red_wall", 1),
        create("/hole", "mat.occluder", &[]),
        create("/hidden", "geo.assign_material", &[]),
        connect("/box", "/hidden", 0),
        connect("/hole", "/hidden", 1),
        create("/both", "geo.merge", &[]),
        connect("/red_wall", "/both", 0),
        connect("/hidden", "/both", 1),
        cam("/occluded"),
        connect("/both", "/occluded", 0),
        // Faces filled in blue, and hidden faces before the wall: only the lines filled faces
        // would leave, the wall showing through.
        create(
            "/filled_mat",
            "mat.wireframe",
            &[
                ("line_width", Value::Float(3.0)),
                ("faces", "filled".into()),
                ("fill", Value::Vec4([0.0, 0.0, 1.0, 1.0])),
            ],
        ),
        create("/filled", "geo.assign_material", &[]),
        connect("/box", "/filled", 0),
        connect("/filled_mat", "/filled", 1),
        cam("/filled_seen"),
        connect("/filled", "/filled_seen", 0),
        create(
            "/front_mat",
            "mat.wireframe",
            &[("line_width", Value::Float(3.0)), ("faces", "hidden".into())],
        ),
        create("/front", "geo.assign_material", &[]),
        connect("/box", "/front", 0),
        connect("/front_mat", "/front", 1),
        create("/front_wall", "geo.merge", &[]),
        connect("/red_wall", "/front_wall", 0),
        connect("/front", "/front_wall", 1),
        cam("/front_seen"),
        connect("/front_wall", "/front_seen", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    for path in ["/quads_seen", "/tris_seen", "/occluded", "/filled_seen", "/front_seen"] {
        rig.pixels(path);
    }
    look(&mut rig, "/quads_seen", "wireframe_polygons", (super::W, super::H));
    look(&mut rig, "/tris_seen", "wireframe_triangles", (super::W, super::H));
    look(&mut rig, "/occluded", "occluder", (super::W, super::H));
    look(&mut rig, "/filled_seen", "wireframe_filled", (super::W, super::H));
    look(&mut rig, "/front_seen", "wireframe_hidden", (super::W, super::H));
    // The materials' own pictures.
    for path in ["/quads_mat", "/hole"] {
        let out = rig.cooker.output(Port { node: rig.id(path), output: 0 }).unwrap();
        let mat = out.get::<penumbra_gpu::Mat>().unwrap();
        let px = rig.gpu.read(mat.preview.as_ref().unwrap()).unwrap();
        assert!(px.data.iter().any(|p| p[3] > 0.5), "{path} shows something of itself");
        if let Some(dir) = std::env::var_os("PENUMBRA_LOOK") {
            let file = Path::new(&dir).join(format!("{}_preview.png", path.trim_start_matches('/')));
            std::fs::write(file, px.to_png().unwrap()).unwrap();
        }
    }
    let (cx, cy) = ((super::W / 2) as u32, (super::H / 2) as u32);
    let quads = rig.pixels("/quads_seen");
    let row: Vec<f32> = (0..quads.width).map(|x| at(&quads, x, cy)[3]).collect();
    assert!(at(&quads, cx, cy)[3] < 0.05, "a quad's middle is open: {row:?}");
    // Across the middle: the front face's sides and the back face's, seen through it.
    let lines = row.windows(2).filter(|w| w[0] < 0.5 && w[1] >= 0.5).count();
    assert_eq!(lines, 4, "{row:?}");
    let full = quads.data.iter().map(|p| p[3]).fold(0.0, f32::max);
    assert!(full > 0.99, "lines are opaque in their middle: {full}");
    // Filled: blue between the lines, which hides the back face's.
    let filled = rig.pixels("/filled_seen");
    let mid = at(&filled, cx, cy);
    assert!(mid[2] > 0.99 && mid[0] < 0.01 && mid[3] > 0.99, "{mid:?}");
    let row: Vec<f32> = (0..filled.width).map(|x| at(&filled, x, cy)[0]).collect();
    assert_eq!(row.windows(2).filter(|w| w[0] < 0.5 && w[1] >= 0.5).count(), 2, "{row:?}");
    // Hidden: only the front face's lines, the wall behind showing through between them.
    let front = rig.pixels("/front_seen");
    let mid = at(&front, cx, cy);
    assert!(mid[0] > 0.99 && mid[1] < 0.01 && mid[3] > 0.99, "the wall through the middle: {mid:?}");
    let row: Vec<f32> = (0..front.width).map(|x| at(&front, x, cy)[1]).collect();
    assert_eq!(row.windows(2).filter(|w| w[0] < 0.5 && w[1] >= 0.5).count(), 2, "{row:?}");
    let tris = rig.pixels("/tris_seen");
    assert!(at(&tris, cx, cy)[3] > 0.9, "the diagonals cross in the middle: {:?}", at(&tris, cx, cy));

    let px = rig.pixels("/occluded");
    assert_eq!(at(&px, cx, cy), [0.0; 4], "the box hides the wall and shows nothing");
    let side = at(&px, 4, cy);
    assert!(side[0] > 0.99 && side[1] < 0.01 && side[3] > 0.99, "the wall beside it: {side:?}");
    rig.cook("/occluded");
    let d = data(&rig, "/occluded");
    assert_eq!(at(&d, cx, cy), [0.0; 4], "nothing in the data pass either");
    assert_eq!(at(&d, 4, cy)[2].round(), 1.0, "the wall is part 0");
}

/// A black cover is black at its opacity: below 1 the background shows through by the rest,
/// and it still hides what is behind it and keeps its distance in the data pass.
#[test]
fn a_black_cover_shows_its_opacity_and_still_hides() {
    let Some(gpu) = gpu() else { return };
    let ops = vec![
        create("/box", "geo.primitive", &[("size", Value::Vec3([1.0, 1.0, 1.0]))]),
        create(
            "/wall",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([5.0, 1.0, 3.0]))],
        ),
        create("/wall_at", "geo.transform", &[("translate", Value::Vec3([0.0, 1.0, 0.0]))]),
        connect("/wall", "/wall_at", 0),
        create("/red", "mat.constant", &[("color", Value::Vec4([1.0, 0.0, 0.0, 1.0]))]),
        create("/red_wall", "geo.assign_material", &[]),
        connect("/wall_at", "/red_wall", 0),
        connect("/red", "/red_wall", 1),
        create("/cover", "mat.occluder", &[("shows", "black".into()), ("opacity", Value::Float(0.25))]),
        create("/covered", "geo.assign_material", &[]),
        connect("/box", "/covered", 0),
        connect("/cover", "/covered", 1),
        create("/both", "geo.merge", &[]),
        connect("/red_wall", "/both", 0),
        connect("/covered", "/both", 1),
        render("/seen", &[("position", Value::Vec3([0.0, -2.5, 0.0])), ("fov", Value::Float(40.0))]),
        connect("/both", "/seen", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    let (cx, cy) = ((super::W / 2) as u32, (super::H / 2) as u32);
    let px = rig.pixels("/seen");
    let mid = at(&px, cx, cy);
    assert!(mid[0] < 0.01 && (mid[3] - 0.25).abs() < 0.01, "a quarter black, the wall hidden: {mid:?}");
    let side = at(&px, 4, cy);
    assert!(side[0] > 0.99 && side[3] > 0.99, "the wall beside it: {side:?}");
    rig.cook("/seen");
    let d = data(&rig, "/seen");
    assert!(at(&d, cx, cy)[3] > 0.0, "the cover keeps its distance: {:?}", at(&d, cx, cy));
    rig.edit(&[set("/cover.opacity", Value::Float(1.0))]);
    let px = rig.pixels("/seen");
    assert_eq!(at(&px, cx, cy), [0.0, 0.0, 0.0, 1.0], "opaque black by default");
    rig.edit(&[set("/cover.opacity", Value::Float(0.0))]);
    let px = rig.pixels("/seen");
    assert_eq!(at(&px, cx, cy), [0.0; 4], "nothing of the black, the wall still hidden");
}

/// A black cover behind an occluder that shows the background is hidden like anything else,
/// whichever of the two the geometry lists first.
#[test]
fn an_occluder_hides_a_black_cover_behind_it() {
    let Some(gpu) = gpu() else { return };
    let ops = vec![
        create("/box", "geo.primitive", &[("size", Value::Vec3([1.0, 1.0, 1.0]))]),
        create(
            "/wall",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([5.0, 1.0, 3.0]))],
        ),
        create("/wall_at", "geo.transform", &[("translate", Value::Vec3([0.0, 1.0, 0.0]))]),
        connect("/wall", "/wall_at", 0),
        create("/cover", "mat.occluder", &[("shows", "black".into())]),
        create("/black_wall", "geo.assign_material", &[]),
        connect("/wall_at", "/black_wall", 0),
        connect("/cover", "/black_wall", 1),
        create("/hole", "mat.occluder", &[]),
        create("/hidden", "geo.assign_material", &[]),
        connect("/box", "/hidden", 0),
        connect("/hole", "/hidden", 1),
        create("/both", "geo.merge", &[]),
        connect("/black_wall", "/both", 0),
        connect("/hidden", "/both", 1),
        render("/seen", &[("position", Value::Vec3([0.0, -2.5, 0.0])), ("fov", Value::Float(40.0))]),
        connect("/both", "/seen", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    let (cx, cy) = ((super::W / 2) as u32, (super::H / 2) as u32);
    let px = rig.pixels("/seen");
    assert_eq!(at(&px, cx, cy), [0.0; 4], "the box hides the black wall and shows nothing");
    assert_eq!(at(&px, 4, cy), [0.0, 0.0, 0.0, 1.0], "the black wall beside it");
    rig.cook("/seen");
    let d = data(&rig, "/seen");
    assert_eq!(at(&d, cx, cy), [0.0; 4], "nothing in the data pass either");
}

/// A far thin prism, thinner than a pixel and a little off the vertical, as a wireframe with
/// four samples per pixel: a whole line with soft edges, as bright along its length as across
/// it allows, and present in the data pass on every row. A line thinner than a pixel fades and
/// still reaches every row.
#[test]
fn far_thin_lines_stay_whole_and_soft() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (160u32, 120u32);
    // A triangular prism 4 m long and 1 cm across, its sides quads.
    let dir = scratch("geo-thin-lines");
    let (r, z) = (0.005, 2.0);
    let mut obj = String::new();
    for zz in [z, -z] {
        for (x, y) in [(r, 0.0), (-0.5 * r, r), (-0.5 * r, -r)] {
            obj += &format!("v {x} {y} {zz}\n");
        }
    }
    obj += "f 1 2 5 4\nf 2 3 6 5\nf 3 1 4 6\n";
    std::fs::write(dir.join("rod.obj"), obj).unwrap();
    let mut ops = vec![
        create("/rod", "geo.file", &[("file", "rod.obj".into()), ("up", "z".into())]),
        create("/rod_at", "geo.transform", &[("rotate", Value::Vec3([0.0, 7.0, 0.0]))]),
        connect("/rod", "/rod_at", 0),
    ];
    for (name, width) in [("wide", 2.5), ("thin", 0.3)] {
        ops.push(create(&format!("/{name}_mat"), "mat.wireframe", &[("line_width", Value::Float(width))]));
        ops.push(create(&format!("/{name}"), "geo.assign_material", &[]));
        ops.push(connect("/rod_at", &format!("/{name}"), 0));
        ops.push(connect(&format!("/{name}_mat"), &format!("/{name}"), 1));
        ops.push(create(
            &format!("/{name}_seen"),
            "tex.render",
            &[
                ("width", Value::Int(i64::from(w))),
                ("height", Value::Int(i64::from(h))),
                ("position", Value::Vec3([0.0, -10.0, 0.0])),
                ("fov", Value::Float(40.0)),
            ],
        ));
        ops.push(connect(&format!("/{name}"), &format!("/{name}_seen"), 0));
    }
    let mut rig = rig(gpu, Some(&dir), &ops);
    // Rows well inside the rod's ends (it spans about 66 rows around the middle).
    let rows = (h / 2 - 24)..(h / 2 + 24);
    for (name, least, most) in [("wide", 0.9, 3.0), ("thin", 0.08, 0.6)] {
        let path = format!("/{name}_seen");
        let px = rig.pixels(&path);
        let sums: Vec<f32> = rows.clone().map(|y| (0..w).map(|x| at(&px, x, y)[3]).sum::<f32>()).collect();
        let (low, high) = sums.iter().fold((f32::MAX, 0.0f32), |(l, m), &s| (l.min(s), m.max(s)));
        assert!(low >= least && high <= most, "{name}: alpha per row {low}..{high}: {sums:?}");
        assert!(high <= low * 1.6, "{name}: as bright along the line as the samples allow: {sums:?}");
        if name == "wide" {
            let soft = px.data.iter().filter(|p| p[3] > 0.15 && p[3] < 0.85).count();
            assert!(soft >= rows.len(), "{name}: soft edges ({soft} partly covered pixels)");
        }
        rig.cook(&path);
        let d = data(&rig, &path);
        let missing: Vec<u32> = rows.clone().filter(|&y| (0..w).all(|x| at(&d, x, y)[3] <= 0.0)).collect();
        assert!(missing.is_empty(), "{name}: rows without the line's distance: {missing:?}");
    }
}

#[test]
fn instance_places_a_copy_per_row() {
    let (places, warning) = crate::geo::placements(
        &Table::new(vec![
            ["ty", "sz", "colour", "tx", "rz"].map(str::to_string).to_vec(),
            ["2", "3", "red", "", "90"].map(str::to_string).to_vec(),
            ["0", "x", "", "1", ""].map(str::to_string).to_vec(),
            ["-1"].map(str::to_string).to_vec(),
        ])
        .unwrap(),
    );
    assert_eq!(places.len(), 2, "the row with a word in a number column is left out");
    assert!(warning.is_some_and(|w| w.contains("row 2")));
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    // Turned 90° about z: x becomes y; scaled 3 in z; at y 2 (tx empty: 0).
    let ([r0, r1, r2, _], looks) = (places[0].0, places.iter().map(|p| p.1));
    assert!(near(r0[0], 0.0) && near(r1[0], 1.0) && near(r2[2], 3.0), "{:?}", places[0]);
    assert!(near(r0[3], 0.0) && near(r1[3], 2.0) && near(r2[3], 0.0));
    // A short row: the rest of its columns as if empty.
    assert!(near(places[1].0[1][3], -1.0) && near(places[1].0[0][0], 1.0));
    let tiles: Vec<_> = looks.map(|l| (l.tile, l.opacity, l.glow)).collect();
    assert_eq!(tiles, [(0, 1.0, 1.0), (1, 1.0, 1.0)], "without a column each copy takes the next tile");
    let (none, warning) =
        crate::geo::placements(&Table::new(vec![vec!["1".to_string(), "2".to_string()]]).unwrap());
    assert!(none.is_empty() && warning.is_some_and(|w| w.contains("first row")));

    let Some(gpu) = gpu() else { return };
    let ops = vec![
        create("/box", "geo.primitive", &[]),
        create("/places", "table.text", &[("format", "csv".into()), ("text", "tx,sz\n-1,1\n1,2\n".into())]),
        create("/copies", "geo.instance", &[]),
        connect("/box", "/copies", 0),
        connect("/places", "/copies", 1),
    ];
    let mut rig = rig(gpu, None, &ops);
    rig.cook("/copies");
    let geo =
        rig.cooker.output(Port { node: rig.id("/copies"), output: 0 }).unwrap().get::<Geo>().unwrap().clone();
    assert_eq!(geo.items.len(), 2);
    assert_eq!(geo.part_count(), 2, "part ids continue from copy to copy");
    let b = geo.bounds().unwrap();
    assert!((b.min[0] + 1.5).abs() < 1e-5 && (b.max[0] - 1.5).abs() < 1e-5, "{b:?}");
    assert!((b.max[2] - 1.0).abs() < 1e-5, "the taller copy reaches z 1: {b:?}");
}

#[test]
fn chained_instances_stop_at_the_draw_limit() {
    let Some(gpu) = gpu() else { return };
    let rows: String = (0..300).map(|i| format!("{i}\n")).collect();
    let ops = vec![
        create("/box", "geo.primitive", &[]),
        create("/places", "table.text", &[("format", "csv".into()), ("text", format!("tx\n{rows}").into())]),
        create("/row", "geo.instance", &[]),
        connect("/box", "/row", 0),
        connect("/places", "/row", 1),
        create("/grid", "geo.instance", &[]),
        connect("/row", "/grid", 0),
        connect("/places", "/grid", 1),
    ];
    let mut rig = rig(gpu, None, &ops);
    rig.cook("/grid");
    let geo =
        rig.cooker.output(Port { node: rig.id("/grid"), output: 0 }).unwrap().get::<Geo>().unwrap().clone();
    let fit = penumbra_gpu::render::MAX_DRAWS / 300;
    assert_eq!(geo.items.len(), fit * 300);
    let s = rig.cooker.status(rig.id("/grid")).unwrap();
    assert!(s.warning.as_deref().is_some_and(|w| w.contains(&format!("the first {fit}"))), "{s:?}");
}

/// Two copies placed, turned, scaled and coloured by texels, seen from the front: the left one
/// as it is but twice as tall, green; the right one turned to lie along x, red.
#[test]
fn tex_instance_places_a_copy_per_texel() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-tex_instance");
    let shader = |name: &str, left: &str, right: &str| {
        let src = format!(
            "@fragment\nfn main(v: PnVertex) -> @location(0) vec4f {{\n    return select(vec4f({right}), vec4f({left}), v.uv.x < 0.5);\n}}\n"
        );
        std::fs::write(dir.join(name), src).unwrap();
    };
    shader("position.wgsl", "-1.5, 0.0, 0.0, 1.0", "1.5, 0.0, 0.0, 1.0");
    shader("aim.wgsl", "0.0, 1.0, 0.0, 1.0", "1.0, 0.0, 0.0, 1.0");
    shader("scale.wgsl", "1.0, 1.0, 2.0, 1.0", "1.0, 1.0, 1.0, 1.0");
    shader("color.wgsl", "0.0, 1.0, 0.0, 1.0", "1.0, 0.0, 0.0, 1.0");
    let texels = |path: &str, file: &str| {
        create(
            path,
            "tex.shader",
            &[
                ("file", file.into()),
                ("resolution", "custom".into()),
                ("width", Value::Int(2)),
                ("height", Value::Int(1)),
            ],
        )
    };
    let ops = vec![
        create("/stick", "geo.primitive", &[("size", Value::Vec3([0.4, 1.2, 0.4]))]),
        create("/white", "mat.constant", &[]),
        create("/plain", "geo.assign_material", &[]),
        connect("/stick", "/plain", 0),
        connect("/white", "/plain", 1),
        texels("/position", "position.wgsl"),
        texels("/aim", "aim.wgsl"),
        texels("/scale", "scale.wgsl"),
        texels("/color", "color.wgsl"),
        create("/copies", "geo.tex_instance", &[]),
        connect("/plain", "/copies", 0),
        connect("/position", "/copies", 1),
        connect("/aim", "/copies", 2),
        connect("/scale", "/copies", 3),
        connect("/color", "/copies", 4),
        render("/front", &[("position", Value::Vec3([0.0, -8.0, 0.0])), ("antialias", Value::Bool(false))]),
        connect("/copies", "/front", 0),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    let deadline = Instant::now() + Duration::from_secs(20);
    let px = loop {
        let px = rig.pixels("/front");
        if px.data.iter().any(|p| p[3] > 0.5) || Instant::now() > deadline {
            break px;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let geo =
        rig.cooker.output(Port { node: rig.id("/copies"), output: 0 }).unwrap().get::<Geo>().unwrap().clone();
    assert_eq!(geo.triangle_count(), 24, "two copies of a box's 12 triangles");
    // Width, height and mean colour of what covers each half.
    let half = |right: bool| {
        let (mut x0, mut x1, mut y0, mut y1, mut n) = (u32::MAX, 0, u32::MAX, 0, 0.0f32);
        let mut sum = [0.0f32; 3];
        for y in 0..px.height {
            for x in 0..px.width {
                let p = at(&px, x, y);
                if p[3] < 0.5 || (x >= px.width / 2) != right {
                    continue;
                }
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
                n += 1.0;
                for (s, c) in sum.iter_mut().zip(p) {
                    *s += c;
                }
            }
        }
        assert!(n > 0.0, "nothing on the {} half", if right { "right" } else { "left" });
        (x1 - x0 + 1, y1 - y0 + 1, sum.map(|s| s / n))
    };
    let (lw, lh, lc) = half(false);
    let (rw, rh, rc) = half(true);
    assert!(
        lh > lw && lh >= 2 * rh - 1,
        "left: twice as tall as wide and as the right: {lw}x{lh}, {rw}x{rh}"
    );
    assert!(rw > 2 * rh && rw > lw + 3, "right: turned to lie along x: {rw}x{rh}, left {lw}x{lh}");
    assert!(lc[1] > 0.9 && lc[0] < 0.1 && lc[2] < 0.1, "left green: {lc:?}");
    assert!(rc[0] > 0.9 && rc[1] < 0.1 && rc[2] < 0.1, "right red: {rc:?}");
    // The box around the copies comes from the extent.
    let b = geo.bounds().unwrap();
    assert!(b.max[0] >= 10.0 && b.min[2] <= -10.0, "{b:?}");
}

/// A texture far finer than the pixels it lands in, on a surface and thrown by a projector:
/// each pixel shows the texels' mean (mip chains), not one texel picked at random.
#[test]
fn textures_far_finer_than_the_pixels_average_out() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-mips");
    // One-texel black and white squares: 512 across land in about 30 pixels.
    std::fs::write(
        dir.join("checker.wgsl"),
        "@fragment\nfn main(v: PnVertex) -> @location(0) vec4f {\n    let p = vec2u(v.pos.xy);\n    let c = f32((p.x + p.y) & 1u);\n    return vec4f(c, c, c, 1.0);\n}\n",
    )
    .unwrap();
    let eye = [("position", Value::Vec3([0.0, -6.0, 0.0])), ("antialias", Value::Bool(false))];
    let ops = vec![
        create(
            "/checker",
            "tex.shader",
            &[
                ("file", "checker.wgsl".into()),
                ("resolution", "custom".into()),
                ("width", Value::Int(512)),
                ("height", Value::Int(512)),
            ],
        ),
        create(
            "/plane",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([2.0, 1.0, 2.0]))],
        ),
        // The checker on the surface, unlit.
        create("/printed", "mat.constant", &[]),
        connect("/checker", "/printed", 0),
        create("/printed_on", "geo.assign_material", &[]),
        connect("/plane", "/printed_on", 0),
        connect("/printed", "/printed_on", 1),
        render("/surface", &eye),
        connect("/printed_on", "/surface", 0),
        // The checker thrown onto a white surface from near the camera (not from exactly there:
        // texels and pixels in step would sample alike everywhere).
        create("/white", "mat.phong", &[("specular", Value::Vec4([0.0, 0.0, 0.0, 1.0]))]),
        create("/white_on", "geo.assign_material", &[]),
        connect("/plane", "/white_on", 0),
        connect("/white", "/white_on", 1),
        create(
            "/beamer",
            "view.camera",
            &[("position", Value::Vec3([0.3, -5.3, 0.2])), ("fov", Value::Float(37.0))],
        ),
        create("/projector", "light.projector", &[("shadows", Value::Bool(false))]),
        connect("/beamer", "/projector", 0),
        connect("/checker", "/projector", 1),
        render("/thrown", &eye),
        connect("/white_on", "/thrown", 0),
        connect("/projector", "/thrown", 2),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    // The shader compiles in the background; until then the renders have no checker.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !rig.pixels("/checker").data.iter().any(|p| p[0] < 0.5) {
        assert!(Instant::now() < deadline, "the checker never came");
        std::thread::sleep(Duration::from_millis(5));
    }
    for name in ["/surface", "/thrown"] {
        let px = rig.pixels(name);
        // The pixels well inside the plane: all their neighbours covered too.
        let (w, h) = (px.width, px.height);
        let inside: Vec<f32> = (1..h - 1)
            .flat_map(|y| (1..w - 1).map(move |x| (x, y)))
            .filter(|&(x, y)| (0..9).all(|k| at(&px, x + k % 3 - 1, y + k / 3 - 1)[3] > 0.999))
            .map(|(x, y)| at(&px, x, y)[0])
            .collect();
        assert!(inside.len() > 200, "{name}: {} pixels inside", inside.len());
        let mean = inside.iter().sum::<f32>() / inside.len() as f32;
        let (lo, hi) = inside.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        assert!(mean > 0.05, "{name}: mean {mean}");
        assert!(lo > mean * 0.8 && hi < mean * 1.2, "{name}: {lo} to {hi} around {mean}");
    }
}

/// The bounds of `/fbx`'s geometry once its output has a version other than `after`.
fn fbx_bounds(rig: &mut Rig, after: u64) -> penumbra_mesh::Bounds {
    let id = rig.id("/fbx");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cooker.cook(&rig.net, rig.clock.now(), &[id], &[]);
        let s = rig.cooker.status(id).unwrap();
        if s.version != after
            && let Some(g) =
                rig.cooker.output(Port { node: id, output: 0 }).and_then(|d| d.get::<Geo>().cloned())
        {
            return g.bounds().unwrap();
        }
        assert!(Instant::now() < deadline, "{s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_animated_fbx_moves_its_parts_with_the_time() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-fbx-anim");
    let scene = fbx_reader::write::to_bytes(7400, &fbx_reader::write::animated_scene(), true);
    std::fs::write(dir.join("towers.fbx"), scene).unwrap();
    let ops = vec![
        create("/fbx", "geo.file", &[("file", "towers.fbx".into()), ("play", Value::Bool(false))]),
        render(
            "/view",
            &[
                ("surface", "material".into()),
                ("position", Value::Vec3([2.5, -3.5, 2.2])),
                ("target", Value::Vec3([0.0, 0.0, 1.2])),
            ],
        ),
        connect("/fbx", "/view", 0),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    let rest = fbx_bounds(&mut rig, 0);
    let s = rig.cooker.status(rig.id("/fbx")).unwrap();
    assert_eq!((s.error, s.warning, s.time_dependent), (None, None, false));
    let takes =
        rig.cooker.output(Port { node: rig.id("/fbx"), output: 2 }).unwrap().get::<Table>().cloned().unwrap();
    assert_eq!(takes.rows()[1][..2], ["0".to_string(), "Take 001".to_string()]);
    // A second in, the base has risen 50 cm (the file is y up in centimetres).
    let v = rig.version("/fbx");
    rig.edit(&[set("/fbx.time", Value::Float(1.0))]);
    let moved = fbx_bounds(&mut rig, v);
    assert!((moved.min[2] - rest.min[2] - 0.5).abs() < 1e-3, "{rest:?} {moved:?}");
    look(&mut rig, "/view", "render_fbx_anim_1s", (super::W, super::H));
    // Past the end it loops; with `loop` off it holds the last frame (base up 1 m).
    // Three seconds into a take of two is one second in: the same pose, nothing new to make.
    let v = rig.version("/fbx");
    rig.edit(&[set("/fbx.time", Value::Float(3.0))]);
    rig.cook("/fbx");
    assert_eq!(rig.version("/fbx"), v);
    let v = rig.version("/fbx");
    rig.edit(&[set("/fbx.loop", Value::Bool(false))]);
    assert!((fbx_bounds(&mut rig, v).min[2] - rest.min[2] - 1.0).abs() < 1e-3);
    // Playing, the node follows the show clock.
    rig.edit(&[set("/fbx.play", Value::Bool(true))]);
    rig.cook("/fbx");
    assert!(rig.cooker.status(rig.id("/fbx")).unwrap().time_dependent);
}

#[test]
fn a_skinned_fbx_bends_with_its_bones() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-fbx-skin");
    let scene = fbx_reader::write::to_bytes(7400, &fbx_reader::write::skinned_scene(), true);
    std::fs::write(dir.join("column.fbx"), scene).unwrap();
    let ops = vec![
        create("/fbx", "geo.file", &[("file", "column.fbx".into()), ("play", Value::Bool(false))]),
        render(
            "/view",
            &[
                ("surface", "material".into()),
                ("position", Value::Vec3([0.5, -4.0, 0.5])),
                ("target", Value::Vec3([-0.3, 0.0, 0.2])),
            ],
        ),
        connect("/fbx", "/view", 0),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    // Only bones move in the file, yet the node plays it.
    let rest = fbx_bounds(&mut rig, 0);
    assert!((rest.min[0] + 0.5).abs() < 1e-3 && (rest.max[2] - 1.0).abs() < 1e-3, "{rest:?}");
    // Two seconds in, the knee has turned 90 degrees: the top half lies along -x.
    let v = rig.version("/fbx");
    rig.edit(&[set("/fbx.time", Value::Float(2.0)), set("/fbx.loop", Value::Bool(false))]);
    let bent = fbx_bounds(&mut rig, v);
    assert!((bent.min[0] + 1.0).abs() < 1e-3 && (bent.max[2] - 0.625).abs() < 1e-3, "{bent:?}");
    look(&mut rig, "/view", "render_fbx_skin_2s", (super::W, super::H));
    rig.edit(&[set("/fbx.play", Value::Bool(true))]);
    rig.cook("/fbx");
    assert!(rig.cooker.status(rig.id("/fbx")).unwrap().time_dependent);
}

/// A box in front of the camera in a material whose `texture` comes from `/picture`, which `feed`
/// creates; `/seen` renders it.
fn textured_box(feed: Vec<penumbra_graph::Op>) -> Vec<penumbra_graph::Op> {
    let mut ops = feed;
    ops.extend([
        create("/box", "geo.primitive", &[("size", Value::Vec3([1.0, 1.0, 1.0]))]),
        create("/m", "mat.constant", &[]),
        connect("/picture", "/m", 0),
        create("/painted", "geo.assign_material", &[]),
        connect("/box", "/painted", 0),
        connect("/m", "/painted", 1),
        create(
            "/seen",
            "tex.render",
            &[
                ("width", Value::Int(16)),
                ("height", Value::Int(16)),
                ("position", Value::Vec3([0.0, -3.0, 0.0])),
                ("antialias", Value::Bool(false)),
            ],
        ),
        connect("/painted", "/seen", 0),
    ]);
    ops
}

const GREEN: &str =
    "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(0.0, 1.0, 0.0, 1.0); }";

fn shader_picture(path: &str, file: &str) -> penumbra_graph::Op {
    create(
        path,
        "tex.shader",
        &[
            ("file", file.into()),
            ("resolution", "custom".into()),
            ("width", Value::Int(4)),
            ("height", Value::Int(4)),
        ],
    )
}

#[test]
fn a_material_waits_for_a_shader_that_is_compiling() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-wait");
    std::fs::write(dir.join("green.wgsl"), GREEN).unwrap();
    let mut rig = rig(gpu, Some(&dir), &textured_box(vec![shader_picture("/picture", "green.wgsl")]));
    // The compile has only just started: no material, so no white box, and no error.
    rig.cook("/seen");
    let m = rig.cooker.status(rig.id("/m")).unwrap();
    assert!(!m.has_output, "{m:?}");
    assert_eq!(m.error, None);
    assert!(m.warning.as_deref().is_some_and(|w| w.contains("waiting")), "{m:?}");
    assert!(rig.tex("/seen").is_none(), "nothing drawn yet");

    let px = rig.pixels("/seen");
    let c = px.get(8, 8).unwrap();
    assert!(c[1] > 0.5 && c[0] < 0.1, "the box shows the picture: {c:?}");
    assert_eq!(rig.cooker.status(rig.id("/m")).unwrap().warning, None);
    // The material's own picture is there once it has delivered.
    let data = rig.cooker.output(Port { node: rig.id("/m"), output: 0 }).unwrap();
    assert!(data.get::<penumbra_gpu::Mat>().unwrap().preview.is_some());
}

/// A material on a picture that failed draws without it, however far up the failure lies.
#[test]
fn a_material_on_a_failed_picture_draws_without_it_and_warns() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-failed");
    std::fs::write(dir.join("bad.wgsl"), "this is no shader").unwrap();
    let cases: [(&str, Vec<penumbra_graph::Op>); 3] = [
        ("does not compile", vec![shader_picture("/picture", "bad.wgsl")]),
        ("no such file", vec![shader_picture("/picture", "missing.wgsl")]),
        (
            "behind a node that waits",
            vec![
                shader_picture("/bad", "bad.wgsl"),
                create("/picture", "tex.blur", &[]),
                connect("/bad", "/picture", 0),
            ],
        ),
    ];
    for (name, feed) in cases {
        let mut rig = rig(gpu.clone(), Some(&dir), &textured_box(feed));
        let px = rig.pixels("/seen");
        let c = px.get(8, 8).unwrap();
        assert!(c[0] > 0.5 && c[1] > 0.5 && c[2] > 0.5, "{name}: the box stands, white: {c:?}");
        let m = rig.cooker.status(rig.id("/m")).unwrap();
        assert_eq!(m.error, None, "{name}");
        assert!(m.warning.as_deref().is_some_and(|w| w.contains("failed")), "{name}: {m:?}");
        let data = rig.cooker.output(Port { node: rig.id("/m"), output: 0 }).unwrap();
        assert!(data.get::<penumbra_gpu::Mat>().unwrap().preview.is_some(), "{name}");
    }
    // A component's port with nothing wired from outside delivers nothing either.
    let ops = [
        create("/c", "comp.base", &[]),
        create("/c/in", "tex.in", &[]),
        create("/c/m", "mat.constant", &[]),
        connect("/c/in", "/c/m", 0),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    rig.cook("/c/m");
    let m = rig.cooker.status(rig.id("/c/m")).unwrap();
    assert!(m.has_output, "{m:?}");
    assert!(m.warning.as_deref().is_some_and(|w| w.contains("failed")), "{m:?}");
}

/// A shader repaired on disk reaches the material that drew without it.
#[test]
fn a_material_takes_the_picture_once_a_failed_shader_is_repaired() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-repaired");
    let file = dir.join("s.wgsl");
    std::fs::write(&file, "this is no shader").unwrap();
    let mut rig = rig(gpu, Some(&dir), &textured_box(vec![shader_picture("/picture", "s.wgsl")]));
    let px = rig.pixels("/seen");
    assert!(px.get(8, 8).unwrap()[0] > 0.5, "white first");
    std::fs::write(&file, GREEN).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.clock.advance(1);
        rig.cook("/seen");
        let read = rig.tex("/seen").map(|t| rig.gpu.read(&t).unwrap());
        if read.and_then(|p| p.get(8, 8)).is_some_and(|c| c[0] < 0.1 && c[1] > 0.5) {
            break;
        }
        assert!(Instant::now() < deadline, "the repaired picture never arrived");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Solid text renders with the hole of an O open, and empty text renders nothing without failing
/// the render.
#[test]
fn text_renders_and_empty_text_is_nothing() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        create("/t", "geo.text", &[("text", "O".into()), ("size", Value::Float(1.0))]),
        render(
            "/r",
            &[("position", Value::Vec3([0.0, -4.0, 0.0])), ("target", Value::Vec3([0.0, 0.0, 0.0]))],
        ),
        connect("/t", "/r", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    let ink = |px: &Pixels| px.data.iter().filter(|p| p[3] > 0.5).count();
    let mut drawn = 0;
    for _ in 0..2000 {
        rig.cook("/r");
        if rig.tex("/r").is_some() {
            drawn = ink(&rig.pixels("/r"));
            if drawn > 20 {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(drawn > 20, "the letter draws: {drawn}");
    let px = rig.pixels("/r");
    assert!(at(&px, px.width / 2, px.height / 2)[3] < 0.5, "the O has its hole");
    rig.edit(&[set("/t.text", "".into())]);
    for _ in 0..2000 {
        rig.cook("/r");
        if ink(&rig.pixels("/r")) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(ink(&rig.pixels("/r")), 0, "empty text draws nothing");
}

#[test]
fn uv_project_decides_which_way_a_texture_runs_over_a_wall() {
    let Some(gpu) = gpu() else { return };
    let wall = create(
        "/wall",
        "geo.primitive",
        &[("shape", "plane".into()), ("size", Value::Vec3([2.0, 1.0, 2.0]))],
    );
    let look = |path: &str| {
        render(
            path,
            &[
                ("surface", "uv".into()),
                ("position", Value::Vec3([0.0, -4.0, 0.0])),
                ("fov", Value::Float(40.0)),
            ],
        )
    };
    let ops = vec![
        wall,
        create("/along", "geo.uv_project", &[]),
        create("/up", "geo.uv_project", &[("rotate", Value::Float(90.0))]),
        connect("/wall", "/along", 0),
        connect("/wall", "/up", 0),
        look("/along_look"),
        look("/up_look"),
        connect("/along", "/along_look", 0),
        connect("/up", "/up_look", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    let (w, h) = (super::W as u32, super::H as u32);

    let along = rig.pixels("/along_look");
    let (left, right) = (at(&along, w * 3 / 10, h / 2), at(&along, w * 7 / 10, h / 2));
    assert!(left[0] < 0.45 && right[0] > 0.55, "u runs left to right: {left:?} {right:?}");

    let up = rig.pixels("/up_look");
    let (top, bottom) = (at(&up, w / 2, h * 3 / 10), at(&up, w / 2, h * 7 / 10));
    assert!(bottom[0] < 0.45 && top[0] > 0.55, "turned 90 degrees, u runs upwards: {bottom:?} {top:?}");

    // A merge upstream cooks again for its other input: the wall's piece is the same model,
    // placement and projection, and keeps the model made before.
    rig.edit(&[
        create("/box", "geo.primitive", &[]),
        create("/both", "geo.merge", &[]),
        create("/both_uv", "geo.uv_project", &[("fit", "units".into())]),
        connect("/wall", "/both", 0),
        connect("/box", "/both", 1),
        connect("/both", "/both_uv", 0),
    ]);
    let wall_piece = |rig: &mut Rig| {
        rig.cook("/both_uv");
        let out = rig.cooker.output(Port { node: rig.id("/both_uv"), output: 0 }).unwrap();
        let geo = out.get::<Geo>().unwrap();
        (geo.items[0].model.clone(), geo.items[1].model.clone())
    };
    let (wall, boxed) = wall_piece(&mut rig);
    rig.edit(&[set("/box.size", Value::Vec3([0.5, 0.5, 0.5]))]);
    let (wall_again, box_again) = wall_piece(&mut rig);
    assert!(std::sync::Arc::ptr_eq(&wall, &wall_again), "the wall is not projected again");
    assert!(!std::sync::Arc::ptr_eq(&boxed, &box_again), "the new box is");
    rig.edit(&[set("/both_uv.offset", Value::Vec2([0.5, 0.0]))]);
    let (wall_moved, _) = wall_piece(&mut rig);
    assert!(!std::sync::Arc::ptr_eq(&wall, &wall_moved), "a new offset projects again");
}

#[test]
fn a_material_picture_follows_its_colour_at_once_and_a_texture_later() {
    let Some(gpu) = gpu() else { return };
    let ops = vec![
        create("/pic", "tex.constant", &[("width", Value::Int(8)), ("height", Value::Int(8))]),
        create("/m", "mat.constant", &[]),
        connect("/pic", "/m", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    let mat = |rig: &mut Rig| {
        rig.clock.advance(1);
        rig.cook("/m");
        rig.cooker
            .output(Port { node: rig.id("/m"), output: 0 })
            .unwrap()
            .get::<penumbra_gpu::Mat>()
            .unwrap()
            .clone()
    };
    let first = mat(&mut rig);
    let shown = first.preview.clone().unwrap();
    // A new picture on the texture input: the material has it, the sphere waits.
    rig.edit(&[set("/pic.color", Value::Vec4([1.0, 0.0, 0.0, 1.0]))]);
    let textured = mat(&mut rig);
    assert!(!textured.material.texture.as_ref().unwrap().same(first.material.texture.as_ref().unwrap()));
    assert!(textured.preview.unwrap().same(&shown), "no new sphere for a texture alone, yet");
    // A colour: a new sphere at once.
    rig.edit(&[set("/m.color", Value::Vec4([0.0, 1.0, 0.0, 1.0]))]);
    assert!(!mat(&mut rig).preview.unwrap().same(&shown));
}

/// The geometry of `path` once a version after `after` is there and no job runs any more.
fn settled(rig: &mut Rig, path: &str, after: u64) -> Geo {
    let id = rig.id(path);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        rig.clock.advance(1);
        rig.cook(path);
        let s = rig.cooker.status(id).unwrap();
        assert_eq!(s.error, None);
        if s.version != after
            && matches!(s.job, Some(penumbra_graph::JobStatus::Done))
            && let Some(d) = rig.cooker.output(Port { node: id, output: 0 })
        {
            return d.get::<Geo>().unwrap().clone();
        }
        assert!(Instant::now() < deadline, "{path} did not settle: {s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn subdivide_splits_each_model_once_and_keeps_the_items() {
    let Some(gpu) = gpu() else { return };
    let rows = "tx,ty,sx\n0,0,1\n3,0,1\n0,3,4";
    let ops = [
        create("/box", "geo.primitive", &[]),
        create("/red", "mat.constant", &[]),
        create("/painted", "geo.assign_material", &[]),
        connect("/box", "/painted", 0),
        connect("/red", "/painted", 1),
        create("/rows", "table.text", &[("text", rows.into()), ("format", "csv".into())]),
        create("/copies", "geo.instance", &[]),
        connect("/painted", "/copies", 0),
        connect("/rows", "/copies", 1),
        create("/fine", "geo.subdivide", &[("levels", Value::Int(2))]),
        connect("/copies", "/fine", 0),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    let g = settled(&mut rig, "/fine", 0);
    let source =
        rig.cooker.output(Port { node: rig.id("/copies"), output: 0 }).unwrap().get::<Geo>().unwrap().clone();
    assert_eq!(g.items.len(), 3);
    for (a, b) in g.items.iter().zip(&source.items) {
        assert_eq!(a.model.mesh().triangle_count(), 12 * 16);
        assert!(std::sync::Arc::ptr_eq(&a.model, &g.items[0].model), "split once");
        assert_eq!((a.world, a.part_offset), (b.world, b.part_offset));
        assert!(std::sync::Arc::ptr_eq(a.material.as_ref().unwrap(), b.material.as_ref().unwrap()));
    }
    // Lengths are measured as placed, by the largest scale of all copies: 4, so the diagonal of a
    // side counts as 5.7 m.
    let v = rig.version("/fine");
    rig.edit(&[set("/fine.max_edge", Value::Float(5.8))]);
    let g = settled(&mut rig, "/fine", v);
    assert!(std::sync::Arc::ptr_eq(&g.items[0].model, &source.items[0].model), "nothing to split");
    let v = rig.version("/fine");
    rig.edit(&[set("/fine.max_edge", Value::Float(5.5))]);
    let g = settled(&mut rig, "/fine", v);
    assert!(g.items[0].model.mesh().triangle_count() > 12);
    // No levels: the input as it is.
    let v = rig.version("/fine");
    rig.edit(&[set("/fine.levels", Value::Int(0))]);
    rig.cook("/fine");
    assert_ne!(rig.version("/fine"), v);
    let g = rig.cooker.output(Port { node: rig.id("/fine"), output: 0 }).unwrap().get::<Geo>().unwrap();
    assert!(std::sync::Arc::ptr_eq(&g.items[0].model, &source.items[0].model));
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
}

#[test]
fn subdivide_moves_with_its_input_without_a_new_job() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        create("/box", "geo.primitive", &[]),
        create("/moved", "geo.transform", &[]),
        connect("/box", "/moved", 0),
        create("/fine", "geo.subdivide", &[]),
        connect("/moved", "/fine", 0),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    let model = settled(&mut rig, "/fine", 0).items[0].model.clone();
    for k in 1..5 {
        rig.edit(&[set("/moved.translate", Value::Vec3([f64::from(k), 0.0, 0.0]))]);
        rig.cook("/fine");
        let g = rig.cooker.output(Port { node: rig.id("/fine"), output: 0 }).unwrap().get::<Geo>().unwrap();
        assert_eq!(g.items[0].world[0][3], f64::from(k), "in the same frame");
        assert!(std::sync::Arc::ptr_eq(&g.items[0].model, &model));
    }
}

#[test]
fn subdivide_leaves_sprites_alone_and_refuses_too_much() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        create("/dots", "pts.generate", &[]),
        create("/sprites", "geo.from_pts", &[]),
        connect("/dots", "/sprites", 0),
        create("/fine", "geo.subdivide", &[]),
        connect("/sprites", "/fine", 0),
        create("/ball", "geo.primitive", &[("shape", "torus".into())]),
        create("/much", "geo.subdivide", &[("levels", Value::Int(10))]),
        connect("/ball", "/much", 0),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    let g = settled(&mut rig, "/fine", 0);
    assert_eq!(g.items[0].model.mesh().triangle_count(), 2);
    let s = rig.cooker.status(rig.id("/fine")).unwrap();
    assert!(s.warning.as_deref().is_some_and(|w| w.contains("sprites")), "{s:?}");
    let deadline = Instant::now() + Duration::from_secs(30);
    let error = loop {
        rig.clock.advance(1);
        rig.cook("/much");
        if let Some(e) = rig.cooker.status(rig.id("/much")).unwrap().error {
            break e;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(error.contains("lower `levels`"), "{error}");
}

/// A model that changes every frame: under exact frames each frame has its own pose split; live
/// new poses keep arriving, each of them whole.
#[test]
fn subdivide_follows_an_animated_model() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("geo-subdivide-anim");
    let scene = fbx_reader::write::to_bytes(7400, &fbx_reader::write::animated_scene(), true);
    std::fs::write(dir.join("towers.fbx"), scene).unwrap();
    let ops = [
        create("/fbx", "geo.file", &[("file", "towers.fbx".into()), ("play", Value::Bool(false))]),
        create("/fine", "geo.subdivide", &[("levels", Value::Int(2))]),
        connect("/fbx", "/fine", 0),
    ];
    let mut rig = Rig::new(gpu, Some(&dir), &ops);
    settled(&mut rig, "/fine", 0);
    let output = |rig: &Rig, path: &str| {
        rig.cooker.output(Port { node: rig.id(path), output: 0 }).unwrap().get::<Geo>().unwrap().clone()
    };
    let pose = |rig: &mut Rig, k: i32| {
        rig.edit(&[set("/fbx.time", Value::Float(0.05 * f64::from(k)))]);
        rig.clock.advance(1);
        rig.cook("/fine");
    };
    let mut seen = 0;
    let mut version = rig.version("/fine");
    for k in 1..30 {
        pose(&mut rig, k);
        let (coarse, fine) = (output(&rig, "/fbx"), output(&rig, "/fine"));
        assert_eq!(fine.triangle_count(), 16 * coarse.triangle_count());
        seen += u32::from(rig.version("/fine") != version);
        version = rig.version("/fine");
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(seen >= 5, "a new pose came out on {seen} of 29 frames");
    rig.cooker.set_exact_frames(true);
    for k in 30..35 {
        pose(&mut rig, k);
        assert_eq!(output(&rig, "/fine").bounds(), output(&rig, "/fbx").bounds(), "frame {k}");
    }
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
}

/// `blend` add on every material that has it: the picture of the material is lit up and opaque, since
/// light alone would leave it empty, and the material says so to the render.
#[test]
fn materials_that_add_light_show_in_their_picture() {
    let Some(gpu) = gpu() else { return };
    for kind in ["mat.constant", "mat.phong", "mat.pbr", "mat.wireframe"] {
        let mut rig = Rig::new(gpu.clone(), None, &[create("/m", kind, &[("blend", "add".into())])]);
        rig.cook("/m");
        let data = rig.cooker.output(Port { node: rig.id("/m"), output: 0 }).unwrap();
        let mat = data.get::<penumbra_gpu::Mat>().unwrap();
        assert!(mat.material.add, "{kind}");
        let px = rig.gpu.read(mat.preview.as_ref().unwrap()).unwrap();
        let all: Vec<[f32; 4]> = (0..px.height)
            .flat_map(|y| (0..px.width).map(move |x| (x, y)))
            .filter_map(|(x, y)| px.get(x, y))
            .collect();
        assert!(all.iter().all(|p| p[3] > 0.99), "{kind}: see-through");
        assert!(all.iter().any(|p| p[1] > 0.3), "{kind}: dark");
        assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
    }
}
