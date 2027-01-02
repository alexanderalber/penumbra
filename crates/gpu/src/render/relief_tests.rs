//! Height maps on built-in materials, on WARP: a plane with a ramp on it shades as the plane really
//! tilted that way.

use std::sync::Arc;

use super::*;
use crate::geo::{IDENTITY, Instances, Item, Model, mul};

pub(super) const SIDE: u32 = 64;

/// Seen along +y from y = -10: x right, z up, 2 m across.
pub(super) fn front_view() -> View {
    let clip = [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.05, 0.0, 0.5], [0.0, 0.0, 0.0, 1.0]];
    View {
        clip_from_world: clip,
        view_z: [0.0, 1.0, 0.0, 10.0],
        eye: [0.0, -10.0, 0.0],
        parallel: true,
        sprites_to_eye: false,
    }
}

pub(super) fn look() -> Look {
    Look {
        surface: Surface::Material,
        shade_all: false,
        background: [0.0; 4],
        cull: false,
        antialias: false,
        overlay: None,
        shadow_size: 0,
        ao: None,
    }
}

/// Three lights whose colours tell the three axes apart, from the viewer's side.
pub(super) fn lights() -> Vec<Light> {
    let sun = |direction: [f64; 3], color: [f32; 3]| Light {
        kind: LightKind::Directional,
        direction,
        ..Light::ambient(color)
    };
    vec![
        sun([1.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        sun([0.0, 1.0, 1.0], [0.0, 1.0, 0.0]),
        sun([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ]
}

/// A plane of four corners 1 m wide and high, facing -y, its uvs run through `uv`.
pub(super) fn plane(gpu: &Gpu, uv: impl Fn([f32; 2]) -> [f32; 2]) -> Arc<Model> {
    let mut mesh = penumbra_mesh::prim::plane([1.0, 1.0]).unwrap();
    for v in &mut mesh.vertices {
        v.uv = uv(v.uv);
    }
    assert_eq!(mesh.vertices.len(), 4);
    Arc::new(Model::upload(gpu, mesh, "plane").unwrap().0)
}

pub(super) fn upload(gpu: &Gpu, size: (u32, u32), pixel: impl Fn(f32, f32) -> [f32; 4]) -> Tex {
    let mut bytes = Vec::new();
    for y in 0..size.1 {
        for x in 0..size.0 {
            let at = ((x as f32 + 0.5) / size.0 as f32, (y as f32 + 0.5) / size.1 as f32);
            bytes.extend(pixel(at.0, at.1).iter().flat_map(|v| v.to_le_bytes()));
        }
    }
    gpu.upload_rgba32f(size.0, size.1, &bytes, "height").unwrap()
}

/// Brightness `u * a + v * b + c` over the picture.
pub(super) fn ramp(gpu: &Gpu, a: f32, b: f32, c: f32) -> Tex {
    upload(gpu, (32, 32), |u, v| {
        let h = u * a + v * b + c;
        [h, h, h, 1.0]
    })
}

pub(super) fn matte() -> Material {
    Material { shading: Shading::Phong, ..Material::constant() }
}

fn raised(map: &Tex, height: f32) -> Material {
    Material { height_map: Some(map.clone()), height, ..matte() }
}

pub(super) fn item(model: &Arc<Model>, world: Mat4, material: Material) -> Item {
    Item {
        model: model.clone(),
        world,
        part_offset: 0,
        material: Some(Arc::new(material)),
        instances: None,
        copy: crate::geo::CopyLook::default(),
    }
}

pub(super) fn draw(gpu: &Gpu, item: Item, look: &Look, view: &View, lights: &[Light]) -> crate::Pixels {
    let color = Tex::new(gpu, SIDE, SIDE, "colour").unwrap();
    let geo = Geo { items: vec![item], ..Geo::default() };
    Renderer::new().render(gpu, &geo, lights, view, look, None, &color, None).unwrap();
    gpu.read(&color).unwrap()
}

pub(super) fn centre(px: &crate::Pixels) -> [f32; 4] {
    px.get(SIDE / 2, SIDE / 2).unwrap()
}

pub(super) fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

/// The matte light on a surface through the points `p`, `p + a` and `p + b`, on the side facing
/// the viewer at -y.
pub(super) fn lit(a: [f64; 3], b: [f64; 3]) -> [f32; 4] {
    let n = unit(cross(a, b)).unwrap();
    let n = if n[1] > 0.0 { n.map(|x| -x) } else { n };
    let mut out = [0.0, 0.0, 0.0, 1.0];
    for l in lights() {
        let d = unit(l.direction).unwrap();
        let k = -(n[0] * d[0] + n[1] * d[1] + n[2] * d[2]).min(0.0);
        for (o, c) in out.iter_mut().zip(l.color) {
            *o += c * k as f32;
        }
    }
    out
}

pub(super) fn scaled(x: f64, y: f64, z: f64) -> Mat4 {
    [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, z, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

/// Turned about y (in the picture), then about z.
pub(super) fn turned(roll: f64, yaw: f64) -> Mat4 {
    let (s, c) = roll.to_radians().sin_cos();
    let about_y = [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0], [0.0, 0.0, 0.0, 1.0]];
    let (s, c) = yaw.to_radians().sin_cos();
    let about_z = [[c, -s, 0.0, 0.0], [s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    mul(&about_z, &about_y)
}

pub(super) fn along(m: &Mat4, v: [f64; 3]) -> [f64; 3] {
    let row = |r: &[f64; 4]| r[0] * v[0] + r[1] * v[1] + r[2] * v[2];
    [row(&m[0]), row(&m[1]), row(&m[2])]
}

#[test]
fn a_ramp_shades_as_a_plane_really_tilted() {
    let Some(gpu) = crate::testing::gpu() else { return };
    // Brighter to the right by 0.5 and to the bottom by 0.3, over 1 m: white stands out to -y.
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    let right = |height: f64| [1.0, -0.5 * height, 0.0];
    let down = |height: f64| [0.0, -0.3 * height, -1.0];
    let straight = plane(&gpu, |uv| uv);
    let flat = centre(&draw(&gpu, item(&straight, IDENTITY, matte()), &look(), &front_view(), &lights()));
    let worlds = [
        ("as it stands", IDENTITY),
        ("uneven scale", scaled(0.6, 2.5, 1.4)),
        ("mirrored", scaled(-1.0, 1.0, 1.0)),
        ("turned in the picture", turned(35.0, 0.0)),
        ("turned and scaled", mul(&turned(20.0, 25.0), &scaled(1.3, 0.7, 0.9))),
        ("seen from behind", turned(0.0, 180.0)),
    ];
    for (name, world) in worlds {
        for height in [0.8, -0.8] {
            let px = draw(
                &gpu,
                item(&straight, world, raised(&map, height as f32)),
                &look(),
                &front_view(),
                &lights(),
            );
            let want = lit(along(&world, right(height)), along(&world, down(height)));
            let got = centre(&px);
            assert!(near(got, want), "{name}, height {height}: {got:?}, want {want:?}");
            assert!(!near(want, flat), "{name}: the tilt shows");
        }
    }
    // Light from the left (red) falls on a slope that rises to the right.
    let px = draw(&gpu, item(&straight, IDENTITY, raised(&map, 0.8)), &look(), &front_view(), &lights());
    assert!(centre(&px)[0] > flat[0] + 0.05, "{:?} against {flat:?}", centre(&px));
    // Pbr sees the same slope: as rough as can be, its red light changes the same way.
    let pbr = |m: Material| Material { shading: Shading::Pbr, roughness: 1.0, ..m };
    let a = centre(&draw(&gpu, item(&straight, IDENTITY, pbr(matte())), &look(), &front_view(), &lights()));
    let b = centre(&draw(
        &gpu,
        item(&straight, IDENTITY, pbr(raised(&map, 0.8))),
        &look(),
        &front_view(),
        &lights(),
    ));
    assert!(b[0] > a[0] + 0.05, "{b:?} against {a:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn uvs_mirrored_or_turned_turn_the_slope_with_the_picture() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    type Uv = fn([f32; 2]) -> [f32; 2];
    let cases: [(&str, Uv, [f64; 2]); 4] = [
        // The rise per metre to the right and downwards.
        ("mirrored across", |[u, v]| [1.0 - u, v], [-0.5, 0.3]),
        ("mirrored down", |[u, v]| [u, 1.0 - v], [0.5, -0.3]),
        ("a quarter turn", |[u, v]| [v, 1.0 - u], [-0.3, 0.5]),
        ("a third of the picture, far from 0", |[u, v]| [u / 3.0 + 7.3, v / 3.0 - 4.7], [0.5 / 3.0, 0.1]),
    ];
    for (name, uv, [right, down]) in cases {
        let model = plane(&gpu, uv);
        let px = draw(&gpu, item(&model, IDENTITY, raised(&map, 0.8)), &look(), &front_view(), &lights());
        let want = lit([1.0, -0.8 * right, 0.0], [0.0, -0.8 * down, -1.0]);
        assert!(near(centre(&px), want), "{name}: {:?}, want {want:?}", centre(&px));
        // The whole plane is one slope: no line along its border where the picture repeats.
        for y in SIDE / 4 + 1..SIDE * 3 / 4 - 1 {
            for x in SIDE / 4 + 1..SIDE * 3 / 4 - 1 {
                let got = px.get(x, y).unwrap();
                assert!(near(got, want), "{name} at {x}, {y}: {got:?}, want {want:?}");
            }
        }
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn copies_turned_and_scaled_carry_the_slope_along() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    let model = plane(&gpu, |uv| uv);
    let texel = |v: [f32; 3]| {
        let bytes: Vec<u8> = [v[0], v[1], v[2], 1.0].iter().flat_map(|f| f.to_le_bytes()).collect();
        gpu.upload_rgba32f(1, 1, &bytes, "copy").unwrap()
    };
    // +y turned by 30 degrees about z, +z kept up; scaled unevenly before.
    let (s, c) = 30f64.to_radians().sin_cos();
    let inst = Instances {
        aim: Some(texel([-s as f32, c as f32, 0.0])),
        scale: Some(texel([1.2, 0.5, 0.8])),
        ..Instances::of(texel([0.0; 3]))
    };
    let mut copies = item(&model, IDENTITY, raised(&map, 0.8));
    copies.instances = Some(Arc::new(inst));
    let got = centre(&draw(&gpu, copies, &look(), &front_view(), &lights()));
    let world = mul(&turned(0.0, 30.0), &scaled(1.2, 0.5, 0.8));
    let want = lit(along(&world, [1.0, -0.4, 0.0]), along(&world, [0.0, -0.24, -1.0]));
    assert!(near(got, want), "{got:?}, want {want:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// Nothing to measure a slope by, or nothing but one height: the picture is that of the material
/// without a map, bit for bit.
#[test]
fn without_uvs_or_slopes_nothing_changes() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    let none = plane(&gpu, |_| [0.0, 0.0]);
    let straight = plane(&gpu, |uv| uv);
    assert!(!none.has_uvs() && straight.has_uvs());
    let shot = |model: &Arc<Model>, m: Material| {
        draw(&gpu, item(model, turned(10.0, 20.0), m), &look(), &front_view(), &lights()).data
    };
    let plain = shot(&none, matte());
    assert!(plain == shot(&none, raised(&map, 0.8)), "no uvs");
    let bad = upload(&gpu, (8, 8), |_, _| [f32::NAN, f32::NAN, f32::NAN, 1.0]);
    let bright = upload(&gpu, (8, 8), |u, _| [2.0 + 1000.0 * u, 5.0, 5.0, 1.0]);
    let dark = upload(&gpu, (8, 8), |u, _| [-u, -u, -u, 1.0]);
    let one = upload(&gpu, (1, 1), |_, _| [0.5, 0.5, 0.5, 1.0]);
    for (name, t) in [("not a number", bad), ("over 1", bright), ("under 0", dark), ("one texel", one)] {
        assert!(shot(&straight, matte()) == shot(&straight, raised(&t, 0.8)), "{name}");
    }
    assert!(shot(&straight, matte()) == shot(&straight, raised(&map, 0.0)), "no height");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

#[test]
fn a_picture_decoded_from_srgb_counts_by_its_own_greys() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let decode = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    // A straight ramp as a file holds it, brought to linear light: bent there.
    let linear = upload(&gpu, (256, 4), |u, _| {
        let h = decode(0.2 + 0.6 * u);
        [h, h, h, 1.0]
    });
    let model = plane(&gpu, |uv| uv);
    let shot =
        |t: &Tex| draw(&gpu, item(&model, IDENTITY, raised(t, 0.8)), &look(), &front_view(), &lights());
    let want = lit([1.0, -0.8 * 0.6, 0.0], [0.0, 0.0, -1.0]);
    let coded = shot(&linear.clone().decoded_from_srgb());
    let bent = shot(&linear);
    for x in [SIDE / 4 + 2, SIDE / 2, SIDE * 3 / 4 - 3] {
        let got = coded.get(x, SIDE / 2).unwrap();
        assert!(near(got, want), "at {x}: {got:?}, want {want:?}");
    }
    assert!(!near(bent.get(SIDE / 4 + 2, SIDE / 2).unwrap(), want), "without the mark: as it is, linear");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// While a program's pipelines are built its draws use the built-in ones, with the program's own
/// pictures where a height map would be.
#[test]
fn a_program_that_is_still_building_shows_no_relief() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let source = "fn pn_surface(s: PnSurfaceIn) -> PnSurface {
        var o = pn_material(s);
        o.color *= textureSample(pic0, pn_repeat, s.uv).r;
        return o;
    }";
    let program = Arc::new(MaterialProgram::compile(&gpu, "test.wgsl", source, &[]).unwrap());
    let map = ramp(&gpu, 0.5, 0.3, 0.1);
    let model = plane(&gpu, |uv| uv);
    let used = ProgramUse::new(program.clone(), &|_| None, [Some(map.clone()), None, None, None], 0.0, 0);
    let programmed = Material { program: Some(used), ..raised(&map, 0.8) };
    // Culling: pipelines the compile did not build.
    let culled = Look { cull: true, ..look() };
    let first = draw(&gpu, item(&model, IDENTITY, programmed), &culled, &front_view(), &lights());
    let plain = draw(&gpu, item(&model, IDENTITY, matte()), &culled, &front_view(), &lights());
    assert!(first.data == plain.data, "the plain material");
    let start = std::time::Instant::now();
    while program.building() && start.elapsed() < std::time::Duration::from_secs(120) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(program.error().is_none(), "{:?}", program.error());
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// Shadow maps are drawn from the surface as the model has it, so they are compared along its own
/// normal: a steep relief puts no stripes of shadow on a lit wall, and no light on one whose back
/// is to the light.
#[test]
fn shadows_and_the_horizon_are_the_surfaces_own() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let waves = upload(&gpu, (64, 64), |u, _| {
        let h = 0.5 + 0.5 * (u * 25.0).sin();
        [h, h, h, 1.0]
    });
    let model = plane(&gpu, |uv| uv);
    let sun = |direction: [f64; 3], shadows: bool| {
        vec![Light { kind: LightKind::Directional, direction, shadows, ..Light::ambient([1.0; 3]) }]
    };
    let shot = |lights: &[Light]| {
        let look = Look { shadow_size: 256, ..look() };
        draw(&gpu, item(&model, IDENTITY, raised(&waves, 0.3)), &look, &front_view(), lights)
    };
    let from_front = [1.0, 0.6, 0.2];
    let (with, without) = (shot(&sun(from_front, true)), shot(&sun(from_front, false)));
    let most = with
        .data
        .iter()
        .flatten()
        .zip(without.data.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(most < 0.01, "a lit wall shadows itself nowhere: {most}");
    let behind = shot(&sun([1.0, -0.6, 0.2], false));
    let lit = behind.data.iter().map(|p| p[0]).fold(0.0, f32::max);
    assert_eq!(lit, 0.0, "light from behind");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}
