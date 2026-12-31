//! Height maps on `mat.pbr`, `mat.phong` and `mat.constant`: which pictures count by their file's own
//! values, waiting for the picture and for the finer model it moves, and the warnings.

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
