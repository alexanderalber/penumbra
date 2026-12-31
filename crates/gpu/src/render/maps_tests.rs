//! The maps of the lit materials beside the height map, on WARP: a map of one value is the param at
//! that value, and a normal map shades as a surface really tilted that way.

use std::sync::Arc;

use super::relief_tests::{
    SIDE, along, centre, draw, front_view, item, lights, lit, look, matte, near, plane, ramp, scaled, turned,
    upload,
};
use super::*;
use crate::Pixels;
use crate::environment::EnvironmentMaps;
use crate::geo::{IDENTITY, Instances, mul};

type V3 = [f64; 3];

fn pbr() -> Material {
    Material { shading: Shading::Pbr, color: [0.8, 0.5, 0.3, 1.0], ..Material::constant() }
}

/// A picture of one value.
fn plain(gpu: &Gpu, c: [f32; 3]) -> Tex {
    upload(gpu, (8, 8), |_, _| [c[0], c[1], c[2], 1.0])
}

/// [`lights`], ambient light and a room that is brighter above.
fn full(gpu: &Gpu) -> Vec<Light> {
    let room = upload(gpu, (32, 16), |_, v| [1.0 - 0.8 * v, 0.7 - 0.5 * v, 0.5, 1.0]);
    let maps = Arc::new(EnvironmentMaps::bake(gpu, &room, 32).unwrap());
    let environment = Light {
        kind: LightKind::Environment,
        environment: Some(Environment { maps, turn: 0.0 }),
        ..Light::ambient([0.5; 3])
    };
    let mut all = lights();
    all.extend([Light::ambient([0.2, 0.3, 0.4]), environment]);
    all
}

fn no_errors(gpu: &Gpu) {
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// The largest difference between two pictures.
fn apart(a: &Pixels, b: &Pixels) -> f32 {
    a.data.iter().flatten().zip(b.data.iter().flatten()).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

#[test]
fn a_map_of_one_value_is_the_param_at_that_value() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let world = turned(20.0, 30.0);
    let shot = |m: Material, l: &[Light]| draw(&gpu, item(&model, world, m), &look(), &front_view(), l);
    let all = full(&gpu);
    // Params that would show if a map did not take their place.
    let odd = Material { roughness: 0.9, metallic: 0.1, emit: [0.3, 0.0, 0.0], ..pbr() };
    for v in [0.0f32, 0.25, 0.6, 1.0] {
        let map = Some(plain(&gpu, [1.0 - v, v, 1.0 - v]));
        let got = shot(Material { roughness_map: map, ..odd.clone() }, &all);
        let want = shot(Material { roughness: v, ..odd.clone() }, &all);
        assert!(apart(&got, &want) < 1e-3, "roughness {v}: {}", apart(&got, &want));
        let map = Some(plain(&gpu, [1.0 - v, 1.0 - v, v]));
        let got = shot(Material { metallic_map: map, ..odd.clone() }, &all);
        let want = shot(Material { metallic: v, ..odd.clone() }, &all);
        assert!(apart(&got, &want) < 1e-3, "metallic {v}: {}", apart(&got, &want));
        for m in [odd.clone(), Material { emit: [0.3, 0.0, 0.0], ..matte() }] {
            // Beyond 1 too.
            let c = [v * 4.0, 0.5, v];
            let got = shot(Material { emit_map: Some(plain(&gpu, c)), ..m.clone() }, &all);
            let want = shot(Material { emit: c, ..m }, &all);
            assert!(apart(&got, &want) < 2e-3, "emit {v}: {}", apart(&got, &want));
        }
    }
    // Different values do differ.
    let (a, b) = (Material { roughness: 0.25, ..odd.clone() }, Material { roughness: 0.6, ..odd.clone() });
    let d = apart(&shot(a, &all), &shot(b, &all));
    assert!(d > 0.01, "{d}");
    let (a, b) = (Material { metallic: 0.25, ..odd.clone() }, Material { metallic: 0.6, ..odd });
    assert!(apart(&shot(a, &all), &shot(b, &all)) > 0.02);
    no_errors(&gpu);
}

#[test]
fn occlusion_dims_light_from_all_around_and_no_other() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let shot = |m: Material, l: &[Light]| {
        centre(&draw(&gpu, item(&model, turned(20.0, 30.0), m), &look(), &front_view(), l))
    };
    let map = Some(plain(&gpu, [0.25, 1.0, 1.0]));
    for m in [pbr(), Material { specular: [0.5; 3], shininess: 8.0, ..matte() }] {
        let dimmed = Material { occlusion_map: map.clone(), ..m.clone() };
        assert_eq!(shot(m.clone(), &lights()), shot(dimmed.clone(), &lights()), "direct light stays");
        for around in &full(&gpu)[3..] {
            let (a, b) = (
                shot(m.clone(), std::slice::from_ref(around)),
                shot(dimmed.clone(), std::slice::from_ref(around)),
            );
            for k in 0..3 {
                assert!(a[k] > 0.02 && (a[k] * 0.25 - b[k]).abs() < 1e-3, "{:?}: {a:?}, {b:?}", around.kind);
            }
        }
    }
    no_errors(&gpu);
}

