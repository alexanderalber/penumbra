//! The `map` output of `tex.mapper` on WARP: `tex.remap` driven by it gives the mapper's own picture
//! for a keystone, a mesh warp and a part of the surface; outside it is black; it keeps a fraction of
//! a pixel at 4K; nothing is made while nobody reads it, and it stands still while the warp does.

use penumbra_core::Value;
use penumbra_gpu::{FLOAT_FORMAT, Gpu, Tex};
use penumbra_graph::{Data, Op, Port};

use super::{Rig, connect, create, gpu, scratch, set};

const W: u32 = 192;
const H: u32 = 108;

/// Soft waves, different in every corner and channel, nowhere near black.
const WAVES: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { \
    return vec4f(0.3 + 0.6 * v.uv.x, 0.9 - 0.6 * v.uv.y, 0.5 + 0.3 * sin(v.uv.x * 31.0 + v.uv.y * 17.0), 1.0); }";

fn picture(source: &str, dir: &std::path::Path, w: u32, h: u32) -> Op {
    std::fs::write(dir.join("picture.wgsl"), source).unwrap();
    create(
        "/c",
        "tex.shader",
        &[
            ("file", "picture.wgsl".into()),
            ("resolution", "custom".into()),
            ("width", Value::Int(i64::from(w))),
            ("height", Value::Int(i64::from(h))),
        ],
    )
}

/// A mapper `/m` of `params` and a `tex.remap` `/r` driven by its map, black outside, both fed by `/c`.
fn warped(w: u32, h: u32, params: &[(&str, Value)]) -> Vec<Op> {
    let mut all = vec![("width", Value::Int(i64::from(w))), ("height", Value::Int(i64::from(h)))];
    all.extend(params.iter().cloned());
    vec![
        create("/m", "tex.mapper", &all),
        create("/r", "tex.remap", &[("extend", "zero".into())]),
        connect("/c", "/m", 0),
        connect("/c", "/r", 0),
        read_map(),
    ]
}

fn read_map() -> Op {
    Op::Connect { from: "/m".parse().unwrap(), output: 1, to: "/r".parse().unwrap(), input: 1 }
}

fn map_of(rig: &Rig) -> Data {
    rig.cooker.output(Port { node: rig.id("/m"), output: 1 }).unwrap().clone()
}

