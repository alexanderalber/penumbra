//! The hand-packed uniforms of render.rs against the structs and constants of render.wgsl and
//! ao.wgsl, read with naga: sizes, array lengths, and every member's offset (each member gets a
//! value of its own, read back where naga puts it). The packing pads to fixed sizes, so without
//! these a member added on one side only would go unnoticed.

use super::*;
use crate::geo::{IDENTITY, Wire};
use crate::testing::{f32_at, member, u32_at, wgsl_f32, wgsl_globals, wgsl_struct};

const RENDER: &str = SOURCE;
const AO: &str = include_str!("../ao.wgsl");

/// A matrix whose first column-major element is `v` and the rest the identity.
fn mat(v: f64) -> Mat4 {
    let mut m = IDENTITY;
    m[0][0] = v;
    m
}

fn light() -> (Light, Placed) {
    let light = Light {
        cone: [0.125, 0.375],
        inverse_square: true,
        bias: 2.0,
        ..Light::point([1.5, 0.0, 0.0], [0.25, 0.5, 0.75])
    };
    let placed = Placed { clip: mat(7.0), layer: Some(4), slot: Some(5), dropped: false };
    (light, placed)
}

fn view() -> View {
    View {
        clip_from_world: mat(3.0),
        view_z: [0.5, 0.0, 0.0, 0.0],
        eye: [9.0, 0.0, 0.0],
        parallel: false,
        sprites_to_eye: false,
    }
}

#[test]
fn constants_match_the_shader() {
    assert_eq!(wgsl_f32(RENDER, "OPAQUE"), OPAQUE);
    let pictures = wgsl_globals(RENDER)
        .iter()
        .filter(|n| n.strip_prefix("picture").is_some_and(|k| k.parse::<u32>().is_ok()))
        .count();
    assert_eq!(pictures, MAX_PROJECTORS);
}

#[test]
fn light_layout_matches_the_shader() {
    let (span, m) = wgsl_struct(RENDER, "Light");
    assert_eq!(u64::from(span), LIGHT_BYTES);
    let (l, p) = light();
    let b = light_bytes(&l, &p);
    assert_eq!(b.len() as u64, LIGHT_BYTES);
    let at = |name: &str, plus: u32| f32_at(&b, member(&m, name).offset + plus);
    assert_eq!(at("position", 0), 1.5);
    assert_eq!(at("position", 12), 2.0, "the kind: point");
    assert_eq!(at("direction", 12), 0.125);
    assert_eq!(at("color", 0), 0.25);
    assert_eq!(at("color", 12), 0.375);
    assert_eq!(at("extra", 0), 1.0);
    assert_eq!(at("extra", 4), 5.0);
    assert_eq!(at("extra", 8), 6.0);
    assert_eq!(at("extra", 12), 2.0);
    assert_eq!(at("clip", 0), 7.0);
}

#[test]
fn frame_layout_matches_the_shader() {
    let (span, m) = wgsl_struct(RENDER, "Frame");
    assert_eq!(u64::from(span), FRAME_BYTES);
    let lights = member(&m, "lights");
    assert_eq!(lights.len, Some(MAX_LIGHTS as u32));
    assert_eq!(u64::from(lights.offset), FRAME_BYTES - MAX_LIGHTS as u64 * LIGHT_BYTES);
    let look = Look {
        surface: Surface::Texture,
        shade_all: true,
        background: [0.0; 4],
        cull: false,
        antialias: false,
        overlay: Some(Overlay { factor: 11.0, scale: [12.0, 13.0], cap: 14.0 }),
        shadow_size: 1024,
        ao: None,
    };
    let maps = Maps {
        shadow: 1024,
        tint: 512,
        tinted: true,
        ao: true,
        pixels: [640, 360],
        samples: 4,
        caster: false,
    };
    let (l, p) = light();
    let b = frame_bytes(&view(), &look, maps, &[l], &[p]);
    assert_eq!(b.len() as u64, FRAME_BYTES);
    let f = |name: &str| f32_at(&b, member(&m, name).offset);
    let u = |name: &str| u32_at(&b, member(&m, name).offset);
    assert_eq!(f("clip"), 3.0);
    assert_eq!(f("view_z"), 0.5);
    assert_eq!(f("eye"), 9.0);
    assert_eq!(u("mode"), 1);
    assert_eq!(u("light_count"), 1);
    assert_eq!(u("shade_all"), 1);
    assert_eq!(u("overlay"), 1);
    assert_eq!(f("overlay_scale"), 12.0);
    assert_eq!(f("overlay_factor"), 11.0);
    assert_eq!(f("overlay_cap"), 14.0);
    assert_eq!(f("shadow"), 1024.0);
    assert_eq!(f("pixels"), 640.0);
    assert_eq!(f32_at(&b, member(&m, "pixels").offset + 8), 4.0);
    assert_eq!(f("lights"), 1.5);
}