#[test]
fn occlusion_from_a_map_and_the_renders_own_multiply() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let mesh = penumbra_mesh::prim::cuboid([0.4; 3]).unwrap();
    let cube = Arc::new(crate::geo::Model::upload(&gpu, mesh, "box").unwrap().0);
    let wall = plane(&gpu, |uv| uv);
    let ambient = [Light::ambient([1.0; 3])];
    let ao = Look { ao: Some(Ao { radius: 0.5, strength: 1.0 }), ..look() };
    let shot = |m: Material, look: &Look| {
        let color = Tex::new(&gpu, SIDE, SIDE, "colour").unwrap();
        let geo = Geo {
            items: vec![item(&cube, turned(0.0, 30.0), m.clone()), item(&wall, IDENTITY, m)],
            ..Geo::default()
        };
        Renderer::new().render(&gpu, &geo, &ambient, &front_view(), look, None, &color, None).unwrap();
        gpu.read(&color).unwrap()
    };
    let map = Some(plain(&gpu, [0.5, 1.0, 1.0]));
    let (own, both) = (shot(matte(), &ao), shot(Material { occlusion_map: map, ..matte() }, &ao));
    let darkest = own.data.iter().filter(|p| p[3] > 0.5).map(|p| p[0]).fold(1.0, f32::min);
    assert!(darkest < 0.9, "the render's own occlusion shows: {darkest}");
    for (a, b) in own.data.iter().zip(&both.data) {
        assert!((a[0] * 0.5 - b[0]).abs() < 1e-3, "{a:?}, {b:?}");
    }
    no_errors(&gpu);
}

#[test]
fn one_packed_picture_serves_three_inputs() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let all = full(&gpu);
    let shot = |m: Material| draw(&gpu, item(&model, turned(20.0, 30.0), m), &look(), &front_view(), &all);
    let packed = plain(&gpu, [0.5, 0.25, 0.75]);
    let some = || Some(packed.clone());
    let got = shot(Material { occlusion_map: some(), roughness_map: some(), metallic_map: some(), ..pbr() });
    let apart_maps =
        Material { occlusion_map: Some(plain(&gpu, [0.5; 3])), roughness: 0.25, metallic: 0.75, ..pbr() };
    assert!(apart(&got, &shot(apart_maps)) < 1e-3);
    // Three greys side by side in the file, each at its own place: the maps lie as the texture does.
    let halves =
        upload(&gpu, (64, 64), |u, _| if u < 0.5 { [1.0, 0.1, 1.0, 1.0] } else { [1.0, 0.9, 0.0, 1.0] });
    let got = shot(Material { roughness_map: Some(halves.clone()), metallic_map: Some(halves), ..pbr() });
    let left = shot(Material { roughness: 0.1, metallic: 1.0, ..pbr() });
    let right = shot(Material { roughness: 0.9, metallic: 0.0, ..pbr() });
    let at = |p: &Pixels, x: u32| p.get(x, SIDE / 2).unwrap();
    assert!(near(at(&got, SIDE / 2 - 8), at(&left, SIDE / 2 - 8)));
    assert!(near(at(&got, SIDE / 2 + 8), at(&right, SIDE / 2 + 8)));
    no_errors(&gpu);
}

