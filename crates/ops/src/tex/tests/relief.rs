//! Height maps on `mat.pbr`, `mat.phong` and `mat.constant`: which pictures count by their file's own
//! values, waiting for the picture and for the finer model it moves, and the warnings. And the lit
//! materials' other maps.

use std::time::{Duration, Instant};

use penumbra_core::Value;
use penumbra_gpu::Mat;
use penumbra_graph::{JobStatus, Op, Port};
use penumbra_mesh::{prim, write};

use super::geo::rig;
use super::{Rig, connect, copy_fixture, create, gpu, scratch, set};

/// Input of `height_map`.
const HEIGHT_MAP: u32 = 1;

fn material(rig: &Rig, path: &str) -> Option<Mat> {
    rig.cooker.output(Port { node: rig.id(path), output: 0 })?.get::<Mat>().cloned()
}

fn warning(rig: &Rig, path: &str) -> String {
    rig.cooker.status(rig.id(path)).unwrap().warning.clone().unwrap_or_default()
}

/// A wall in material `/m` of `kind`, with `/picture` as its height map; `/seen` renders it.
fn wall(kind: &str, picture: Op) -> Vec<Op> {
    vec![
        picture,
        create("/wall", "geo.primitive", &[("shape", "plane".into())]),
        create("/m", kind, &[("height", Value::Float(0.3))]),
        connect("/picture", "/m", HEIGHT_MAP),
        create("/on", "geo.assign_material", &[]),
        connect("/wall", "/on", 0),
        connect("/m", "/on", 1),
        create("/seen", "tex.render", &[("width", Value::Int(16)), ("height", Value::Int(16))]),
        connect("/on", "/seen", 0),
    ]
}

#[test]
fn pictures_from_files_and_videos_count_by_their_own_greys() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("relief-srgb");
    let png = penumbra_gpu::image::encode_png_gray8(2, 2, vec![0, 128, 128, 255]).unwrap();
    std::fs::write(dir.join("grey.png"), png).unwrap();
    copy_fixture("bars.mp4", &dir);
    let mut ops = vec![
        create("/colour", "tex.image_file", &[("file", "grey.png".into())]),
        create("/data", "tex.image_file", &[("file", "grey.png".into()), ("values", "data".into())]),
        create("/video", "tex.video_file", &[("file", "bars.mp4".into())]),
        create("/through", "tex.null", &[]),
        connect("/colour", "/through", 0),
        create("/blurred", "tex.blur", &[]),
        connect("/colour", "/blurred", 0),
    ];
    let cases =
        [("/colour", true), ("/data", false), ("/video", true), ("/through", true), ("/blurred", false)];
    for (path, _) in cases {
        ops.push(create(&format!("{path}_m"), "mat.phong", &[]));
        ops.push(connect(path, &format!("{path}_m"), HEIGHT_MAP));
    }
    let mut rig = rig(gpu, Some(&dir), &ops);
    for (path, marked) in cases {
        rig.cook_until_new(path, 0);
        rig.cook(&format!("{path}_m"));
        let m = material(&rig, &format!("{path}_m")).unwrap().material;
        assert_eq!(m.relief().unwrap().is_from_srgb(), marked, "{path}");
    }
}

#[test]
fn a_material_waits_for_its_height_map_and_draws_flat_when_it_failed() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("relief-wait");
    let good = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(v.uv.xxx, 1.0); }";
    std::fs::write(dir.join("good.wgsl"), good).unwrap();
    std::fs::write(dir.join("bad.wgsl"), "this is no shader").unwrap();
    let shader = |file: &str| create("/picture", "tex.shader", &[("file", file.into())]);
    for kind in ["mat.phong", "mat.pbr", "mat.constant"] {
        let mut rig = rig(gpu.clone(), Some(&dir), &wall(kind, shader("good.wgsl")));
        rig.cook("/seen");
        assert!(material(&rig, "/m").is_none(), "{kind}: nothing yet");
        assert!(warning(&rig, "/m").contains("waiting for the picture on `height_map`"), "{kind}");
        rig.pixels("/seen");
        let m = material(&rig, "/m").unwrap();
        assert!(m.material.relief().is_some() && m.preview.is_some(), "{kind}");
        assert_eq!((m.material.height, warning(&rig, "/m")), (0.3, String::new()), "{kind}");
    }
    let mut rig = rig(gpu, Some(&dir), &wall("mat.phong", shader("bad.wgsl")));
    rig.pixels("/seen");
    assert!(material(&rig, "/m").unwrap().material.relief().is_none());
    assert!(warning(&rig, "/m").contains("the picture on `height_map` failed upstream"));
}

