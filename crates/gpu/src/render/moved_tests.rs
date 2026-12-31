//! Surfaces moved by their height map, on WARP: compared with models whose vertices really lie
//! there.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use penumbra_mesh::{Mesh, prim};

use super::relief_tests::{front_view, lights, look, matte, plane, ramp, scaled, turned, upload};
use super::*;
use crate::geo::{IDENTITY, Item, mul};

const SIDE: u32 = 128;

/// The colour and the data picture.
type Shot = (crate::Pixels, crate::Pixels);

fn moved(map: &Tex, height: f32) -> Material {
    Material { height_map: Some(map.clone()), height, moved: true, ..matte() }
}

fn item(model: &Arc<Model>, world: Mat4, material: Material) -> Item {
    Item {
        model: model.clone(),
        world,
        part_offset: 0,
        material: Some(Arc::new(material)),
        instances: None,
        copy: crate::geo::CopyLook::default(),
    }
}

fn model(gpu: &Gpu, mesh: Mesh) -> Arc<Model> {
    Arc::new(Model::upload(gpu, mesh, "model").unwrap().0)
}

fn shoot(gpu: &Gpu, r: &mut Renderer, items: Vec<Item>, look: &Look, view: &View, lights: &[Light]) -> Shot {
    let color = Tex::new(gpu, SIDE, SIDE, "colour").unwrap();
    let data = Tex::new(gpu, SIDE, SIDE, "data").unwrap();
    let geo = Geo { items, ..Geo::default() };
    r.render(gpu, &geo, lights, view, look, None, &color, Some(&data)).unwrap();
    (gpu.read(&color).unwrap(), gpu.read(&data).unwrap())
}

/// Drawn with the finer copies at once.
fn draw(gpu: &Gpu, items: Vec<Item>, look: &Look, view: &View, lights: &[Light]) -> Shot {
    let mut r = Renderer::new();
    r.relief_at_once(true);
    let shot = shoot(gpu, &mut r, items, look, view, lights);
    assert!(!r.waits() && r.only_shaded().is_none());
    shot
}

/// Hills and holes from black to white that do not meet at the picture's borders.
fn noise(gpu: &Gpu) -> Tex {
    upload(gpu, (64, 64), |u, v| {
        let h = 0.5 + 0.25 * ((u * 23.0 + v * 7.0).sin() + (v * 19.0 - u * 11.0 + 1.0).cos());
        [h, h, h, 1.0]
    })
}

#[test]
fn a_ramp_moves_a_plane_to_where_a_tilted_one_lies() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    let flat = plane(&gpu, |uv| uv);
    let worlds = [
        ("as it stands", IDENTITY),
        ("uneven scale", scaled(0.6, 2.5, 1.4)),
        ("turned and scaled", mul(&turned(20.0, 25.0), &scaled(1.3, 0.7, 0.9))),
        ("seen from behind", turned(0.0, 180.0)),
    ];
    for (name, world) in worlds {
        for (height, base) in [(0.8, 0.0), (-0.8, 0.0), (0.8, 0.5)] {
            // The plane with its corners where the map puts them.
            let mut tilted = flat.mesh().clone();
            for v in &mut tilted.vertices {
                v.position[1] -= height * (v.uv[0] * 0.5 + v.uv[1] * 0.3 + 0.1 - base);
                v.normal = [0.0; 3];
            }
            let n = penumbra_mesh::face_normal(
                [0, 1, 2].map(|k| tilted.vertices[tilted.indices[k] as usize].position),
            );
            tilted.vertices.iter_mut().for_each(|v| v.normal = n);
            let real = draw(
                &gpu,
                vec![item(&model(&gpu, tilted), world, matte())],
                &look(),
                &front_view(),
                &lights(),
            );
            let m = Material { height_base: base, ..moved(&map, height) };
            let got = draw(&gpu, vec![item(&flat, world, m)], &look(), &front_view(), &lights());
            let mut compared = 0;
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let want = real.1.get(x, y).unwrap();
                    // Away from the border, where the picture's outermost texels are flat.
                    if want[2] == 0.0 || want[..2].iter().any(|c| (c - 0.5).abs() > 0.45) {
                        continue;
                    }
                    let (a, b) = (got.1.get(x, y).unwrap(), got.0.get(x, y).unwrap());
                    let name = format!("{name}, height {height}, base {base}, at {x}, {y}");
                    assert!((a[3] - want[3]).abs() < 0.01, "{name}: distance {} not {}", a[3], want[3]);
                    let c = real.0.get(x, y).unwrap();
                    assert!(b.iter().zip(c).all(|(p, q)| (p - q).abs() < 0.015), "{name}: {b:?} not {c:?}");
                    compared += 1;
                }
            }
            assert!(compared > 1000, "{name}: {compared}");
        }
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// Pixels of the background that the picture's border does not reach, slantwise either: a notch in
/// the outline is no hole.
fn holes(px: &crate::Pixels) -> usize {
    let at = |x: u32, y: u32| px.get(x, y).unwrap()[3] > 0.5;
    let mut outside = vec![false; (SIDE * SIDE) as usize];
    let mut open: Vec<(u32, u32)> =
        (0..SIDE).flat_map(|k| [(k, 0), (k, SIDE - 1), (0, k), (SIDE - 1, k)]).collect();
    while let Some((x, y)) = open.pop() {
        let slot = &mut outside[(y * SIDE + x) as usize];
        if *slot || at(x, y) {
            continue;
        }
        *slot = true;
        for (dx, dy) in (0..9).map(|k| (k % 3, k / 3)) {
            open.push(((x + dx).saturating_sub(1).min(SIDE - 1), (y + dy).saturating_sub(1).min(SIDE - 1)));
        }
    }
    (0..SIDE * SIDE).filter(|i| !at(i % SIDE, i / SIDE) && !outside[*i as usize]).count()
}