#[test]
fn draw_layout_matches_the_shader() {
    let (span, m) = wgsl_struct(RENDER, "Draw");
    assert_eq!(u64::from(span), DRAW_BYTES);
    let material = Material {
        shading: Shading::Phong,
        specular: [0.5, 0.0, 0.0],
        shininess: 8.0,
        emit: [0.25, 0.0, 0.0],
        metallic: 0.125,
        roughness: 0.75,
        wire: Some(Wire { width: 3.0, polygons: true, faces: Faces::Filled, fill: [0.625, 0.0, 0.0, 0.0] }),
        sheet: [5, 3],
        ..Material::constant()
    };
    let copy = CopyLook { tile: 9, opacity: 0.375, glow: 6.0 };
    let normals = [[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let b =
        draw_slot(&mat(4.0), &normals, [0.875, 0.0, 0.0, 1.0], &material, false, 17, None, None, false, copy);
    assert_eq!(b.len() as u64, DRAW_BYTES);
    let at = |name: &str, plus: u32| f32_at(&b, member(&m, name).offset + plus);
    assert_eq!(at("world", 0), 4.0);
    assert_eq!(at("n0", 0), 2.0);
    assert_eq!(at("color", 0), 0.875);
    assert_eq!(at("specular", 0), 0.5);
    assert_eq!(at("specular", 12), 8.0);
    assert_eq!(at("emit", 0), 0.25);
    assert_eq!(u32_at(&b, member(&m, "part").offset), 17);
    assert_eq!(u32_at(&b, member(&m, "shading").offset), 1);
    assert_eq!(at("metallic", 0), 0.125);
    assert_eq!(at("roughness", 0), 0.75);
    assert_eq!(at("wire", 0), 3.0);
    assert_eq!(at("wire", 4), 1.0);
    assert_eq!(at("wire", 8), 1.0);
    assert_eq!(at("fill", 0), 0.625);
    assert_eq!(u32_at(&b, member(&m, "inst").offset), 0);
    assert_eq!(u32_at(&b, member(&m, "lines").offset), 0);
    let maps = [0, 4, 8].map(|k| u32_at(&b, member(&m, "maps").offset + k));
    assert_eq!(maps, [0, 5 | 3 << 16, 9], "no map, the sheet, the tile");
    assert_eq!((at("relief", 0), at("relief", 12), at("sprite", 12)), (0.0, 6.0, 0.375));
}

/// The bits a `const NAME: u32` of the shader has.
fn bits(name: &str) -> u32 {
    let line = RENDER.lines().find(|l| l.starts_with(&format!("const {name}: u32"))).unwrap();
    let value = line.split(" = ").nth(1).unwrap();
    value.trim_end_matches("u;").parse::<u32>().unwrap()
}

#[test]
fn the_height_map_reaches_the_shader() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let (_, m) = wgsl_struct(RENDER, "Draw");
    let slot = |material: &Material| {
        let normals = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let b = draw_slot(
            &mat(1.0),
            &normals,
            [1.0; 4],
            material,
            false,
            0,
            None,
            None,
            false,
            CopyLook::default(),
        );
        (u32_at(&b, member(&m, "maps").offset), f32_at(&b, member(&m, "relief").offset))
    };
    let picture = crate::Tex::new(&gpu, 2, 2, "height").unwrap();
    let with = |height: f32, t: &crate::Tex| Material {
        shading: Shading::Phong,
        height,
        height_map: Some(t.clone()),
        ..Material::constant()
    };
    assert_eq!(slot(&with(0.25, &picture)), (HEIGHT_MAP, 0.25));
    let coded = picture.clone().decoded_from_srgb();
    assert_eq!(slot(&with(-0.5, &coded)), (HEIGHT_MAP | HEIGHT_MAP << FROM_SRGB, -0.5));
    assert_eq!(slot(&with(1e9, &picture)).1, MAX_HEIGHT);
    // No height: the draw is that of a material without the map.
    for none in [0.0, f32::NAN, f32::INFINITY] {
        assert_eq!(slot(&with(none, &picture)), (0, 0.0), "{none}");
    }
    assert_eq!(bits("PN_HEIGHT_MAP"), HEIGHT_MAP);
    assert_eq!(bits("PN_HEIGHT_FROM_SRGB"), HEIGHT_MAP << FROM_SRGB);
}

#[test]
fn the_other_maps_reach_the_shader() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let (_, m) = wgsl_struct(RENDER, "Draw");
    let slot = |material: &Material| {
        let normals = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let b = draw_slot(
            &mat(1.0),
            &normals,
            [1.0; 4],
            material,
            false,
            0,
            None,
            None,
            false,
            CopyLook::default(),
        );
        u32_at(&b, member(&m, "maps").offset)
    };
    let names = ["PN_NORMAL_MAP", "PN_OCCLUSION_MAP", "PN_EMIT_MAP", "PN_ROUGHNESS_MAP", "PN_METALLIC_MAP"];
    assert_eq!(names.map(bits), OTHER_MAPS);
    assert_eq!(bits("PN_NORMAL_DOWN"), NORMAL_DOWN);
    assert_eq!(bits("PN_MOVED"), MOVED);
    assert_eq!([bits("PN_ONE_REPEAT_X"), bits("PN_ONE_REPEAT_Y")], ONE_REPEAT);
    // A mark of its own is the height map's only: the others' pictures arrive as they count.
    let t = crate::Tex::new(&gpu, 2, 2, "map").unwrap().decoded_from_srgb();
    let some = || Some(t.clone());
    let all = Material {
        normal_map: some(),
        occlusion_map: some(),
        emit_map: some(),
        roughness_map: some(),
        metallic_map: some(),
        normal_down: true,
        ..Material::constant()
    };
    let every = OTHER_MAPS.iter().sum::<u32>();
    assert_eq!(slot(&Material { shading: Shading::Pbr, ..all.clone() }), every | NORMAL_DOWN);
    let phong = Material { shading: Shading::Phong, ..all.clone() };
    assert_eq!(slot(&phong), (OTHER_MAPS[0] | OTHER_MAPS[1] | OTHER_MAPS[2]) | NORMAL_DOWN);
    assert_eq!(slot(&all), 0, "a constant material has none");
    assert_eq!(slot(&Material { normal_map: None, ..phong }), OTHER_MAPS[1] | OTHER_MAPS[2]);
}

