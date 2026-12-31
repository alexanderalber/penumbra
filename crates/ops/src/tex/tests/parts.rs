//! Parts of a model picked by name, on WARP: a house whose windows get a material, whose door turns
//! and whose roof goes, seen by the renderer and by the nodes that read geometry.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use penumbra_core::Value;
use penumbra_gpu::Geo;
use penumbra_gpu::geo::{Model, transform};
use penumbra_graph::{Op, Port};
use penumbra_mesh::{Mesh, prim, write};

use super::geo::{render, rig};
use super::{Rig, connect, create, gpu, scratch, set};

const PARTS: [&str; 5] = ["wall", "window_1", "window_2", "Front Door", "roof"];

/// Boxes, each a part; the door is not centred on anything.
fn house(dir: &Path) {
    let part = |name: &str, size: [f32; 3], at: [f32; 3]| {
        let mut m = prim::moved(prim::cuboid(size).unwrap(), at);
        m.parts = vec![name.to_string()].into();
        m
    };
    let [wall, one, two, door, roof] = PARTS;
    let mesh: Mesh = write::combine(&[
        part(wall, [3.0, 2.0, 2.0], [0.0, 0.0, 1.0]),
        part(one, [0.5, 0.1, 0.5], [-1.0, -1.05, 1.2]),
        part(two, [0.5, 0.1, 0.5], [1.0, -1.05, 1.2]),
        part(door, [0.6, 0.1, 1.2], [0.2, -1.05, 0.6]),
        part(roof, [3.4, 2.4, 0.4], [0.0, 0.0, 2.2]),
    ]);
    std::fs::write(dir.join("house.glb"), write::to_glb(&mesh)).unwrap();
}

fn file() -> Op {
    create("/house", "geo.file", &[("file", "house.glb".into())])
}