#[test]
fn a_model_without_uvs_gets_a_warning_that_names_the_way_out() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("relief-uvs");
    // STL holds no texture coordinates.
    std::fs::write(dir.join("bare.stl"), write::to_stl(&prim::cuboid([1.0; 3]).unwrap())).unwrap();
    let mut ops = wall("mat.phong", create("/picture", "tex.noise", &[]));
    ops.extend([
        create("/bare", "geo.file", &[("file", "bare.stl".into())]),
        create("/both", "geo.merge", &[]),
        connect("/wall", "/both", 0),
        connect("/bare", "/both", 1),
        create("/mapped", "geo.uv_project", &[]),
        connect("/both", "/mapped", 0),
    ]);
    let mut rig = rig(gpu, Some(&dir), &ops);
    // Or the finer model's arrival would count as the edits' result.
    rig.cooker.set_exact_frames(true);
    rig.pixels("/seen");
    assert_eq!(warning(&rig, "/on"), "");
    let mut wired = |from: &str| {
        rig.edit(&[connect(from, "/on", 0)]);
        let v = rig.version("/seen");
        rig.cook_until_new("/seen", v);
        warning(&rig, "/on")
    };
    let alone = wired("/bare");
    assert!(alone.contains("the model has no texture coordinates") && alone.contains("geo.uv_project"));
    assert!(wired("/both").contains("some have no texture coordinates"));
    assert_eq!(wired("/mapped"), "");
    // Without a height there is no relief to miss.
    rig.edit(&[set("/m.height", Value::Float(0.0)), connect("/bare", "/on", 0)]);
    let v = rig.version("/seen");
    rig.cook_until_new("/seen", v);
    assert_eq!(warning(&rig, "/on"), "");
}

#[test]
fn the_materials_are_found_by_what_a_height_map_does() {
    let types = crate::builtin_types().unwrap();
    for word in ["displacement", "bump", "height map", "relief"] {
        for kind in ["mat.constant", "mat.pbr", "mat.phong"] {
            let words = crate::TAGS.iter().find(|(k, _)| *k == kind).unwrap().1;
            assert!(types.get(kind).is_some() && words.iter().any(|w| w.starts_with(word)), "{kind}: {word}");
        }
    }
}

/// How far the middle of `/seen`'s picture lies from the camera, which stands 4 m from the wall.
fn distance(rig: &Rig) -> f32 {
    let data = rig.cooker.output(Port { node: rig.id("/seen"), output: 1 }).unwrap();
    rig.gpu.read(data.get::<penumbra_gpu::Tex>().unwrap()).unwrap().get(8, 8).unwrap()[3]
}

/// [`wall`] of `kind` with a white picture, seen from the front.
fn white_wall(kind: &str) -> Vec<Op> {
    let mut ops = wall(kind, create("/picture", "tex.constant", &[("color", Value::Vec4([1.0; 4]))]));
    let from = create("/eye", "view.camera", &[("position", Value::Vec3([0.0, -4.0, 0.0]))]);
    ops.extend([from, connect("/eye", "/seen", 3)]);
    ops
}

#[test]
fn a_still_picture_is_drawn_again_once_the_surface_can_move() {
    let Some(gpu) = gpu() else { return };
    for kind in ["mat.phong", "mat.pbr", "mat.constant"] {
        let mut rig = rig(gpu.clone(), None, &white_wall(kind));
        rig.pixels("/seen");
        let id = rig.id("/seen");
        let waits = |rig: &Rig| rig.cooker.status(id).unwrap().job.is_some();
        // The clock stands still and nothing is edited: only the finer model's arrival cooks it.
        let settle = |rig: &mut Rig| {
            let start = Instant::now();
            while waits(rig) {
                let job = rig.cooker.status(id).unwrap().job;
                assert!(matches!(job, Some(JobStatus::Running { .. })), "a snapshot waits for it: {job:?}");
                assert!((distance(rig) - 4.0).abs() < 0.01, "{kind}: shaded meanwhile: {}", distance(rig));
                assert!(start.elapsed() < Duration::from_secs(60), "{kind}: never drawn again");
                std::thread::sleep(Duration::from_millis(20));
                rig.cook("/seen");
            }
            assert!((distance(rig) - 3.7).abs() < 0.01, "{kind}: {}", distance(rig));
        };
        settle(&mut rig);
        // Another model: the material, whose own picture waited too, has nothing left to do.
        rig.edit(&[set("/wall.size", Value::Vec3([2.0, 1.0, 2.0]))]);
        rig.cook("/seen");
        assert!(waits(&rig), "{kind}: the new model is split too");
        settle(&mut rig);
        assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
    }
}