fn decode(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[test]
fn maps_of_numbers_count_as_the_file_has_them_and_emission_as_light() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let all = full(&gpu);
    let shot = |m: Material| draw(&gpu, item(&model, turned(20.0, 30.0), m), &look(), &front_view(), &all);
    let file = [0.5f32, 0.25, 0.75];
    // One texel has no levels to make, and half of alpha hides nothing of the values.
    for (size, a) in [((8, 8), 1.0f32), ((1, 1), 1.0), ((5, 3), 0.5)] {
        let c = file.map(|v| decode(v) * a);
        let t = upload(&gpu, size, |_, _| [c[0], c[1], c[2], a]).decoded_from_srgb();
        let some = || Some(t.clone());
        let got =
            shot(Material { occlusion_map: some(), roughness_map: some(), metallic_map: some(), ..pbr() });
        let own = Some(plain(&gpu, file));
        let want = shot(Material {
            occlusion_map: own.clone(),
            roughness_map: own.clone(),
            metallic_map: own,
            ..pbr()
        });
        assert!(apart(&got, &want) < 2e-3, "{size:?}: {}", apart(&got, &want));
        // The same picture as light, beside its own values: as it is.
        let got = shot(Material { emit_map: some(), roughness_map: some(), ..pbr() });
        let want = shot(Material { emit: c, roughness: file[1], ..pbr() });
        assert!(apart(&got, &want) < 2e-3, "{size:?}, emission: {}", apart(&got, &want));
    }
    no_errors(&gpu);
}

/// A normal map much finer than the pixels: its mean is the plain surface, also where the picture
/// came from a file.
#[test]
fn a_fine_normal_map_seen_from_afar_leans_nowhere() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| [uv[0] * 8.0, uv[1] * 8.0]);
    let shot =
        |m: Material| centre(&draw(&gpu, item(&model, IDENTITY, m), &look(), &front_view(), &lights()));
    let zigzag = upload(&gpu, (256, 256), |u, _| {
        let x = if ((u * 256.0) as u32).is_multiple_of(2) { 0.1 } else { 0.9 };
        [decode(x), decode(0.5), decode(0.8), 1.0]
    });
    let got = shot(Material { normal_map: Some(zigzag.decoded_from_srgb()), ..matte() });
    assert!(near(got, shot(matte())), "{got:?}");
    no_errors(&gpu);
}

/// The matte light on a plane of the model whose normal there is `m`, placed by `world`.
fn facing(world: &Mat4, m: V3) -> [f32; 4] {
    let a = unit(cross(m, [0.3, 0.5, 0.8])).unwrap();
    lit(along(world, a), along(world, cross(m, a)))
}

fn sum(parts: &[(f64, V3)]) -> V3 {
    std::array::from_fn(|k| parts.iter().map(|(f, v)| f * v[k]).sum())
}

/// The texel of direction `t`.
fn texel(t: V3) -> [f32; 3] {
    unit(t).unwrap().map(|v| (v * 0.5 + 0.5) as f32)
}

/// The plane's normal, and the picture's right and up on it.
const OUT: V3 = [0.0, -1.0, 0.0];
const RIGHT: V3 = [1.0, 0.0, 0.0];
const UP: V3 = [0.0, 0.0, 1.0];

type Uv = fn([f32; 2]) -> [f32; 2];