fn geo_of(rig: &mut Rig, path: &str) -> Geo {
    let port = Port { node: rig.id(path), output: 0 };
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.clock.advance(1);
        rig.cook(path);
        let s = rig.cooker.status(port.node).unwrap();
        assert!(s.error.is_none(), "{path}: {s:?}");
        if let Some(g) = rig.cooker.output(port).and_then(|d| d.get::<Geo>().cloned()) {
            return g;
        }
        assert!(Instant::now() < deadline, "{path}: {s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn warning(rig: &Rig, path: &str) -> Option<String> {
    rig.cooker.status(rig.id(path)).unwrap().warning
}

/// The names of the parts `geo` shows, by id.
fn shown(geo: &Geo) -> Vec<String> {
    let names = geo.part_names();
    let ids: BTreeSet<u32> =
        geo.items.iter().flat_map(|i| i.model.part_ids().map(|p| p + i.part_offset)).collect();
    ids.into_iter().map(|id| names[id as usize].clone()).collect()
}

/// The middle of the part `name`, in the world.
fn middle(geo: &Geo, name: &str) -> [f64; 3] {
    let id = PARTS.iter().position(|p| *p == name).unwrap() as u32;
    let mut points = Vec::new();
    for item in &geo.items {
        let mesh = item.model.mesh();
        for r in mesh.ranges.iter().filter(|r| r.part == id) {
            for i in &mesh.indices[r.first as usize..(r.first + r.count) as usize] {
                let p = mesh.vertices[*i as usize].position.map(f64::from);
                points.push(transform(&item.world, p).map(|v| v as f32));
            }
        }
    }
    penumbra_mesh::Bounds::of(points).unwrap().center().map(f64::from)
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
}

#[test]
fn a_material_a_move_and_a_delete_take_single_parts() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts");
    house(&dir);
    let mut rig = Rig::new(
        gpu,
        Some(&dir),
        &[
            file(),
            create("/red", "mat.constant", &[("color", Value::Vec4([1.0, 0.0, 0.0, 1.0]))]),
            create("/blue", "mat.constant", &[("color", Value::Vec4([0.0, 0.0, 1.0, 1.0]))]),
            create("/no_roof", "geo.delete", &[("parts", "roof".into())]),
            create(
                "/open",
                "geo.transform",
                &[("parts", "*Door".into()), ("rotate", Value::Vec3([0.0, 0.0, 90.0]))],
            ),
            create("/windows", "geo.assign_material", &[("parts", "window*".into())]),
            create("/door", "geo.assign_material", &[("parts", "*Door window_2".into())]),
            connect("/house", "/no_roof", 0),
            connect("/no_roof", "/open", 0),
            connect("/open", "/windows", 0),
            connect("/red", "/windows", 1),
            connect("/windows", "/door", 0),
            connect("/blue", "/door", 1),
        ],
    );
    let whole = geo_of(&mut rig, "/house");
    let g = geo_of(&mut rig, "/door");
    assert_eq!(shown(&g), ["wall", "window_1", "window_2", "Front Door"]);
    assert_eq!((g.part_names(), g.part_count()), (whole.part_names(), 5), "ids stay");
    assert_eq!((g.triangle_count(), g.shown_parts(), whole.shown_parts()), (48, 4, 5));
    assert!((g.bounds().unwrap().max[2] - 2.0).abs() < 1e-5, "framed without the roof: {:?}", g.bounds());
    // What each part shows, and that nothing was uploaded for it.
    let color = |name: &str| {
        let id = PARTS.iter().position(|p| *p == name).unwrap() as u32;
        let item = g.items.iter().find(|i| i.model.part_ids().any(|p| p == id)).unwrap();
        item.material.as_ref().map(|m| m.color.map(|c| c.round() as i32))
    };
    assert_eq!(color("wall"), None);
    assert_eq!(color("window_1"), Some([1, 0, 0, 1]));
    assert_eq!(color("window_2"), Some([0, 0, 1, 1]), "the later node wins");
    assert_eq!(color("Front Door"), Some([0, 0, 1, 1]), "a part that was moved is found again");
    assert_eq!(g.gpu_bytes(), whole.gpu_bytes(), "all pieces draw from the file's buffers");
    // The door turned where it stands: 0.1 wide and 0.6 deep now. Nothing else moved.
    for name in ["wall", "window_1", "window_2", "Front Door"] {
        assert!(close(middle(&g, name), middle(&whole, name)), "{name}");
    }
    let door = g.items.iter().find(|i| i.model.part_ids().eq([3])).unwrap();
    let side = transform(&door.world, [0.5, -1.05, 0.6]);
    assert!(close(side, [0.2, -0.75, 0.6]), "{side:?}");
    for path in ["/no_roof", "/open", "/windows", "/door"] {
        assert_eq!(warning(&rig, path), None, "{path}");
    }

    // Each part about its own centre, wherever the house stands and however it was turned.
    rig.edit(&[
        create(
            "/away",
            "geo.transform",
            &[("translate", Value::Vec3([5.0, 0.0, 0.0])), ("rotate", Value::Vec3([0.0, 0.0, 30.0]))],
        ),
        connect("/house", "/away", 0),
        create(
            "/small",
            "geo.transform",
            &[
                ("parts", "window*".into()),
                ("uniform", Value::Float(0.5)),
                ("translate", Value::Vec3([0.0, 0.0, 1.0])),
            ],
        ),
        connect("/away", "/small", 0),
    ]);
    let (away, small) = (geo_of(&mut rig, "/away"), geo_of(&mut rig, "/small"));
    for name in ["window_1", "window_2"] {
        let [x, y, z] = middle(&away, name);
        let at = middle(&small, name);
        assert!(close(at, [x, y, z + 1.0]), "{name}: {at:?}");
    }

    // A door on its hinge, as the docs say: moved by half its width, turned, moved back.
    rig.edit(&[
        create(
            "/swing",
            "geo.transform",
            &[
                ("parts", "*Door".into()),
                ("order", "str".into()),
                ("translate", Value::Vec3([0.3, 0.0, 0.0])),
                ("rotate", Value::Vec3([0.0, 0.0, 70.0])),
            ],
        ),
        create(
            "/hinge",
            "geo.transform",
            &[("parts", "*Door".into()), ("translate", Value::Vec3([-0.3, 0.0, 0.0]))],
        ),
        connect("/house", "/swing", 0),
        connect("/swing", "/hinge", 0),
    ]);
    let g = geo_of(&mut rig, "/hinge");
    let door = g.items.iter().find(|i| i.model.part_ids().eq([3])).unwrap();
    let edge = [-0.1, -1.05, 0.6];
    assert!(close(transform(&door.world, edge), edge), "{:?}", transform(&door.world, edge));
}