/// Every device allows 16 sampled textures per stage; the colour pass's fragment stage uses all
/// groups.
#[test]
fn the_colour_pass_samples_at_most_16_textures() {
    let count = |stage: wgpu::ShaderStages| {
        texture_entries()
            .iter()
            .chain(&light_entries())
            .filter(|e| e.visibility.contains(stage) && matches!(e.ty, wgpu::BindingType::Texture { .. }))
            .count()
    };
    let (vertex, fragment) = (count(wgpu::ShaderStages::VERTEX), count(wgpu::ShaderStages::FRAGMENT));
    // The fragment stage is full: another picture has to share one of these.
    assert_eq!((vertex, fragment), (11, 16), "in the vertex stage, in the fragment stage");
}

#[test]
fn lines_through_instances_reach_the_shader() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let (_, m) = wgsl_struct(RENDER, "Draw");
    let position = crate::Tex::new_float(&gpu, 1, 1, "position").unwrap();
    let lines = crate::geo::Lines {
        len: 7,
        stride: 3,
        closed: true,
        pairs: false,
        runs: false,
        limit: 21,
        live: true,
    };
    let inst = crate::geo::Instances { size: 0.5, lines: Some(lines), ..crate::geo::Instances::of(position) };
    let normals = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let b = draw_slot(
        &mat(1.0),
        &normals,
        [1.0; 4],
        &Material::constant(),
        false,
        0,
        Some(&inst),
        None,
        false,
        CopyLook::default(),
    );
    let u = |name: &str, plus: u32| u32_at(&b, member(&m, name).offset + plus);
    assert_eq!((u("inst", 0), u("inst", 4)), (1, 1 << 4 | 1 << 8));
    assert_eq!(f32::from_bits(u("inst", 8)), 0.5);
    assert_eq!(u("inst", 12), 1, "the most copies: one per texel of a 1 x 1 position");
    assert_eq!([u("lines", 0), u("lines", 4), u("lines", 8), u("lines", 12)], [7, 3, 3, 21]);
    let runs = crate::geo::Lines { runs: true, closed: false, live: false, ..lines };
    let inst = crate::geo::Instances { lines: Some(runs), ..inst };
    let b = draw_slot(
        &mat(1.0),
        &normals,
        [1.0; 4],
        &Material::constant(),
        false,
        0,
        Some(&inst),
        None,
        false,
        CopyLook::default(),
    );
    assert_eq!(u32_at(&b, member(&m, "lines").offset + 8), 8, "lines of any length are bit 3");
}

