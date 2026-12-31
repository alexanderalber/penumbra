//! What each copy shows of the material it shares with the others, on WARP: its tile of a sheet, its
//! opacity and its glow.

use std::sync::Arc;

use super::relief_tests::{SIDE, front_view, item, lights, look, matte, near, plane, scaled, turned, upload};
use super::*;
use crate::Pixels;
use crate::geo::{CopyLook, IDENTITY, Instances, Item, Lines, mul};

/// A colour per tile, none like another.
fn tint(tile: u32) -> [f32; 4] {
    [
        (tile % 3) as f32 * 0.5,
        (tile / 3 % 3) as f32 * 0.5,
        if tile.is_multiple_of(2) { 1.0 } else { 0.25 },
        1.0,
    ]
}

/// A sheet whose tiles are plain, each in its [`tint`].
fn sheet(gpu: &Gpu, size: (u32, u32), [columns, rows]: [u32; 2]) -> Tex {
    upload(gpu, size, |u, v| tint((v * rows as f32) as u32 * columns + (u * columns as f32) as u32))
}

/// One number per copy.
fn numbers(gpu: &Gpu, v: &[f32]) -> Option<Tex> {
    let bytes: Vec<u8> = v.iter().flat_map(|x| [*x, 0.0, 0.0, 1.0]).flat_map(f32::to_le_bytes).collect();
    Some(gpu.upload_rgba32f(v.len() as u32, 1, &bytes, "numbers").unwrap())
}

/// Copies at these places from left to right, y 0.
fn at(gpu: &Gpu, xs: &[f32]) -> Instances {
    let bytes: Vec<u8> = xs.iter().flat_map(|x| [*x, 0.0, 0.0, 1.0]).flat_map(f32::to_le_bytes).collect();
    Instances::of(gpu.upload_rgba32f(xs.len() as u32, 1, &bytes, "places").unwrap())
}

fn copies(mut item: Item, instances: Instances) -> Item {
    item.instances = Some(Arc::new(instances));
    item
}

fn shot(gpu: &Gpu, items: Vec<Item>, look: &Look, lights: &[Light]) -> (Pixels, Pixels) {
    let color = Tex::new(gpu, SIDE, SIDE, "colour").unwrap();
    let data = Tex::new(gpu, SIDE, SIDE, "data").unwrap();
    let mut r = Renderer::new();
    r.relief_at_once(true);
    let geo = Geo { items, ..Geo::default() };
    r.render(gpu, &geo, lights, &front_view(), look, None, &color, Some(&data)).unwrap();
    assert!(!r.waits());
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
    (gpu.read(&color).unwrap(), gpu.read(&data).unwrap())
}

/// The colour at x (-1 to 1) in the middle row.
fn px(p: &Pixels, x: f32) -> [f32; 4] {
    p.get(((x + 1.0) * 0.5 * SIDE as f32) as u32, SIDE / 2).unwrap()
}