#[test]
fn a_part_that_moves_is_the_same_piece_in_every_frame() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts-same");
    house(&dir);
    let mut rig = Rig::new(
        gpu,
        Some(&dir),
        &[file(), create("/t", "geo.transform", &[("parts", "*Door".into())]), connect("/house", "/t", 0)],
    );
    let models = |g: &Geo| -> Vec<Arc<Model>> { g.items.iter().map(|i| i.model.clone()).collect() };
    let first = geo_of(&mut rig, "/t");
    assert_eq!(first.items.len(), 2);
    rig.edit(&[set("/t.translate", Value::Vec3([0.0, -1.0, 0.0]))]);
    let moved = geo_of(&mut rig, "/t");
    assert_ne!(first.items[1].world, moved.items[1].world);
    assert!(models(&first).iter().zip(&models(&moved)).all(|(a, b)| Arc::ptr_eq(a, b)), "no new model");
    // Another pattern: other pieces. The whole model: the file's own again.
    rig.edit(&[set("/t.parts", "roof".into())]);
    assert!(!Arc::ptr_eq(&geo_of(&mut rig, "/t").items[1].model, &first.items[1].model));
    rig.edit(&[set("/t.parts", "*".into())]);
    let whole = geo_of(&mut rig, "/house");
    assert!(Arc::ptr_eq(&geo_of(&mut rig, "/t").items[0].model, &whole.items[0].model));
}

#[test]
fn a_name_that_is_not_there_changes_nothing_and_says_which_are() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts-none");
    house(&dir);
    let mut rig = Rig::new(
        gpu,
        Some(&dir),
        &[
            file(),
            create("/d", "geo.delete", &[("parts", "^widnow*".into())]),
            connect("/house", "/d", 0),
            create("/t", "geo.transform", &[("parts", "attic roof".into())]),
            connect("/house", "/t", 0),
        ],
    );
    assert_eq!(shown(&geo_of(&mut rig, "/d")), PARTS, "a slip of the pen does not empty the picture");
    let w = warning(&rig, "/d").unwrap();
    assert_eq!(w, "no part is called `widnow*`. The parts here: wall, window_1, window_2, Front Door, roof");
    // One word matches, the other does not.
    assert_eq!(geo_of(&mut rig, "/t").items.len(), 2);
    assert!(warning(&rig, "/t").unwrap().starts_with("no part is called `attic`. "));
    // Everything but the windows goes, and then everything; an empty pattern takes nothing.
    for (text, left) in [("^window*", &PARTS[1..3]), ("*", &[]), ("", &PARTS)] {
        rig.edit(&[set("/d.parts", text.into())]);
        assert_eq!(shown(&geo_of(&mut rig, "/d")), left, "{text}");
        assert_eq!(warning(&rig, "/d"), None, "{text}");
    }
}