#[test]
fn solids_moved_by_noise_show_no_background_through_their_seams() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = noise(&gpu);
    let shapes = [
        ("box", prim::cuboid([0.8; 3]).unwrap()),
        ("sphere", prim::sphere(0.45, 48).unwrap()),
        ("cylinder", prim::cylinder(0.4, 0.8, 24, 1).unwrap()),
        // Seen along its plane, so its hole does not show.
        ("torus", prim::torus(0.35, 0.15, 32).unwrap()),
    ];
    for (name, mesh) in shapes {
        let solid = model(&gpu, mesh);
        for k in 0..6 {
            let roll = if name == "torus" { 5.0 } else { 17.0 * f64::from(k) + 5.0 };
            let world = turned(roll, 61.0 * f64::from(k) + 10.0);
            for height in [0.12, -0.12] {
                let items = vec![item(&solid, world, moved(&map, height))];
                let (color, data) = draw(&gpu, items, &look(), &front_view(), &lights());
                assert_eq!(holes(&color), 0, "{name}, view {k}, height {height}");
                let drawn =
                    |px: &crate::Pixels, c: usize| px.data.iter().map(|p| p[c] > 0.0).collect::<Vec<_>>();
                assert!(drawn(&color, 3) == drawn(&data, 2), "{name}: the data output has the same outline");
            }
        }
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn every_vertex_goes_as_far_as_the_brightness_says() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let flat = plane(&gpu, |uv| uv);
    let grey = |v: f32| upload(&gpu, (8, 8), |_, _| [v, v, v, 1.0]);
    let distance = |t: Tex, height: f32, base: f32| {
        let m = Material { height_base: base, ..moved(&t, height) };
        let shot = draw(&gpu, vec![item(&flat, IDENTITY, m)], &look(), &front_view(), &lights());
        shot.1.get(SIDE / 2, SIDE / 2).unwrap()[3]
    };
    let near = |got: f32, want: f32| assert!((got - want).abs() < 0.01, "{got}, want {want}");
    // The plane is 10 m away and faces the viewer.
    near(distance(grey(1.0), 0.25, 0.0), 9.75);
    near(distance(grey(1.0), -0.25, 0.0), 10.25);
    near(distance(grey(0.5), 1.0, 0.25), 9.75);
    near(distance(grey(0.0), 1.0, 0.25), 10.25);
    near(distance(grey(1000.0), 0.25, 0.0), 9.75);
    near(distance(grey(-5.0), 0.25, 0.0), 10.0);
    near(distance(grey(f32::NAN), 0.25, 0.0), 10.0);
    // Between texels the GPU makes no number of infinity.
    assert!((9.74..=10.01).contains(&distance(grey(f32::INFINITY), 0.25, 0.0)));
    near(distance(grey(0.5), 1.0, f32::NAN), 9.5);
    // A picture decoded from sRGB counts by its own greys, as in the shading.
    near(distance(grey(0.2140411).decoded_from_srgb(), 1.0, 0.0), 9.5);
    // A constant material moves too, and so does what shows something else than the material.
    let map = grey(1.0);
    for surface in [Surface::Material, Surface::Parts, Surface::Uv, Surface::Normals] {
        let m = Material { shading: Shading::Constant, ..moved(&map, 0.5) };
        let look = Look { surface, ..look() };
        let shot = draw(&gpu, vec![item(&flat, IDENTITY, m)], &look, &front_view(), &[]);
        near(shot.1.get(SIDE / 2, SIDE / 2).unwrap()[3], 9.5);
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn the_shadow_falls_from_where_the_surface_moved_to() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let white = upload(&gpu, (4, 4), |_, _| [1.0; 4]);
    let bump = plane(&gpu, |uv| uv);
    let floor = model(&gpu, prim::plane([1.9, 1.9]).unwrap());
    let sun = Light {
        kind: LightKind::Directional,
        direction: [1.0, 1.0, 0.0],
        shadows: true,
        ..Light::ambient([1.0; 3])
    };
    let look = Look { shadow_size: 512, ..look() };
    let small = |y: f64| {
        let mut m = scaled(0.3, 1.0, 0.3);
        m[1][3] = y;
        m
    };
    let shot = |stand: Item| {
        draw(
            &gpu,
            vec![item(&floor, IDENTITY, matte()), stand],
            &look,
            &front_view(),
            std::slice::from_ref(&sun),
        )
    };
    // Raised by half a metre from just above the floor, and really standing there.
    let lifted = shot(item(&bump, small(-0.1), moved(&white, 0.5)));
    let real = shot(item(&bump, small(-0.6), matte()));
    let low = shot(item(&bump, small(-0.1), matte()));
    let differing = |a: &Shot, b: &Shot| {
        a.0.data.iter().zip(&b.0.data).filter(|(p, q)| (p[0] - q[0]).abs() > 0.1).count()
    };
    assert!(differing(&low, &real) > 200, "the shadow has moved: {}", differing(&low, &real));
    assert!(differing(&lifted, &real) < 40, "{}", differing(&lifted, &real));
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// Which side of a surface is lit, and where a shadow is looked up, is a matter of how it lies after
/// it moved: a slope facing the light puts no stripes of shadow on itself, and is lit though the
/// light stands behind the plane it rose from.
#[test]
fn a_slope_is_lit_as_it_lies_after_it_moved() {
    let Some(gpu) = crate::testing::gpu() else { return };
    // One slope over the whole plane: nothing on it can shadow anything else.
    let map = ramp(&gpu, 0.8, 0.0, 0.1);
    let flat = plane(&gpu, |uv| uv);
    let shot = |direction: [f64; 3], shadows: bool| {
        let sun = Light { kind: LightKind::Directional, direction, shadows, ..Light::ambient([1.0; 3]) };
        let look = Look { shadow_size: 256, ..look() };
        draw(&gpu, vec![item(&flat, IDENTITY, moved(&map, 0.8))], &look, &front_view(), &[sun]).0
    };
    for (direction, want) in [([1.0, 0.6, 0.2], 0.88), ([1.0, -0.3, 0.0], 0.27)] {
        let (with, without) = (shot(direction, true), shot(direction, false));
        let lit = without.get(SIDE / 2, SIDE / 2).unwrap()[0];
        assert!((lit - want).abs() < 0.02, "{direction:?}: {lit}");
        let most = with.data.iter().flatten().zip(without.data.iter().flatten());
        let most = most.map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(most < 0.01, "{direction:?}: {most}");
    }
}

#[test]
fn the_bounds_hold_the_moved_surface_and_grow_only_where_it_moves() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = noise(&gpu);
    let flat = plane(&gpu, |uv| uv);
    let bounds = |i: &Item| Geo { items: vec![i.clone()], ..Geo::default() }.bounds().unwrap();
    let plain = bounds(&item(&flat, scaled(2.0, 3.0, 1.0), matte()));
    let grown = |m: Material| bounds(&item(&flat, scaled(2.0, 3.0, 1.0), m));
    let reach = |b: Bounds| -b.min[1];
    assert_eq!(reach(plain), 0.0);
    assert!((reach(grown(moved(&map, 0.5))) - 1.5).abs() < 1e-5, "in the model's units");
    assert!((reach(grown(moved(&map, -0.5))) - 1.5).abs() < 1e-5);
    let based = Material { height_base: 0.25, ..moved(&map, 0.5) };
    assert!((reach(grown(based)) - 1.125).abs() < 1e-5);
    for still in [
        Material { moved: false, ..moved(&map, 0.5) },
        Material { height: 0.0, ..moved(&map, 0.5) },
        Material { height_map: None, ..moved(&map, 0.5) },
        Material {
            wire: Some(crate::geo::Wire { width: 1.0, polygons: true, faces: Faces::Open, fill: [0.0; 4] }),
            ..moved(&map, 0.5)
        },
    ] {
        assert_eq!(grown(still), plain);
    }
    // Copies reach as far as their moved model.
    let place = crate::Tex::new_float(&gpu, 1, 1, "place").unwrap();
    let mut copies = item(&flat, IDENTITY, moved(&map, 0.5));
    copies.instances = Some(Arc::new(Instances { extent: 4.0, ..Instances::of(place.clone()) }));
    assert!((reach(bounds(&copies)) - 4.0 - (1.0f32 + 1.0 + 0.25).sqrt()).abs() < 1e-4);
    // Sprites are not moved, nor models without texture coordinates or with new vertices every frame.
    copies.instances = Some(Arc::new(Instances { face_camera: true, ..Instances::of(place) }));
    assert!(copies.moved_by().is_none());
    let bare = plane(&gpu, |_| [0.0; 2]);
    let posed = Arc::new(flat.with_vertices(&gpu, flat.mesh().vertices.clone()).unwrap());
    let split = penumbra_mesh::subdivide::subdivide(posed.mesh(), 1, None, &Default::default());
    let split = Arc::new(posed.with_mesh(&gpu, split.unwrap().unwrap()).unwrap());
    for m in [bare, posed, split] {
        assert_eq!(bounds(&item(&m, scaled(2.0, 3.0, 1.0), moved(&map, 0.5))), plain);
    }
}

#[test]
fn until_the_finer_copy_is_there_the_surface_is_shaded() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    let flat = plane(&gpu, |uv| uv);
    let mut r = Renderer::new();
    let shot = |r: &mut Renderer, m: Material| {
        shoot(&gpu, r, vec![item(&flat, IDENTITY, m)], &look(), &front_view(), &lights())
    };
    let first = shot(&mut r, moved(&map, 0.8));
    assert!(r.waits());
    let told = Arc::new(AtomicUsize::new(0));
    let count = told.clone();
    r.on_relief(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    let shaded = shot(&mut Renderer::new(), Material { moved: false, ..moved(&map, 0.8) });
    assert!(first.0.data == shaded.0.data && first.1.data == shaded.1.data, "the look without the movement");
    let start = Instant::now();
    while told.load(Ordering::SeqCst) == 0 {
        assert!(start.elapsed() < Duration::from_secs(60), "nobody told of the copy");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(r.relief_arrived());
    let second = shot(&mut r, moved(&map, 0.8));
    assert!(!r.waits() && !r.relief_arrived());
    assert!((second.1.get(SIDE / 2, SIDE / 2).unwrap()[3] - 9.6).abs() < 0.01, "10 m less 0.8 * 0.5");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// Ten thousand boxes are not split into ten thousand times the triangles of one.
#[test]
fn more_copies_than_can_be_moved_are_only_shaded() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    let flat = plane(&gpu, |uv| uv);
    let places = upload(&gpu, (100, 100), |_, _| [0.0, 0.0, 0.0, 1.0]);
    let mut many = item(&flat, IDENTITY, moved(&map, 0.8));
    many.instances = Some(Arc::new(Instances { extent: 1.0, ..Instances::of(places) }));
    let mut r = Renderer::new();
    r.relief_at_once(true);
    let shot = shoot(&gpu, &mut r, vec![many], &look(), &front_view(), &lights());
    assert!(r.only_shaded().is_some_and(|w| w.contains("copies")) && !r.waits());
    assert!((shot.1.get(SIDE / 2, SIDE / 2).unwrap()[3] - 10.0).abs() < 0.01);
}

/// `cargo test --release -p penumbra-gpu frame_time -- --ignored --nocapture`; the hardware with
/// `PENUMBRA_TEST_HARDWARE=1`.
#[test]
#[ignore = "prints timings"]
fn frame_time() {
    let hardware = std::env::var_os("PENUMBRA_TEST_HARDWARE").is_some();
    let choice = if hardware { crate::AdapterChoice::Hardware } else { crate::AdapterChoice::Software };
    let gpu = Gpu::headless(choice).unwrap();
    println!("{}", gpu.name());
    let map = upload(&gpu, (1024, 1024), |u, v| {
        let h = 0.5 + 0.25 * ((u * 40.0).sin() + (v * 50.0).cos());
        [h, h, h, 1.0]
    });
    let sun = Light {
        kind: LightKind::Directional,
        direction: [1.0, 1.0, -0.5],
        shadows: true,
        ..Light::ambient([1.0; 3])
    };
    let look = Look { shadow_size: 2048, antialias: true, ..look() };
    let color = Tex::new(&gpu, 1920, 1080, "colour").unwrap();
    let data = Tex::new(&gpu, 1920, 1080, "data").unwrap();
    let measure = |name: &str, items: Vec<Item>| {
        let geo = Geo { items, ..Geo::default() };
        let mut r = Renderer::new();
        r.relief_at_once(true);
        let mut run = |n: u32| {
            let start = Instant::now();
            let mut cpu = Duration::ZERO;
            for _ in 0..n {
                let t = Instant::now();
                r.render(
                    &gpu,
                    &geo,
                    std::slice::from_ref(&sun),
                    &front_view(),
                    &look,
                    None,
                    &color,
                    Some(&data),
                )
                .unwrap();
                cpu += t.elapsed();
            }
            gpu.read(&color).unwrap();
            (start.elapsed().as_secs_f64() * 1e3 / f64::from(n), cpu.as_secs_f64() * 1e3 / f64::from(n))
        };
        run(3);
        let (all, cpu) = run(if hardware { 200 } else { 10 });
        println!("{name}: {all:.2} ms a frame, {cpu:.3} ms of it on the CPU");
    };
    let flat = plane(&gpu, |uv| uv);
    let shading = |m: Material| Material { moved: false, ..m };
    measure("plane, no map", vec![item(&flat, IDENTITY, matte())]);
    measure("plane, shading", vec![item(&flat, IDENTITY, shading(moved(&map, 0.1)))]);
    for limit in [1 << 12, 1 << 14, 1 << 16, 1 << 18] {
        let mesh = prim::plane([1.0; 2]).unwrap();
        let limited = Arc::new(Model::upload(&gpu, mesh, "plane").unwrap().0.with_relief_of(limit));
        measure(&format!("plane, {limit} triangles"), vec![item(&limited, IDENTITY, moved(&map, 0.1))]);
    }
    for n in [10u32, 100, 1000] {
        let side = f64::from(n).sqrt().ceil() as u32;
        let grid = |m: &Material| -> Vec<Item> {
            let k = 2.0 / f64::from(side);
            (0..n)
                .map(|i| {
                    let mut w = scaled(0.9 * k, 0.9 * k, 0.9 * k);
                    w[0][3] = f64::from(i % side) * k - 1.0 + 0.5 * k;
                    w[2][3] = f64::from(i / side) * k - 1.0 + 0.5 * k;
                    item(&flat, w, m.clone())
                })
                .collect()
        };
        measure(&format!("{n} planes, no map"), grid(&matte()));
        measure(&format!("{n} planes, shading"), grid(&shading(moved(&map, 0.1))));
        measure(&format!("{n} planes, moved"), grid(&moved(&map, 0.1)));
    }
}