#[test]
fn a_copy_shows_its_tile_and_nothing_of_the_others() {
    let Some(gpu) = crate::testing::gpu() else { return };
    // Mesa's software renderer takes the direction of anisotropic filtering from how the coordinates
    // change between neighbouring pixels, whatever derivatives textureSampleGrad gives it
    // (lp_build_sample_aniso, Mesa 26.2). Where a tile starts over they jump by a whole tile, and it
    // blurs across the border.
    if gpu.info().name.contains("llvmpipe") {
        eprintln!("skipped: llvmpipe ignores the derivatives given to an anisotropic sampler");
        return;
    }
    let smooth = Look { antialias: true, ..look() };
    // Tiles of a power of two, tiles whose borders lie inside texels of every smaller level, tiles
    // of less than a texel's worth of room, and one row only.
    for (size, grid) in [((256, 128), [4, 2]), ((175, 93), [7, 3]), ((9, 9), [3, 3]), ((500, 40), [9, 1])] {
        let texture = Some(sheet(&gpu, size, grid));
        // Texture coordinates of one repeat, of several, and of a part from below 0.
        for (scale, shift) in [(1.0, 0.0), (3.0, 0.0), (1.7, -0.6)] {
            let model = plane(&gpu, |uv| uv.map(|x| x * scale + shift));
            for tile in 0..grid[0] * grid[1] {
                let m = Material { texture: texture.clone(), sheet: grid, ..Material::constant() };
                for world in [
                    mul(&turned(10.0, 0.0), &scaled(1.8, 1.0, 1.8)),
                    turned(0.0, 85.0),
                    turned(45.0, 87.0),
                    scaled(0.1, 1.0, 0.1),
                    scaled(0.03, 1.0, 1.0),
                ] {
                    let mut one = item(&model, world, m.clone());
                    one.copy.tile = tile as i32;
                    let (color, _) = shot(&gpu, vec![one], &smooth, &[]);
                    let mut seen = 0;
                    for p in color.data.iter().filter(|p| p[3] > 0.1) {
                        let own = [p[0] / p[3], p[1] / p[3], p[2] / p[3], 1.0];
                        // Where borders lie inside texels the smaller levels are not quite exact.
                        let far = own.iter().zip(tint(tile)).any(|(a, b)| (a - b).abs() > 0.03);
                        assert!(!far, "{size:?} {grid:?} {scale} tile {tile}: {own:?}");
                        seen += 1;
                    }
                    assert!(seen > 0);
                }
            }
        }
    }
}

#[test]
fn a_tile_lies_as_the_whole_picture_would() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let picture = |u: f32, v: f32| [u, v, if u + v > 1.0 { 1.0 } else { 0.0 }, 1.0];
    let whole = upload(&gpu, (64, 64), picture);
    // The same in the third tile of four by two, the rest black.
    let tiled = upload(&gpu, (256, 128), |u, v| {
        let (x, y) = (u * 4.0, v * 2.0);
        if x as u32 == 2 && y as u32 == 1 { picture(x.fract(), y.fract()) } else { [0.0, 0.0, 0.0, 1.0] }
    });
    for world in [scaled(1.5, 1.0, 1.5), scaled(0.4, 1.0, 0.4), turned(20.0, 60.0)] {
        let a = item(&model, world, Material { texture: Some(whole.clone()), ..Material::constant() });
        let m = Material { texture: Some(tiled.clone()), sheet: [4, 2], ..Material::constant() };
        let mut b = item(&model, world, m);
        b.copy.tile = 6;
        let (a, da) = shot(&gpu, vec![a], &look(), &[]);
        let (b, db) = shot(&gpu, vec![b], &look(), &[]);
        assert_eq!(da.data, db.data, "the data output keeps the model's own texture coordinates");
        // The whole picture repeats over its border, a tile does not: the outermost pixels differ.
        let far = a.data.iter().zip(&b.data).filter(|(x, y)| !near(**x, **y)).count();
        let edge = a.data.iter().filter(|p| p[3] > 0.0).count() / 5;
        assert!(far <= edge, "{far} pixels of at most {edge} differ");
        assert!(near(px(&a, 0.05), px(&b, 0.05)), "{:?} {:?}", px(&a, 0.05), px(&b, 0.05));
    }
}