#[test]
fn a_recording_shows_the_moved_surface_from_its_first_frame() {
    let Some(gpu) = gpu() else { return };
    let mut rig = rig(gpu, None, &white_wall("mat.phong"));
    rig.cooker.set_exact_frames(true);
    rig.pixels("/seen");
    assert!((distance(&rig) - 3.7).abs() < 0.01, "{}", distance(&rig));
}

#[test]
fn relief_and_height_base_reach_the_material() {
    let Some(gpu) = gpu() else { return };
    let mut rig = rig(gpu, None, &white_wall("mat.phong"));
    rig.cooker.set_exact_frames(true);
    rig.pixels("/seen");
    let mut with = |ops: &[Op]| {
        let v = rig.version("/seen");
        rig.edit(ops);
        rig.cook_until_new("/seen", v);
        distance(&rig)
    };
    assert!((with(&[set("/m.height_base", Value::Float(0.5))]) - 3.85).abs() < 0.01);
    assert!((with(&[set("/m.height", Value::Float(-0.3))]) - 4.15).abs() < 0.01);
    assert!((with(&[set("/m.relief", "shading".into())]) - 4.0).abs() < 0.01);
}

#[test]
fn the_picture_of_the_material_shows_the_moved_sphere() {
    let Some(gpu) = gpu() else { return };
    let mut rig = rig(gpu, None, &white_wall("mat.constant"));
    rig.cook("/m");
    // How many pixels the sphere covers.
    let covered = |rig: &Rig| {
        let px = rig.gpu.read(material(rig, "/m").unwrap().preview.as_ref().unwrap()).unwrap();
        px.data.iter().filter(|p| p[3] > 0.5).count()
    };
    let start = Instant::now();
    let first = covered(&rig);
    while covered(&rig) == first {
        assert!(start.elapsed() < Duration::from_secs(60), "the picture never changed: {first}");
        std::thread::sleep(Duration::from_millis(20));
        rig.cook("/m");
    }
    // 0.3 m more around 0.5 m: 2.56 times the area.
    let grown = covered(&rig) as f32 / first as f32;
    assert!((2.2..2.9).contains(&grown), "{grown}");
}

#[test]
fn a_file_gets_the_model_without_the_relief_and_says_so() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("relief-out");
    let mut ops = white_wall("mat.phong");
    ops.extend([create("/file", "out.mesh", &[("mode", "manual".into())]), connect("/on", "/file", 0)]);
    let mut rig = rig(gpu, Some(&dir), &ops);
    rig.pixels("/seen");
    rig.cook("/file");
    assert!(warning(&rig, "/file").contains("in renders only"), "{}", warning(&rig, "/file"));
    rig.edit(&[set("/m.relief", "shading".into())]);
    rig.cook("/file");
    assert_eq!(warning(&rig, "/file"), "");
}

/// Cooks `path` until `done`; pictures made off the cook thread take a few passes.
fn cook_until(rig: &mut Rig, path: &str, done: impl Fn(&Rig) -> bool) {
    let start = Instant::now();
    rig.cook(path);
    while !done(rig) {
        assert!(start.elapsed() < Duration::from_secs(60), "{path}: {:?}", rig.cooker.status(rig.id(path)));
        std::thread::sleep(Duration::from_millis(5));
        rig.cook(path);
    }
}