/// Texture coordinates, and where the picture's right and up then lie on the plane.
fn layouts() -> [(&'static str, Uv, V3, V3); 5] {
    let neg = |v: V3| v.map(|x| -x);
    [
        ("straight", |uv| uv, RIGHT, UP),
        ("mirrored across", |[u, v]| [1.0 - u, v], neg(RIGHT), UP),
        ("mirrored down", |[u, v]| [u, 1.0 - v], RIGHT, neg(UP)),
        ("a quarter turn", |[u, v]| [v, 1.0 - u], neg(UP), RIGHT),
        ("stretched, far from 0", |[u, v]| [u / 3.0 + 7.3, v * 5.0 - 4.7], RIGHT, UP),
    ]
}

fn worlds() -> [(&'static str, Mat4); 6] {
    [
        ("as it stands", IDENTITY),
        ("uneven scale", scaled(0.6, 2.5, 1.4)),
        ("mirrored", scaled(-1.0, 1.0, 1.0)),
        ("turned in the picture", turned(35.0, 0.0)),
        ("turned and scaled", mul(&turned(20.0, 25.0), &scaled(1.3, 0.7, 0.9))),
        ("seen from behind", turned(0.0, 180.0)),
    ]
}

#[test]
fn a_normal_map_shades_as_a_plane_really_tilted() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let t: V3 = [0.35, 0.25, 0.9];
    let map = plain(&gpu, texel(t));
    for (layout, uv, right, up) in layouts() {
        let model = plane(&gpu, uv);
        for (name, world) in worlds() {
            let flat = centre(&draw(&gpu, item(&model, world, matte()), &look(), &front_view(), &lights()));
            for down in [false, true] {
                let m = Material { normal_map: Some(map.clone()), normal_down: down, ..matte() };
                let got = centre(&draw(&gpu, item(&model, world, m), &look(), &front_view(), &lights()));
                let y = if down { -t[1] } else { t[1] };
                let want = facing(&world, sum(&[(t[0], right), (y, up), (t[2], OUT)]));
                assert!(near(got, want), "{layout}, {name}, down {down}: {got:?}, want {want:?}");
                assert!(!near(want, flat), "{layout}, {name}: the tilt shows");
            }
        }
    }
    no_errors(&gpu);
}

#[test]
fn the_strength_makes_a_normal_maps_slopes_steeper_or_turns_them_over() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let t: V3 = [0.35, 0.25, 0.9];
    let map = plain(&gpu, texel(t));
    let model = plane(&gpu, |uv| uv);
    let shot =
        |m: Material| centre(&draw(&gpu, item(&model, IDENTITY, m), &look(), &front_view(), &lights()));
    let with = |s: f32| shot(Material { normal_map: Some(map.clone()), normal_strength: s, ..matte() });
    for s in [0.5, 2.0, -1.0] {
        let k = f64::from(s);
        let want = facing(&IDENTITY, sum(&[(t[0] * k, RIGHT), (t[1] * k, UP), (t[2], OUT)]));
        assert!(near(with(s), want), "{s}: {:?}, want {want:?}", with(s));
        assert!(!near(with(s), with(1.0)), "{s} shows");
    }
    assert_eq!(with(0.0), shot(matte()), "flat");
    assert_eq!(with(f32::NAN), with(1.0));
    assert_eq!(with(f32::MAX), with(crate::geo::MAX_NORMAL_STRENGTH));
    no_errors(&gpu);
}

#[test]
fn a_normal_map_turns_and_scales_with_the_copies() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let one = |v: [f32; 3]| {
        let bytes: Vec<u8> = [v[0], v[1], v[2], 1.0].iter().flat_map(|f| f.to_le_bytes()).collect();
        gpu.upload_rgba32f(1, 1, &bytes, "copy").unwrap()
    };
    let (s, c) = 30f64.to_radians().sin_cos();
    let inst = Instances {
        aim: Some(one([-s as f32, c as f32, 0.0])),
        scale: Some(one([1.2, 0.5, 0.8])),
        ..Instances::of(one([0.0; 3]))
    };
    let t: V3 = [0.35, 0.25, 0.9];
    let place = scaled(0.8, 1.1, 1.3);
    let m = Material { normal_map: Some(plain(&gpu, texel(t))), ..matte() };
    let mut copies = item(&model, place, m);
    copies.instances = Some(Arc::new(inst));
    let got = centre(&draw(&gpu, copies, &look(), &front_view(), &lights()));
    let world = mul(&place, &mul(&turned(0.0, 30.0), &scaled(1.2, 0.5, 0.8)));
    let want = facing(&world, sum(&[(t[0], RIGHT), (t[1], UP), (t[2], OUT)]));
    assert!(near(got, want), "{got:?}, want {want:?}");
    no_errors(&gpu);
}