#[test]
fn what_copies_show_reaches_the_shader() {
    let Some(gpu) = crate::testing::gpu() else { return };
    let (_, m) = wgsl_struct(RENDER, "Draw");
    let number = || crate::Tex::new_float(&gpu, 1, 1, "number").unwrap();
    let plain = || crate::geo::Instances::of(number());
    let has = |inst: crate::geo::Instances| {
        let normals = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let (material, copy) = (Material::constant(), CopyLook::default());
        let b = draw_slot(&mat(1.0), &normals, [1.0; 4], &material, false, 0, Some(&inst), None, false, copy);
        u32_at(&b, member(&m, "inst").offset + 4)
    };
    let by_index = bits("PN_TILE_BY_INDEX");
    assert_eq!(has(plain()), by_index);
    let unsteady = || crate::geo::Instances { unsteady: true, ..plain() };
    assert_eq!(has(unsteady()), 0);
    let some = || Some(number());
    assert_eq!(has(crate::geo::Instances { tile: some(), ..unsteady() }), bits("PN_COPY_TILE"));
    assert_eq!(has(crate::geo::Instances { opacity: some(), ..unsteady() }), bits("PN_COPY_OPACITY"));
    assert_eq!(has(crate::geo::Instances { glow: some(), ..unsteady() }), bits("PN_COPY_GLOW"));
}

#[test]
fn ao_layout_matches_the_shader() {
    let (span, m) = wgsl_struct(AO, "Ao");
    assert_eq!(u64::from(span), AO_BYTES);
    let b = ao_bytes(&view(), (640, 480), Ao { radius: 0.375, strength: 0.625 });
    assert_eq!(b.len() as u64, AO_BYTES);
    let f = |name: &str| f32_at(&b, member(&m, name).offset);
    assert_eq!(f("clip"), 3.0);
    assert_eq!(f("view_z"), 0.5);
    assert_eq!(f("size"), 640.0);
    assert_eq!(f("radius"), 0.375);
    assert_eq!(f("strength"), 0.625);
}