#[test]
fn every_reader_of_geometry_sees_only_the_parts_that_are_left() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts-readers");
    house(&dir);
    let mut ops = vec![
        file(),
        create("/windows", "geo.delete", &[("parts", "^window*".into())]),
        connect("/house", "/windows", 0),
        create("/fine", "geo.subdivide", &[("levels", Value::Int(1))]),
        connect("/windows", "/fine", 0),
        create("/uv", "geo.uv_project", &[]),
        connect("/windows", "/uv", 0),
        create("/box", "geo.primitive", &[]),
        create("/both", "geo.merge", &[]),
        connect("/windows", "/both", 0),
        connect("/box", "/both", 1),
        create("/dots", "pts.from_geo", &[]),
        connect("/windows", "/dots", 0),
        create("/copies", "geo.from_pts", &[]),
        connect("/dots", "/copies", 0),
        connect("/windows", "/copies", 1),
        render(
            "/look",
            &[
                ("surface", "parts".into()),
                ("position", Value::Vec3([0.0, -6.0, 1.2])),
                ("target", Value::Vec3([0.0, 0.0, 1.2])),
            ],
        ),
        connect("/both", "/look", 0),
    ];
    ops.push(set("/box.size", Value::Vec3([0.3; 3])));
    let mut rig = rig(gpu, Some(&dir), &ops);
    for (path, triangles) in [("/windows", 24), ("/fine", 96), ("/uv", 24)] {
        let g = geo_of(&mut rig, path);
        assert_eq!((shown(&g), g.triangle_count()), (vec!["window_1".into(), "window_2".into()], triangles));
        assert_eq!(g.vertex_count() > 48, path == "/fine", "{path}: no vertex of the other parts");
        let b = g.bounds().unwrap();
        assert!((b.min[0] + 1.25).abs() < 1e-4 && (b.max[2] - 1.45).abs() < 1e-4, "{path}: {b:?}");
    }
    let both = geo_of(&mut rig, "/both");
    assert_eq!(both.part_names()[5], "box", "after all parts of the file");
    rig.cook("/look");
    let port = Port { node: rig.id("/look"), output: 1 };
    let data = rig.cooker.output(port).and_then(|d| d.get::<penumbra_gpu::Tex>().cloned()).unwrap();
    let ids: BTreeSet<u32> = rig.gpu.read(&data).unwrap().data.iter().map(|p| p[2].round() as u32).collect();
    assert_eq!(ids, [0, 2, 3, 6].into(), "part id + 1, the windows and the box");
    // Points on two boxes of 24 vertices.
    let deadline = Instant::now() + Duration::from_secs(20);
    let points = loop {
        rig.clock.advance(1);
        rig.cook("/dots");
        let port = Port { node: rig.id("/dots"), output: 0 };
        if let Some(p) = rig.cooker.output(port).and_then(|d| d.get::<penumbra_gpu::Points>().cloned()) {
            break p;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(points.count(), penumbra_gpu::points::Count::Known(48));
}

#[test]
fn the_parts_of_an_animated_file_turn_where_they_are_now() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts-fbx");
    let scene = fbx_reader::write::to_bytes(7400, &fbx_reader::write::animated_scene(), false);
    std::fs::write(dir.join("towers.fbx"), scene).unwrap();
    let mut rig = Rig::new(
        gpu,
        Some(&dir),
        &[
            create("/fbx", "geo.file", &[("file", "towers.fbx".into()), ("play", Value::Bool(false))]),
            create("/base", "geo.delete", &[("parts", "^base".into())]),
            create(
                "/turned",
                "geo.transform",
                &[("parts", "base".into()), ("rotate", Value::Vec3([0.0, 0.0, 180.0]))],
            ),
            connect("/fbx", "/base", 0),
            connect("/base", "/turned", 0),
        ],
    );
    let center = |g: &Geo| g.bounds().unwrap().center().map(f64::from);
    let still = geo_of(&mut rig, "/base");
    assert_eq!(shown(&still), ["base"]);
    geo_of(&mut rig, "/turned");
    // A second in, the base is half a metre higher. Its box is measured anew, its triangles stay.
    rig.edit(&[set("/fbx.time", Value::Float(1.0))]);
    let (base, turned) = (geo_of(&mut rig, "/base"), geo_of(&mut rig, "/turned"));
    let [x, y, z] = center(&still);
    assert!(close(center(&base), [x, y, z + 0.5]), "{:?}", center(&base));
    assert!(close(center(&turned), center(&base)), "{:?}", center(&turned));
    assert_eq!(base.triangle_count(), still.triangle_count());
}

/// Every part id of `geo` with its name and triangles, as `geo.info` lists them.
fn listed(geo: &Geo) -> Vec<(u32, String, usize)> {
    geo.part_info().into_iter().map(|(id, (name, n))| (id, name.to_string(), n)).collect()
}

#[test]
fn a_part_that_is_gone_keeps_its_id_from_those_after_it() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts-ids");
    house(&dir);
    let rows = |t: &str| [("text", Value::from(t)), ("format", Value::from("csv"))];
    let mut rig = Rig::new(
        gpu,
        Some(&dir),
        &[
            file(),
            create("/box", "geo.primitive", &[]),
            create("/ball", "geo.primitive", &[("shape", "sphere".into())]),
            create("/first", "geo.merge", &[]),
            connect("/house", "/first", 0),
            connect("/box", "/first", 1),
            create("/d", "geo.delete", &[("parts", "".into())]),
            connect("/first", "/d", 0),
            create("/plain", "mat.constant", &[]),
            create("/painted", "geo.assign_material", &[]),
            connect("/d", "/painted", 0),
            connect("/plain", "/painted", 1),
            create("/moved", "geo.transform", &[]),
            connect("/painted", "/moved", 0),
            create("/both", "geo.merge", &[]),
            connect("/moved", "/both", 0),
            connect("/ball", "/both", 1),
            create("/two", "table.text", &rows("tx,tz\n0,3\n9,3")),
            create("/copies", "geo.instance", &[]),
            connect("/both", "/copies", 0),
            connect("/two", "/copies", 1),
            create("/group", "physics.bodies", &[("shape", "box".into())]),
            connect("/two", "/group", 0),
            connect("/both", "/group", 1),
            create("/solver", "physics.rigid_bodies", &[]),
            connect("/group", "/solver", 0),
            create("/bodies", "geo.null", &[]),
            connect("/solver", "/bodies", 0),
        ],
    );
    geo_of(&mut rig, "/house");
    let balls = |g: &Geo| -> Vec<u32> {
        listed(g).into_iter().filter(|(_, name, _)| name == "sphere").map(|(id, ..)| id).collect()
    };
    for (pattern, gone) in [("", 0), ("box", 1), ("^box", 5), ("*", 6)] {
        rig.edit(&[set("/d.parts", pattern.into())]);
        let g = geo_of(&mut rig, "/both");
        assert_eq!((g.part_count(), balls(&g)), (7, vec![6]), "`{pattern}`");
        let empty: Vec<_> = listed(&g).into_iter().filter(|(.., n)| *n == 0).collect();
        assert_eq!(empty.len(), gone, "`{pattern}`: {empty:?}");
        assert_eq!(listed(&g)[4].1, "roof", "`{pattern}`: a part that is gone keeps its name");
        for path in ["/copies", "/bodies"] {
            let g = geo_of(&mut rig, path);
            assert_eq!((g.part_count(), balls(&g)), (14, vec![6, 13]), "`{pattern}` {path}");
            assert_eq!(listed(&g).iter().filter(|(.., n)| *n == 0).count(), 2 * gone, "`{pattern}` {path}");
        }
    }
}