/// The normal map's directions stand on the slope of the height map, whether the surface moves or is
/// only shaded.
#[test]
fn a_normal_map_lies_on_the_relief() {
    let Some(gpu) = crate::testing::gpu() else { return };
    // Rises by 0.4 per metre to the right and by 0.24 downwards.
    let hills = ramp(&gpu, 0.5, 0.3, 0.1);
    let slopes = [0.4, -0.24];
    let t: V3 = [-0.3, 0.35, 0.88];
    let map = plain(&gpu, texel(t));
    // On the slope: right along the picture's u, up at a right angle to it, and its normal.
    let on = |right: V3, up: V3, [a, b]: [f64; 2]| {
        let r = unit(sum(&[(1.0, right), (a, OUT)])).unwrap();
        let out = unit(sum(&[(-a, right), (-b, up), (1.0, OUT)])).unwrap();
        let u = cross(out, r);
        let u = if (0..3).map(|k| u[k] * up[k]).sum::<f64>() < 0.0 { u.map(|x| -x) } else { u };
        sum(&[(t[0], r), (t[1], u), (t[2], out)])
    };
    let mirrored: Uv = |[u, v]| [1.0 - u, v];
    let cases: [(Uv, V3); 2] = [(|uv| uv, RIGHT), (mirrored, RIGHT.map(|x| -x))];
    for (uv, right) in cases {
        let model = plane(&gpu, uv);
        for (name, world) in worlds() {
            let want = facing(&world, on(right, UP, slopes));
            for moved in [false, true] {
                let m = Material { height_map: Some(hills.clone()), height: 0.8, moved, ..matte() };
                let shot = |m: Material| {
                    let color = Tex::new(&gpu, SIDE, SIDE, "colour").unwrap();
                    let geo = Geo { items: vec![item(&model, world, m)], ..Geo::default() };
                    let mut r = Renderer::new();
                    r.relief_at_once(true);
                    r.render(&gpu, &geo, &lights(), &front_view(), &look(), None, &color, None).unwrap();
                    assert!(r.only_shaded().is_none());
                    gpu.read(&color).unwrap()
                };
                let got = centre(&shot(Material { normal_map: Some(map.clone()), ..m.clone() }));
                assert!(near(got, want), "{name}, moved {moved}: {got:?}, want {want:?}");
                let relief = shot(m.clone());
                assert!(!near(centre(&relief), want), "{name}: the detail shows");
                // A flat one leaves the relief as it is.
                let flat = shot(Material { normal_map: Some(plain(&gpu, [0.5, 0.5, 1.0])), ..m });
                assert!(flat.data == relief.data, "{name}, moved {moved}");
            }
        }
    }
    no_errors(&gpu);
}

#[test]
fn a_flat_normal_map_changes_nothing() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let mesh = penumbra_mesh::prim::sphere(0.45, 24).unwrap();
    let ball = Arc::new(crate::geo::Model::upload(&gpu, mesh, "ball").unwrap().0);
    let all = full(&gpu);
    let shot =
        |m: Material| draw(&gpu, item(&ball, scaled(1.0, 0.5, 0.8), m), &look(), &front_view(), &all).data;
    let mirror = Material { roughness: 0.1, metallic: 1.0, ..pbr() };
    let plain_ball = shot(mirror.clone());
    let byte = |r: f32, g: f32| [r / 255.0, g / 255.0, 1.0];
    for c in [[0.5, 0.5, 1.0], byte(128.0, 128.0), byte(127.0, 128.0), [0.0; 3], [f32::NAN; 3]] {
        let map = plain(&gpu, c);
        assert!(shot(Material { normal_map: Some(map), ..mirror.clone() }) == plain_ball, "{c:?}");
        if c[0].is_finite() {
            let file = plain(&gpu, c.map(decode)).decoded_from_srgb();
            assert!(
                shot(Material { normal_map: Some(file), ..mirror.clone() }) == plain_ball,
                "a file's {c:?}"
            );
        }
    }
    // The next value up tilts.
    let map = Some(plain(&gpu, byte(130.0, 128.0)));
    assert!(shot(Material { normal_map: map, ..mirror }) != plain_ball);
    no_errors(&gpu);
}

