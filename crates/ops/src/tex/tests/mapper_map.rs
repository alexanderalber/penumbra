//! The `map` output of `tex.mapper` on WARP: `tex.remap` driven by it gives the mapper's own picture
//! for a keystone, a mesh warp and a part of the surface; outside it is black; content of another size
//! than the map keeps a clean edge with `resolution` map; it keeps a fraction of a pixel at 4K;
//! nothing is made while nobody reads it, and it stands still while the warp does.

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

/// A remap of content two thirds the size of the map, its `resolution` as given, beside the
/// mapper's own picture: how many pixels are off, and how many are empty.
fn small_content(gpu: &Gpu, resolution: &str, extend: &str) -> (penumbra_gpu::Pixels, u32, u32) {
    let dir = scratch(&format!("mapper-map-small-{resolution}-{extend}"));
    let mut ops = vec![picture(WAVES, &dir, W * 2 / 3, H * 2 / 3)];
    ops.extend(warped(W, H, &keystone()));
    ops.extend([set("/r.resolution", resolution.into()), set("/r.extend", extend.into())]);
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let remapped = rig.pixels("/r");
    let own = gpu.read(&rig.tex("/m").unwrap()).unwrap();
    let (mut off, mut empty) = (0, 0);
    for y in 0..remapped.height {
        for x in 0..remapped.width {
            // The pixel of the mapper's picture under the middle of this one.
            let at = |v: u32, of: u32, size: u32| (2 * v + 1) * size / (2 * of);
            let a = own.get(at(x, remapped.width, W), at(y, remapped.height, H)).unwrap();
            let b = remapped.get(x, y).unwrap();
            off += u32::from((0..3).any(|c| (a[c] - b[c]).abs() > 2e-3));
            if a[..3] == [0.0; 3] {
                empty += u32::from(b == [0.0; 4]);
            }
        }
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    (remapped, off, empty)
}

#[test]
fn content_of_another_size_keeps_a_clean_edge_with_the_maps_resolution() {
    let Some(gpu) = gpu() else { return };
    for extend in ["hold", "zero", "repeat", "mirror"] {
        let (px, off, empty) = small_content(&gpu, "map", extend);
        assert_eq!((px.width, px.height), (W, H));
        // `repeat` and `mirror` also show the other side of the content in its outermost half pixel.
        if matches!(extend, "hold" | "zero") {
            assert_eq!(off, 0, "{extend}: every pixel is the mapper's");
        }
        assert!(empty > W * H / 10, "{extend}: empty pixels are transparent: {empty}");
    }
}

#[test]
fn a_remap_is_as_large_as_its_content_unless_told_otherwise() {
    let Some(gpu) = gpu() else { return };
    let (px, off, _) = small_content(&gpu, "in", "zero");
    assert_eq!((px.width, px.height), (W * 2 / 3, H * 2 / 3));
    // The map scaled to the content blends positions with -1 along the edge.
    assert!(off > 0);
}

#[test]
fn a_remap_of_the_maps_resolution_without_a_map_says_so() {
    let Some(gpu) = gpu() else { return };
    let mut ops = vec![create("/c", "tex.constant", &[])];
    ops.extend(warped(64, 32, &keystone()));
    ops.pop();
    ops.push(set("/r.resolution", "map".into()));
    let mut rig = Rig::new(gpu, None, &ops);
    rig.cook("/r");
    let status = format!("{:?}", rig.cooker.status(rig.id("/r")).unwrap());
    assert!(status.contains("connect a map"), "{status}");
}

#[test]
fn a_remap_of_the_maps_resolution_names_a_map_that_gives_nothing() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        create("/c", "tex.constant", &[]),
        create("/broken", "tex.blur", &[]),
        create("/r", "tex.remap", &[("resolution", "map".into())]),
        connect("/c", "/r", 0),
        connect("/broken", "/r", 1),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    for _ in 0..3 {
        rig.cook("/r");
    }
    let status = format!("{:?}", rig.cooker.status(rig.id("/r")).unwrap());
    assert!(status.contains("the node wired to `map` gives no picture"), "{status}");
}

/// The projector asks the mapper for its own size through the map, and the remap, which has no size
/// of its own, follows the mapper.
#[test]
fn optimize_sizes_the_mapper_and_the_remap_follows() {
    let Some(gpu) = gpu() else { return };
    let small = [("width", Value::Int(640)), ("height", Value::Int(360))];
    let mut ops = vec![create("/c", "tex.constant", &small)];
    ops.extend(warped(960, 540, &keystone()));
    ops.extend([
        set("/r.resolution", "map".into()),
        create("/p", crate::out::PROJECTOR, &[]),
        connect("/r", "/p", 0),
    ]);
    let mut rig = Rig::new(gpu, None, &ops);
    let analyze = |rig: &Rig| {
        crate::res::analyze(&crate::res::Scene {
            net: &rig.net,
            types: &rig.types,
            cooker: &rig.cooker,
            board: None,
            max_side: 16384,
        })
    };
    let of = |report: &crate::res::Report, path: &str| {
        report.nodes.iter().find(|n| n.path == path).unwrap_or_else(|| panic!("{path}: {report:?}")).clone()
    };
    rig.cook_until_new("/r", 0);
    let before = analyze(&rig);
    let remap = of(&before, "/r");
    assert_eq!((remap.size, remap.sets_size, remap.suggested), (Some([960, 540]), false, None));
    assert_eq!(remap.verdict, crate::res::Verdict::Coarse);
    assert_eq!(of(&before, "/m").needed, [1920, 1080]);
    assert_eq!(of(&before, "/m").suggested, Some([1920, 1080]));

    let edits = before.optimize_ops(&rig.net, None);
    let version = rig.version("/r");
    rig.edit(&edits);
    rig.clock.advance(1);
    rig.cook_until_new("/r", version);
    let after = analyze(&rig);
    for path in ["/r", "/m"] {
        let n = of(&after, path);
        assert_eq!((n.size, n.verdict), (Some([1920, 1080]), crate::res::Verdict::Ok), "{path}");
    }
    assert_ne!(of(&after, "/c").verdict, crate::res::Verdict::Coarse);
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