/// Cooks a mapper of `params` and its map, compares every pixel, and gives the share of pixels the
/// mapper left black and the picture of the map.
fn same_picture(gpu: &Gpu, name: &str, params: &[(&str, Value)]) -> (f64, penumbra_gpu::Pixels) {
    let dir = scratch(&format!("mapper-map-{name}"));
    let mut ops = vec![picture(WAVES, &dir, W, H)];
    ops.extend(warped(W, H, params));
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let remapped = rig.pixels("/r");
    let own = gpu.read(&rig.tex("/m").unwrap()).unwrap();
    let map = gpu.read(map_of(&rig).get::<Tex>().unwrap()).unwrap();
    assert_eq!((remapped.width, remapped.height), (W, H));
    let mut black = 0u32;
    let mut worst = 0.0f32;
    for y in 0..H {
        for x in 0..W {
            let (a, b, m) = (own.get(x, y).unwrap(), remapped.get(x, y).unwrap(), map.get(x, y).unwrap());
            for c in 0..3 {
                worst = worst.max((a[c] - b[c]).abs());
            }
            // The picture is nowhere black, so black is what the mapper left out.
            if a[..3] == [0.0; 3] {
                black += 1;
                assert_eq!(m, [-1.0, -1.0, 0.0, 1.0], "{name}: no position at {x}, {y}");
                assert_eq!(b[..3], [0.0; 3], "{name}: black at {x}, {y}");
            } else {
                assert_eq!(m[2..], [1.0, 1.0], "{name}: a position at {x}, {y}");
            }
        }
    }
    // A step of the texture filter's 8-bit weights is far below this.
    assert!(worst < 2e-3, "{name}: off by up to {worst}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    (f64::from(black) / f64::from(W * H), map)
}

fn keystone() -> Vec<(&'static str, Value)> {
    vec![
        ("fit", "stretch".into()),
        ("corner_tl", Value::Vec2([0.15, 0.05])),
        ("corner_tr", Value::Vec2([-0.05, 0.12])),
        ("corner_br", Value::Vec2([-0.1, -0.08])),
        ("corner_bl", Value::Vec2([0.02, -0.02])),
    ]
}

#[test]
fn remap_with_the_map_is_the_mappers_picture() {
    let Some(gpu) = gpu() else { return };
    let (black, _) = same_picture(&gpu, "keystone", &keystone());
    assert!(black > 0.1 && black < 0.5, "{black}");

    let mut mesh = keystone();
    mesh.push(("warp", "0,0 0.03,0.05 0,0\n-0.04,0 0.06,-0.05 0.03,0.02\n0,0 0,-0.06 0,0".into()));
    let (black, bent) = same_picture(&gpu, "mesh", &mesh);
    assert!(black > 0.1 && black < 0.5, "{black}");
    // The mesh really bends it: the centre shows another point than with the corners alone.
    let (_, straight) = same_picture(&gpu, "keystone", &keystone());
    let (a, b) = (bent.get(W / 2, H / 2).unwrap(), straight.get(W / 2, H / 2).unwrap());
    assert!((a[0] - b[0]).abs() > 0.03, "{a:?} {b:?}");
}

#[test]
fn the_map_of_a_region_points_into_it_and_leaves_the_bars_out() {
    let Some(gpu) = gpu() else { return };
    // A 96 x 27 pixel part of the surface fitted whole: bars above and below, a quarter each.
    let region = [0.25, 0.5, 0.5, 0.25];
    let (black, map) = same_picture(&gpu, "region", &[("region", Value::Vec4(region))]);
    assert!((black - 0.5).abs() < 0.02, "{black}");
    let (first, last) = (map.get(0, H / 4).unwrap(), map.get(W - 1, H * 3 / 4 - 1).unwrap());
    // The centres of the corner pixels, half a pixel inside the region's corners.
    let half = [0.5 * 0.5 / W as f32, 0.25 * 0.5 / (H / 2) as f32];
    for (got, want) in [
        (first[0], 0.25 + half[0]),
        (first[1], 0.5 + half[1]),
        (last[0], 0.75 - half[0]),
        (last[1], 0.75 - half[1]),
    ] {
        assert!((got - want).abs() < 5e-4, "{first:?} {last:?}");
    }
}

#[test]
fn soft_edges_and_the_grid_are_not_in_the_map() {
    let Some(gpu) = gpu() else { return };
    let plain = same_picture(&gpu, "plain", &keystone()).1;
    let dir = scratch("mapper-map-pattern");
    let mut params = keystone();
    params.push(("pattern", Value::Bool(true)));
    let mut ops = vec![picture(WAVES, &dir, W, H)];
    ops.extend(warped(W, H, &params));
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    rig.cook_until_new("/r", 0);
    let map = gpu.read(map_of(&rig).get::<Tex>().unwrap()).unwrap();
    assert_eq!(map.data, plain.data);
}

#[test]
fn the_map_keeps_a_fraction_of_a_pixel_at_4k() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mapper-map-4k");
    let (w, h, d) = (3840u32, 8u32, 0.37f32);
    // Each pixel holds its column, offset and scaled so that half floats hold it to 1/32 near the
    // right edge, where the steps of a half-float map would be widest.
    let ruler = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { \
        return vec4f((floor(v.pos.x) - 3808.0) / 32.0, 0.0, 0.0, 1.0); }";
    let corner = Value::Vec2([-f64::from(d) / f64::from(w), 0.0]);
    let mut params = vec![("fit", "stretch".into())];
    params.extend(crate::tex::mapper::CORNERS.map(|c| (c, corner.clone())));
    let mut ops = vec![picture(ruler, &dir, w, h)];
    ops.extend(warped(w, h, &params));
    let mut rig = Rig::new(gpu, Some(&dir), &ops);
    let px = rig.pixels("/r");
    assert_eq!(map_of(&rig).get::<Tex>().unwrap().format(), FLOAT_FORMAT);
    let worst = (3808..w - 1)
        .map(|x| (px.get(x, h / 2).unwrap()[0] * 32.0 + 3808.0 - x as f32 - d).abs())
        .fold(0.0f32, f32::max);
    // Half floats near 1 are two of these pixels apart.
    assert!(worst < 0.04, "{worst} px");
}

#[test]
fn the_map_is_made_only_while_read_and_rests_with_the_warp() {
    let Some(gpu) = gpu() else { return };
    let size = [("width", Value::Int(64)), ("height", Value::Int(32))];
    let mut ops = vec![create("/c", "tex.constant", &size)];
    ops.extend(warped(64, 32, &keystone()));
    // Not read yet.
    ops.pop();
    let mut rig = Rig::new(gpu, None, &ops);
    let bytes = |rig: &Rig| rig.cooker.status(rig.id("/m")).unwrap().gpu_bytes;
    rig.cook("/m");
    assert!(map_of(&rig).is_skipped());
    let unread = bytes(&rig);

    // One root per pass: a pass of `/m` alone reads no map.
    let step = |rig: &mut Rig, op: Op, root: &str| {
        rig.edit(&[op]);
        rig.clock.advance(1);
        rig.cook(root);
    };
    step(&mut rig, read_map(), "/r");
    let first = map_of(&rig);
    assert!(!first.is_skipped());
    let map_bytes = 64 * 32 * 16;
    assert!(bytes(&rig) >= unread + map_bytes, "{} {unread}", bytes(&rig));

    // A new picture at the input: `out` is drawn again, the map is the same one.
    let before = rig.tex("/m").unwrap();
    step(&mut rig, set("/c.color", Value::Vec4([0.5, 0.1, 0.1, 1.0])), "/r");
    assert!(!rig.tex("/m").unwrap().same(&before));
    assert!(map_of(&rig).same(&first));
    // A corner moves: another map.
    step(&mut rig, set("/m.corner_tl", Value::Vec2([0.2, 0.2])), "/r");
    let moved = map_of(&rig);
    assert!(!moved.is_skipped() && !moved.same(&first));

    step(&mut rig, Op::Disconnect { to: "/r".parse().unwrap(), input: 1 }, "/m");
    step(&mut rig, set("/c.color", Value::Vec4([0.1, 0.5, 0.1, 1.0])), "/m");
    assert!(map_of(&rig).is_skipped());
    // What may be left beyond the first cook: two more textures `out` takes turns with.
    assert!(bytes(&rig) <= unread + 2 * 64 * 32 * 8, "{} {unread}", bytes(&rig));
}