#[test]
fn copies_without_a_tile_take_one_after_the_other() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let xs = [-0.6, 0.0, 0.6];
    let m = Material { texture: Some(sheet(&gpu, (64, 32), [2, 1])), sheet: [2, 1], ..Material::constant() };
    let shows = |inst: Instances, tile: i32, material: &Material| {
        let mut one = copies(item(&model, scaled(0.4, 1.0, 1.0), material.clone()), inst);
        one.copy.tile = tile;
        // The item's own size narrows the places too.
        let (c, _) = shot(&gpu, vec![one], &look(), &[]);
        xs.map(|x| (0..2).find(|t| near(px(&c, x * 0.4 * 2.5), tint(*t))))
    };
    let wide = || at(&gpu, &xs.map(|x| x * 2.5));
    assert_eq!(shows(wide(), 0, &m), [Some(0), Some(1), Some(0)], "the third starts over");
    assert_eq!(shows(wide(), 1, &m), [Some(1), Some(0), Some(1)], "from the item's own tile on");
    assert_eq!(shows(wide(), -3, &m), [Some(1), Some(0), Some(1)], "also from below 0 on");
    let unsteady = Instances { unsteady: true, ..wide() };
    assert_eq!(shows(unsteady, 0, &m), [Some(0); 3], "a place that changes says nothing");
    // The whole part counts, and it starts over on both sides.
    let given = |v: [f32; 3]| Instances { tile: numbers(&gpu, &v), ..wide() };
    assert_eq!(shows(given([1.0, 1.9, 0.9999]), 0, &m), [Some(1), Some(1), Some(1)]);
    assert_eq!(shows(given([0.9, 7.2, -1.0]), 0, &m), [Some(0), Some(1), Some(1)]);
    assert_eq!(shows(given([-2.0, 1e30, f32::NAN]), 0, &m)[0], Some(0));
}

#[test]
fn opacity_fades_a_copy_in_every_pass() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let narrow = plane(&gpu, |uv| uv);
    let wall = || {
        let mut m = mul(&scaled(3.0, 1.0, 3.0), &IDENTITY);
        m[1][3] = 1.0;
        item(&narrow, m, Material { color: [0.4, 0.4, 0.4, 1.0], ..Material::constant() })
    };
    let m = Material { color: [1.0, 0.5, 0.0, 1.0], ..Material::constant() };
    let xs = [-1.5, 0.0, 1.5];
    let inst = Instances { opacity: numbers(&gpu, &[1.0, 0.5, 0.0]), ..at(&gpu, &xs) };
    let one = copies(item(&model, scaled(0.4, 1.0, 1.0), m.clone()), inst.clone());
    let (color, data) = shot(&gpu, vec![one.clone(), wall()], &look(), &[]);
    let got = [-0.6, 0.0, 0.6].map(|x| px(&color, x));
    let want = [[1.0, 0.5, 0.0, 1.0], [0.7, 0.45, 0.2, 1.0], [0.4, 0.4, 0.4, 1.0]];
    assert!(got.iter().zip(want).all(|(a, b)| near(*a, b)), "{got:?}");
    // The data output takes the wall where the copy is all but gone.
    let depth = [-0.6, 0.0, 0.6].map(|x| px(&data, x)[3]);
    assert!(near([depth[0], depth[1], depth[2], 0.0], [10.0, 10.0, 11.0, 0.0]), "{depth:?}");
    // The item's own opacity multiplies.
    let mut half = one.clone();
    half.copy.opacity = 0.5;
    let (color, _) = shot(&gpu, vec![half], &look(), &[]);
    let got = [-0.6, 0.0, 0.6].map(|x| px(&color, x)[3]);
    assert!(near([got[0], got[1], got[2], 0.0], [0.5, 0.25, 0.0, 0.0]), "{got:?}");
    // Parts are whole surfaces.
    let (color, _) = shot(&gpu, vec![one], &Look { surface: Surface::Parts, ..look() }, &[]);
    assert!(px(&color, 0.6)[3] > 0.99);
}

