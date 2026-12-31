//! What each copy shows of its material, from the three nodes that make copies: its tile of a sheet,
//! its opacity and the glow of the material's own light.

use penumbra_core::Value;
use penumbra_gpu::Geo;
use penumbra_gpu::image::encode_exr_rgba32f;
use penumbra_graph::{Op, Port};

use super::geo::{render, rig};
use super::pts::drawn;
use super::{connect, create, gpu, scratch, set};

/// `/copies` with a phong material whose sheet is red and green, under white light from all around,
/// seen by `/look` from the front.
fn scene() -> Vec<Op> {
    let side = |n: i64| Value::Int(n);
    vec![
        create("/square", "geo.primitive", &[("shape", "plane".into()), ("size", Value::Vec3([1.0; 3]))]),
        create("/sheet", "tex.image_file", &[("file", "sheet.exr".into()), ("values", "data".into())]),
        create(
            "/mat",
            "mat.phong",
            &[
                ("emit", Value::Vec4([0.0, 0.0, 0.2, 1.0])),
                ("specular", Value::Vec4([0.0, 0.0, 0.0, 1.0])),
                ("sheet_columns", side(2)),
            ],
        ),
        connect("/sheet", "/mat", 0),
        create("/dressed", "geo.assign_material", &[]),
        connect("/copies", "/dressed", 0),
        connect("/mat", "/dressed", 1),
        create("/light", "light.ambient", &[("intensity", Value::Float(1.0))]),
        render(
            "/look",
            &[
                ("width", side(120)),
                ("height", side(40)),
                ("position", Value::Vec3([0.0, -4.0, 0.0])),
                ("target", Value::Vec3([0.0; 3])),
                ("fov", Value::Float(30.0)),
                ("antialias", Value::Bool(false)),
            ],
        ),
        connect("/dressed", "/look", 0),
        connect("/light", "/look", 2),
    ]
}

/// The sheet, and the textures of three copies: places, tiles, opacities and glows.
fn pictures(dir: &std::path::Path) {
    let write = |name: &str, w: u32, h: u32, texels: &[[f32; 4]]| {
        std::fs::write(dir.join(name), encode_exr_rgba32f(w, h, texels).unwrap()).unwrap();
    };
    let (r, g) = ([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]);
    write("sheet.exr", 4, 2, &[r, r, g, g, r, r, g, g]);
    let three = |name: &str, v: [f32; 3]| write(name, 3, 1, &v.map(|x| [x, 0.0, 0.0, 1.0]));
    three("places.exr", [-1.5, 0.0, 1.5]);
    three("tiles.exr", TILES);
    three("opacities.exr", OPACITIES);
    three("glows.exr", GLOWS);
}

/// Of a sheet of two: below 0 it starts over, and a hair below a whole number is that number.
const TILES: [f32; 3] = [-1.0, 0.0, 2.9999];
const OPACITIES: [f32; 3] = [1.0, 0.5, 1.0];
const GLOWS: [f32; 3] = [1.0, 2.0, 0.0];
const WANT: [[f32; 4]; 3] = [[0.0, 1.0, 0.2, 1.0], [0.5, 0.0, 0.2, 0.5], [0.0, 1.0, 0.0, 1.0]];

/// The table of the same copies, `place` naming its column.
fn table(place: &str) -> Op {
    let row = |k: usize| format!("{},{},{},{}\n", [-1.5, 0.0, 1.5][k], TILES[k], OPACITIES[k], GLOWS[k]);
    let text = format!("{place},tile,opacity,glow\n{}{}{}", row(0), row(1), row(2));
    create("/table", "table.text", &[("format", "csv".into()), ("text", text.into())])
}