#[test]
fn a_normal_map_puts_no_light_on_a_back_and_no_shadow_on_a_front() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let steep = upload(&gpu, (64, 64), |u, _| {
        let c = texel([if ((u * 16.0) as u32).is_multiple_of(2) { 0.8 } else { -0.8 }, 0.0, 0.6]);
        [c[0], c[1], c[2], 1.0]
    });
    let sun = |direction: V3, shadows: bool| {
        vec![Light { kind: LightKind::Directional, direction, shadows, ..Light::ambient([1.0; 3]) }]
    };
    let shot = |l: &[Light]| {
        let m = Material { normal_map: Some(steep.clone()), ..matte() };
        draw(&gpu, item(&model, IDENTITY, m), &Look { shadow_size: 256, ..look() }, &front_view(), l)
    };
    let front = [1.0, 0.6, 0.2];
    let most = apart(&shot(&sun(front, true)), &shot(&sun(front, false)));
    assert!(most < 0.01, "{most}");
    let behind = shot(&sun([1.0, -0.6, 0.2], false));
    assert_eq!(behind.data.iter().map(|p| p[0]).fold(0.0, f32::max), 0.0);
    no_errors(&gpu);
}

#[test]
fn hostile_values_stay_in_range() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let model = plane(&gpu, |uv| uv);
    let all = full(&gpu);
    let shot = |m: Material| draw(&gpu, item(&model, IDENTITY, m), &look(), &front_view(), &all);
    let same = |a: Material, b: Material, name: &str| {
        let d = apart(&shot(a), &shot(b));
        assert!(d < 1e-3, "{name}: {d}");
    };
    // Half floats, which nothing converts on their way to the surface.
    let with = |v: f32| {
        let rgba = [v, v, v, 1.0].map(half::f16::from_f32).repeat(64);
        let d = crate::image::Decoded { width: 8, height: 8, rgba, source: String::new() };
        Some(gpu.upload(&d, "map").unwrap())
    };
    for (v, share, open) in
        [(f32::NAN, 0.0, 1.0), (f32::INFINITY, 0.0, 1.0), (-5.0, 0.0, 0.0), (7.0, 1.0, 1.0)]
    {
        let m = Material { roughness_map: with(v), ..pbr() };
        same(m, Material { roughness: share, ..pbr() }, &format!("roughness {v}"));
        let m = Material { metallic_map: with(v), ..pbr() };
        same(m, Material { metallic: share, ..pbr() }, &format!("metallic {v}"));
        let m = Material { occlusion_map: with(v), ..pbr() };
        same(m, Material { occlusion_map: with(open), ..pbr() }, &format!("occlusion {v}"));
    }
    for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0, 1e9, 0.0] {
        for m in [pbr(), matte()] {
            let m =
                Material { normal_map: with(v), emit_map: with(v), height_map: with(v), height: 0.2, ..m };
            assert!(shot(m).data.iter().flatten().all(|c| c.is_finite()), "{v}");
        }
    }
    same(Material { emit_map: with(f32::NAN), ..pbr() }, pbr(), "emission: not a number");
    // Nothing to tell directions by.
    let bare = plane(&gpu, |_| [0.0, 0.0]);
    let on = |m: Material| draw(&gpu, item(&bare, IDENTITY, m), &look(), &front_view(), &all).data;
    let map = Some(plain(&gpu, texel([0.5, 0.2, 0.8])));
    assert!(on(pbr()) == on(Material { normal_map: map, ..pbr() }), "no texture coordinates");
    no_errors(&gpu);
}