/// An input, its name, and whether a material has the map.
type OtherMap = (u32, &'static str, fn(&penumbra_gpu::geo::Material) -> bool);

/// The other maps of `kind`.
fn other_maps(kind: &str) -> Vec<OtherMap> {
    let mut maps: Vec<OtherMap> = vec![
        (2, "normal_map", |m| m.normal_map.is_some()),
        (3, "occlusion_map", |m| m.occlusion_map.is_some()),
        (4, "emit_map", |m| m.emit_map.is_some()),
    ];
    if kind == "mat.pbr" {
        maps.push((5, "roughness_map", |m| m.roughness_map.is_some()));
        maps.push((6, "metallic_map", |m| m.metallic_map.is_some()));
    }
    maps
}

#[test]
fn every_map_has_its_input_waits_for_its_picture_and_does_without_a_failed_one() {
    let Some(gpu) = gpu() else { return };
    let types = crate::builtin_types().unwrap();
    let inputs = |kind: &str| -> Vec<String> {
        types.get(kind).unwrap().desc().inputs.iter().map(|i| i.name.clone()).collect()
    };
    assert_eq!(inputs("mat.constant"), ["texture", "height_map"]);
    let dir = scratch("maps-wait");
    let good = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(v.uv.xxx, 1.0); }";
    std::fs::write(dir.join("good.wgsl"), good).unwrap();
    std::fs::write(dir.join("bad.wgsl"), "this is no shader").unwrap();
    for kind in ["mat.phong", "mat.pbr"] {
        assert_eq!(inputs(kind)[..2], ["texture", "height_map"], "their places stay");
        assert_eq!(inputs(kind).len(), 2 + other_maps(kind).len());
        for (input, name, has) in other_maps(kind) {
            assert_eq!(inputs(kind)[input as usize], name);
            let ops = |file: &str| {
                vec![
                    create("/picture", "tex.shader", &[("file", file.into())]),
                    create("/m", kind, &[]),
                    connect("/picture", "/m", input),
                ]
            };
            let mut waits = rig(gpu.clone(), Some(&dir), &ops("good.wgsl"));
            waits.cook("/m");
            assert!(material(&waits, "/m").is_none(), "{kind}, {name}: nothing yet");
            assert!(warning(&waits, "/m").contains(&format!("waiting for the picture on `{name}`")));
            cook_until(&mut waits, "/m", |rig| material(rig, "/m").is_some());
            assert!(has(&material(&waits, "/m").unwrap().material), "{kind}, {name}");
            assert_eq!(warning(&waits, "/m"), "");
            let mut failed = rig(gpu.clone(), Some(&dir), &ops("bad.wgsl"));
            cook_until(&mut failed, "/m", |rig| material(rig, "/m").is_some());
            assert!(!has(&material(&failed, "/m").unwrap().material), "{kind}, {name}");
            let why = warning(&failed, "/m");
            assert!(why.contains(&format!("the picture on `{name}` failed upstream")), "{why}");
        }
    }
}

#[test]
fn normal_y_reaches_the_material_and_a_model_without_uvs_names_every_map() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("maps-uvs");
    std::fs::write(dir.join("bare.stl"), write::to_stl(&prim::cuboid([1.0; 3]).unwrap())).unwrap();
    let mut ops = vec![
        create("/picture", "tex.noise", &[]),
        create("/m", "mat.pbr", &[("height", Value::Float(0.0))]),
        create("/bare", "geo.file", &[("file", "bare.stl".into())]),
        create("/on", "geo.assign_material", &[]),
        connect("/bare", "/on", 0),
        connect("/m", "/on", 1),
        connect("/picture", "/m", HEIGHT_MAP),
        connect("/picture", "/m", 5),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    cook_until(&mut rig, "/on", |rig| !warning(rig, "/on").is_empty());
    assert!(warning(&rig, "/on").starts_with("the roughness map does not show: the model has no texture"));
    assert!(!material(&rig, "/m").unwrap().material.normal_down);
    ops.clear();
    ops.extend([2, 3, 4, 6].map(|k| connect("/picture", "/m", k)));
    ops.push(set("/m.normal_y", "down".into()));
    ops.push(set("/m.normal_strength", Value::Float(0.5)));
    rig.edit(&ops);
    cook_until(&mut rig, "/on", |rig| warning(rig, "/on").contains("normal map"));
    assert!(material(&rig, "/m").unwrap().material.normal_down);
    assert_eq!(material(&rig, "/m").unwrap().material.normal_strength, 0.5);
    let why = warning(&rig, "/on");
    let all = "the normal map, occlusion map, emission map, roughness map and metallic map do not show: the model has no";
    assert!(why.starts_with(all), "{why}");
}

#[test]
fn the_lit_materials_are_found_by_their_maps() {
    let words = |kind: &str| crate::TAGS.iter().find(|(k, _)| *k == kind).unwrap().1;
    for word in ["normal map", "bump map", "ambient occlusion", "emission map"] {
        assert!(words("mat.pbr").contains(&word) && words("mat.phong").contains(&word), "{word}");
        assert!(word == "bump map" || !words("mat.constant").contains(&word), "{word}");
    }
    assert!(["roughness map", "metallic map"].iter().all(|w| words("mat.pbr").contains(w)));
}