#[test]
fn points_rows_and_textures_say_what_each_copy_shows() {
    let from_points = vec![
        table("x"),
        create("/points", "pts.from_table", &[]),
        connect("/table", "/points", 0),
        create("/copies", "geo.from_pts", &[("mode", "copies".into())]),
        connect("/points", "/copies", 0),
        connect("/square", "/copies", 1),
    ];
    let from_rows = vec![
        table("tx"),
        create("/copies", "geo.instance", &[]),
        connect("/square", "/copies", 0),
        connect("/table", "/copies", 1),
    ];
    let texels = |path: &str, file: &str, input: u32| {
        [
            create(path, "tex.image_file", &[("file", file.into()), ("values", "data".into())]),
            connect(path, "/copies", input),
        ]
    };
    let mut from_textures =
        vec![create("/copies", "geo.tex_instance", &[]), connect("/square", "/copies", 0)];
    from_textures.extend(texels("/places", "places.exr", 1));
    from_textures.extend(texels("/tiles", "tiles.exr", 5));
    from_textures.extend(texels("/opacities", "opacities.exr", 6));
    from_textures.extend(texels("/glows", "glows.exr", 7));
    for copies in [from_points, from_rows, from_textures] {
        let Some(gpu) = gpu() else { return };
        let dir = scratch("copies");
        pictures(&dir);
        // All nodes, then the wires: each part names nodes of the other.
        let (makes, wires): (Vec<_>, Vec<_>) =
            scene().into_iter().chain(copies).partition(|op| matches!(op, Op::Create { .. }));
        let ops: Vec<Op> = makes.into_iter().chain(wires).collect();
        let mut rig = rig(gpu, Some(&dir), &ops);
        let px = drawn(&mut rig, "/look");
        for (x, want) in [32, 60, 88].into_iter().zip(WANT) {
            let got = px.get(x, 20).unwrap();
            assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.02), "at {x}: {got:?} not {want:?}");
        }
        assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
    }
}

#[test]
fn particles_show_the_first_tile_until_they_are_given_one() {
    let Some(gpu) = gpu() else { return };
    let ops = vec![
        create("/one", "pts.generate", &[("rows", Value::Int(2)), ("cols", Value::Int(2))]),
        create("/born", "pts.particles", &[("rate", Value::Float(1000.0))]),
        connect("/one", "/born", 0),
        create("/tile", "pts.random", &[("attribute", "tile".into()), ("max", Value::Vec4([4.0; 4]))]),
        connect("/born", "/tile", 0),
        create("/sprites", "geo.from_pts", &[]),
        connect("/born", "/sprites", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    let looks = |rig: &mut super::Rig, given: bool| {
        for _ in 0..400 {
            rig.cook("/sprites");
            let port = Port { node: rig.id("/sprites"), output: 0 };
            let item =
                rig.cooker.output(port).and_then(|d| d.get::<Geo>()).and_then(|g| g.items.first().cloned());
            if let Some(i) = item.and_then(|i| i.instances)
                && i.tile.is_some() == given
            {
                return Some((i.unsteady, i.tile.is_some()));
            }
            rig.clock.advance(1);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        None
    };
    assert_eq!(looks(&mut rig, false), Some((true, false)), "their place in the list says nothing");
    rig.edit(&[connect("/tile", "/sprites", 0), set("/tile.seed", Value::Int(3))]);
    assert_eq!(looks(&mut rig, true), Some((true, true)));
}

#[test]
fn points_that_stay_in_their_place_take_the_tiles_one_by_one() {
    let Some(gpu) = gpu() else { return };
    let text = "x,id\n-1.5,7\n0.0,8\n1.5,9\n";
    let ops = vec![
        create("/table", "table.text", &[("format", "csv".into()), ("text", text.into())]),
        create("/points", "pts.from_table", &[]),
        connect("/table", "/points", 0),
        create("/sprites", "geo.from_pts", &[]),
        connect("/points", "/sprites", 0),
    ];
    let mut rig = rig(gpu, None, &ops);
    rig.cook("/sprites");
    let port = Port { node: rig.id("/sprites"), output: 0 };
    let geo = rig.cooker.output(port).and_then(|d| d.get::<Geo>().cloned()).unwrap();
    assert!(!geo.items[0].instances.as_ref().unwrap().unsteady, "an `id` alone moves nothing in the list");
}