#[test]
fn a_faded_copy_lets_light_through_and_its_reflections_fade() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    // Light from the front onto a wall, a copy half way before the left half of it and one before
    // the right, seen past their edges: the camera looks along the light, so the copies are drawn
    // where their shadow falls and are left out of the picture by adding nothing.
    let sun = Light {
        kind: LightKind::Directional,
        direction: [1.0, 1.0, 0.0],
        shadows: true,
        ..Light::ambient([1.0; 3])
    };
    let mut wall = scaled(3.0, 1.0, 3.0);
    wall[1][3] = 1.0;
    let lit = |opacity: f32| {
        let inst = Instances { opacity: numbers(&gpu, &[opacity]), ..at(&gpu, &[-0.8]) };
        // Its shadow falls 1 m farther right, on the wall in plain sight.
        let caster = copies(item(&model, scaled(1.0, 1.0, 1.0), Material::constant()), inst);
        let shadows = Look { shadow_size: 512, ..look() };
        px(
            &shot(&gpu, vec![caster, item(&model, wall, matte())], &shadows, std::slice::from_ref(&sun)).0,
            0.2,
        )
    };
    let (open, half, shut) = (lit(0.0)[0], lit(0.5)[0], lit(1.0)[0]);
    assert!(open > 0.6 && shut < 0.01, "{open} {shut}");
    assert!((half - 0.5 * open).abs() < 0.02, "{half} of {open}");
    // Glass keeps its reflections, a copy that fades loses them.
    let metal = Material {
        shading: Shading::Pbr,
        color: [0.0, 0.0, 0.0, 0.5],
        roughness: 0.3,
        ..Material::constant()
    };
    let shiny = |opacity: f32| {
        let mut one = item(&model, IDENTITY, metal.clone());
        one.copy.opacity = opacity;
        px(&shot(&gpu, vec![one], &look(), &lights()).0, 0.0)
    };
    let (whole, faded) = (shiny(1.0), shiny(0.25));
    assert!(whole[2] > 0.05, "{whole:?}");
    assert!(whole.iter().zip(faded).all(|(a, b)| (a * 0.25 - b).abs() < 5e-3), "{whole:?} {faded:?}");
}

#[test]
fn glow_multiplies_the_light_a_surface_gives_off() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let xs = [-1.5, 0.0, 1.5];
    let inst = Instances { glow: numbers(&gpu, &[0.0, 1.0, 3.0]), ..at(&gpu, &xs) };
    let seen = |m: Material| {
        let mut one = copies(item(&model, scaled(0.4, 1.0, 1.0), m), inst.clone());
        one.copy.glow = 2.0;
        let (c, _) = shot(&gpu, vec![one], &look(), &[]);
        [-0.6, 0.0, 0.6].map(|x| px(&c, x)[0])
    };
    let emit = Material { emit: [0.1, 0.0, 0.0], ..matte() };
    let map = Some(upload(&gpu, (4, 4), |_, _| [0.1, 0.0, 0.0, 1.0]));
    for m in [
        emit.clone(),
        Material { shading: Shading::Pbr, ..emit.clone() },
        Material { emit_map: map, ..matte() },
    ] {
        let got = seen(m);
        assert!(got.iter().zip([0.0, 0.2, 0.6]).all(|(a, b)| (a - b).abs() < 5e-3), "{got:?}");
    }
    // A constant material gives off nothing of its own.
    let got = seen(Material { shading: Shading::Constant, ..emit });
    assert!(got.iter().all(|v| (v - 1.0).abs() < 1e-3), "{got:?}");
}