#[test]
fn what_a_piece_takes_on_the_gpu_is_counted_once_and_somewhere() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts-bytes");
    house(&dir);
    let mut rig = Rig::new(
        gpu.clone(),
        Some(&dir),
        &[file(), create("/t", "geo.transform", &[("parts", "*Door".into())]), connect("/house", "/t", 0)],
    );
    let bytes = |rig: &Rig, path: &str| rig.cooker.gpu_bytes(rig.id(path)).unwrap();
    let g = geo_of(&mut rig, "/t");
    assert_eq!(bytes(&rig, "/t"), 0, "the pieces draw from the file's buffers");
    // The door alone has a height map: its finer copy is the piece's own.
    let map = penumbra_gpu::Tex::new(&gpu, 4, 4, "map").unwrap();
    let raised = penumbra_gpu::geo::Material {
        height_map: Some(map),
        height: 0.1,
        moved: true,
        ..penumbra_gpu::geo::Material::constant()
    };
    let mut items = g.items.clone();
    items[1].material = Some(Arc::new(raised));
    let door = items[1].model.clone();
    let mut r = penumbra_gpu::render::Renderer::new();
    r.relief_at_once(true);
    let (before, file) = (door.bytes(), bytes(&rig, "/house"));
    crate::geo::preview(&gpu, &mut r, &Geo { items, ..Geo::default() }, crate::geo::Preview::Geometry)
        .unwrap();
    assert!(door.bytes() > before);
    assert_eq!(bytes(&rig, "/t"), door.bytes(), "in the node that made the piece");
    assert_eq!(bytes(&rig, "/house"), file);
}

#[test]
fn a_model_baked_for_copies_counts_no_texture_of_the_file() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("parts-baked");
    let obj = "mtllib m.mtl\nv 0 0 0\nv 1 0 0\nv 0 0 1\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl wood\nf 1/1 2/2 3/3\n";
    std::fs::write(dir.join("one.obj"), obj).unwrap();
    std::fs::write(dir.join("m.mtl"), "newmtl wood\nmap_Kd wood.png\n").unwrap();
    super::write_png16(&dir.join("wood.png"));
    let mut rig = Rig::new(
        gpu,
        Some(&dir),
        &[
            create("/file", "geo.file", &[("file", "one.obj".into())]),
            create("/up", "geo.transform", &[("translate", Value::Vec3([0.0, 0.0, 1.0]))]),
            connect("/file", "/up", 0),
            create("/one", "pts.generate", &[("rows", Value::Int(1)), ("cols", Value::Int(1))]),
            create("/copies", "geo.from_pts", &[("mode", "copies".into())]),
            connect("/one", "/copies", 0),
            connect("/up", "/copies", 1),
        ],
    );
    let file = geo_of(&mut rig, "/file").items[0].model.clone();
    let item = geo_of(&mut rig, "/copies").items[0].clone();
    assert!(!Arc::ptr_eq(&file, &item.model));
    let textures = file.bytes() - file.own_bytes();
    assert!(textures > 0);
    let places = item.instances.unwrap().position.bytes();
    let counted = rig.cooker.gpu_bytes(rig.id("/copies")).unwrap();
    assert_eq!(counted, places + item.model.own_bytes(), "{textures} bytes are the file's");
}