#[test]
fn every_map_of_a_sheet_takes_the_copys_tile() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let slope = |u: f32, v: f32| [0.5 + 0.3 * u, 0.5 - 0.2 * v, 0.9, 1.0];
    let glow = |u: f32, v: f32| [0.2 * u, 0.0, 0.3 * v, 1.0];
    let whole = |f: fn(f32, f32) -> [f32; 4]| Some(upload(&gpu, (64, 64), f));
    let tiled = |f: fn(f32, f32) -> [f32; 4]| {
        Some(upload(&gpu, (128, 192), move |u, v| {
            let (x, y) = (u * 2.0, v * 3.0);
            if x as u32 == 1 && y as u32 == 1 { f(x.fract(), y.fract()) } else { [0.0, 1.0, 0.0, 1.0] }
        }))
    };
    fn raised(u: f32, v: f32) -> [f32; 4] {
        let h = (1.0 - 4.0 * ((u - 0.5).powi(2) + (v - 0.4).powi(2))).max(0.0);
        [h, h, h, 1.0]
    }
    let base = Material { height: 0.4, sheet: [1, 1], ..matte() };
    for moved in [false, true] {
        let one = Material {
            moved,
            height_map: whole(raised),
            normal_map: whole(slope),
            emit_map: whole(glow),
            ..base.clone()
        };
        let many = Material {
            moved,
            height_map: tiled(raised),
            normal_map: tiled(slope),
            emit_map: tiled(glow),
            sheet: [2, 3],
            ..base.clone()
        };
        let world = mul(&turned(0.0, 40.0), &scaled(1.4, 1.0, 1.4));
        let (a, da) = shot(&gpu, vec![item(&model, world, one)], &look(), &lights());
        let mut b = item(&model, world, many);
        b.copy.tile = 3;
        let (b, db) = shot(&gpu, vec![b], &look(), &lights());
        let close = |a: &Pixels, b: &Pixels| {
            let far = a
                .data
                .iter()
                .zip(&b.data)
                .filter(|(x, y)| x.iter().zip(*y).any(|(p, q)| (p - q).abs() > 0.03));
            far.count()
        };
        let drawn = a.data.iter().filter(|p| p[3] > 0.0).count();
        assert!(drawn > 500 && close(&a, &b) < drawn / 10, "{moved}: {} of {drawn}", close(&a, &b));
        assert!(close(&da, &db) < drawn / 20, "{moved}: the surface moves alike");
    }
}

#[test]
fn a_program_gets_the_tile_the_opacity_and_the_glow() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let code = "fn pn_surface(s: PnSurfaceIn) -> PnSurface {
        var o = pn_material(s);
        o.color = o.color.gbra;
        return o;
    }";
    let program = MaterialProgram::compile(&gpu, "test", code, &[]).unwrap();
    program.prepare(&gpu, false).unwrap();
    let program = ProgramUse::new(Arc::new(program), &|_| None, Default::default(), 0.0, 0);
    let plain = Material {
        texture: Some(sheet(&gpu, (64, 32), [2, 1])),
        sheet: [2, 1],
        emit: [0.1, 0.0, 0.0],
        ..matte()
    };
    let own = Material { program: Some(program), ..plain.clone() };
    let seen = |m: Material| {
        let mut one = item(&model, IDENTITY, m);
        one.copy = CopyLook { tile: 1, opacity: 0.5, glow: 3.0 };
        px(&shot(&gpu, vec![one], &look(), &[Light::ambient([1.0; 3])]).0, 0.0)
    };
    let [r, g, b, _] = tint(1);
    let want = [(r + 0.3) * 0.5, g * 0.5, b * 0.5, 0.5];
    assert!(near(seen(plain.clone()), want), "{:?} {want:?}", seen(plain));
    let want = [(g + 0.3) * 0.5, b * 0.5, r * 0.5, 0.5];
    assert!(near(seen(own.clone()), want), "{:?} {want:?}", seen(own));
}

#[test]
fn lines_blend_opacity_along_them() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let mut mesh = penumbra_mesh::prim::plane([1.0, 1.0]).unwrap();
    // The unit quad a segment is drawn from: x 0 to 1.
    for v in &mut mesh.vertices {
        v.position[0] += 0.5;
    }
    let model = Arc::new(crate::geo::Model::upload(&gpu, mesh, "segment").unwrap().0);
    let lines = Lines { len: 2, stride: 1, closed: false, pairs: false, runs: false, limit: 2, live: false };
    let inst = Instances {
        size: 0.5,
        lines: Some(lines),
        opacity: numbers(&gpu, &[1.0, 0.0]),
        ..at(&gpu, &[-0.8, 0.8])
    };
    let one = copies(item(&model, IDENTITY, Material::constant()), inst);
    let (c, _) = shot(&gpu, vec![one], &look(), &[]);
    let got = [-0.4, 0.0, 0.4].map(|x| px(&c, x + 0.01)[3]);
    assert!(got.iter().zip([0.75, 0.5, 0.25]).all(|(a, b)| (a - b).abs() < 0.02), "{got:?}");
}

#[test]
fn a_line_shows_the_tile_of_the_point_each_segment_starts_at() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let mut mesh = penumbra_mesh::prim::plane([1.0, 1.0]).unwrap();
    for v in &mut mesh.vertices {
        v.position[0] += 0.5;
    }
    let model = Arc::new(crate::geo::Model::upload(&gpu, mesh, "segment").unwrap().0);
    let m = Material { texture: Some(sheet(&gpu, (64, 16), [4, 1])), sheet: [4, 1], ..Material::constant() };
    let shows = |pairs: bool, tile: Option<Tex>, middles: &[f32]| {
        let lines = Lines { len: 4, stride: 1, closed: false, pairs, runs: false, limit: 4, live: false };
        let places = at(&gpu, &[-0.9, -0.4, 0.1, 0.6]);
        let count = Some(if pairs { 2 } else { 4 });
        let inst = Instances { size: 0.5, lines: Some(lines), count, tile, ..places };
        let (c, _) = shot(&gpu, vec![copies(item(&model, IDENTITY, m.clone()), inst)], &look(), &[]);
        middles.iter().map(|x| (0..4).find(|t| near(px(&c, *x), tint(*t)))).collect::<Vec<_>>()
    };
    let given = || numbers(&gpu, &[3.0, 0.0, 1.0, 2.0]);
    let (three, two) = ([-0.65, -0.15, 0.35], [-0.65, 0.35]);
    assert_eq!(shows(false, given(), &three), [Some(3), Some(0), Some(1)]);
    assert_eq!(shows(true, given(), &two), [Some(3), Some(1)], "a segment of its own for every two points");
    // Without a tile: one after the other from the first segment on.
    assert_eq!(shows(false, None, &three), [Some(0), Some(1), Some(2)]);
    assert_eq!(shows(true, None, &two), [Some(0), Some(1)]);
}

#[test]
fn an_occluder_takes_no_notice_of_opacity() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let sun = Light {
        kind: LightKind::Directional,
        direction: [1.0, 1.0, 0.0],
        shadows: true,
        ..Light::ambient([0.5; 3])
    };
    let mut wall = scaled(3.0, 1.0, 3.0);
    wall[1][3] = 1.0;
    let ao = Some(Ao { radius: 1.5, strength: 1.0 });
    let look = Look { shadow_size: 256, ao, background: [0.1, 0.2, 0.3, 1.0], ..look() };
    for cover in [false, true] {
        let m = Material { shading: Shading::Occluder, cover, ..Material::constant() };
        let shoot = |own: f32, each: Option<f32>| {
            let mut one = item(&model, scaled(0.6, 1.0, 0.6), m.clone());
            one.copy.opacity = own;
            if let Some(o) = each {
                one = copies(one, Instances { opacity: numbers(&gpu, &[o]), ..at(&gpu, &[-0.4]) });
            }
            let lights = [sun.clone(), Light::ambient([0.5; 3])];
            shot(&gpu, vec![one, item(&model, wall, matte())], &look, &lights)
        };
        for faded in [0.5, 0.0] {
            let (a, b) = (shoot(1.0, None), shoot(faded, None));
            assert!(a.0.data == b.0.data && a.1.data == b.1.data, "{cover} {faded}: a copy of its own");
            let (a, b) = (shoot(1.0, Some(1.0)), shoot(1.0, Some(faded)));
            assert!(a.0.data == b.0.data && a.1.data == b.1.data, "{cover} {faded}: placed by a texture");
        }
    }
}
