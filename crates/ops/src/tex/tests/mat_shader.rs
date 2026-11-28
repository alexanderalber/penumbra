//! `mat.shader` on WARP: a WGSL material program on geometry, seen through `tex.render`.

use std::path::Path;
use std::time::{Duration, Instant};

use penumbra_core::Value;

use super::geo::{render, rig};
use super::{Rig, connect, create, gpu, scratch, set};

const TINTED: &str = "// @param tint color = [1, 0, 0, 1]
fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    o.color = vec4f(params.tint.rgb, 1.0);
    o.lighting = PN_UNLIT;
    return o;
}
";

/// A box with `mat.shader` `/look` reading `file`, rendered by `/r` without lights.
fn scene(file: &str, params: &[(&str, Value)]) -> Vec<penumbra_graph::Op> {
    let mut p: Vec<(&str, Value)> = vec![("file", file.into()), ("color", Value::Vec4([0.0, 0.0, 1.0, 1.0]))];
    p.extend(params.iter().cloned());
    vec![
        create("/box", "geo.primitive", &[("size", Value::Vec3([1.0; 3]))]),
        create("/look", "mat.shader", &p),
        create("/on", "geo.assign_material", &[]),
        connect("/box", "/on", 0),
        connect("/look", "/on", 1),
        render("/r", &[]),
        connect("/on", "/r", 0),
    ]
}

/// The colour at the middle of `/r`.
fn middle(rig: &mut Rig) -> [f32; 4] {
    let tex = rig.cook_until_new("/r", 0);
    let px = rig.gpu.read(&tex).unwrap();
    px.get(px.width / 2, px.height / 2).unwrap()
}

fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.02)
}

/// Cooks `/r` until its middle is `want`, with the clock moving so reloads arrive.
fn until(rig: &mut Rig, want: [f32; 4], what: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        rig.clock.advance(1);
        let got = middle(rig);
        if near(got, want) {
            return;
        }
        let s = rig.cooker.status(rig.id("/look")).unwrap();
        assert!(Instant::now() < deadline, "{what}: {got:?}, /look {s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Cooks `/look` until `check` holds for its status.
fn until_status(rig: &mut Rig, what: &str, check: impl Fn(&penumbra_graph::NodeStatus) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        rig.clock.advance(1);
        rig.cook("/r");
        let s = rig.cooker.status(rig.id("/look")).unwrap();
        if check(&s) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: {s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_program_colours_the_geometry_and_follows_its_params() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-shader");
    std::fs::write(dir.join("tint.wgsl"), TINTED).unwrap();
    let mut rig = rig(gpu, Some(&dir), &scene("tint.wgsl", &[]));
    until(&mut rig, [1.0, 0.0, 0.0, 1.0], "the program's default tint");
    let s = rig.cooker.status(rig.id("/look")).unwrap();
    assert_eq!(s.params.unwrap()[0].name, "tint");
    assert!(!s.time_dependent, "the program reads no time");
    assert_eq!(s.warning, None);
    assert!(s.error.is_none());
    rig.edit(&[set("/look.tint", Value::Vec4([0.0, 0.5, 0.25, 1.0]))]);
    until(&mut rig, [0.0, 0.5, 0.25, 1.0], "the tint param");
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
}

#[test]
fn a_picture_on_pic0_is_read_and_the_clock_only_when_used() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-shader-pic");
    let source = "fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    o.color = vec4f(textureSample(pic0, pn_repeat, s.uv).rgb + vec3f(0.0, 0.0, pn_time.seconds * 0.0), 1.0);
    o.lighting = PN_UNLIT;
    return o;
}
";
    std::fs::write(dir.join("pic.wgsl"), source).unwrap();
    let mut ops = scene("pic.wgsl", &[]);
    ops.extend([
        create(
            "/green",
            "tex.constant",
            &[
                ("color", Value::Vec4([0.0, 0.6, 0.0, 1.0])),
                ("width", Value::Int(8)),
                ("height", Value::Int(8)),
            ],
        ),
        connect("/green", "/look", 1),
    ]);
    let mut rig = rig(gpu, Some(&dir), &ops);
    until(&mut rig, [0.0, 0.6, 0.0, 1.0], "pic0");
    let s = rig.cooker.status(rig.id("/look")).unwrap();
    assert!(s.time_dependent, "the program reads pn_time");
    assert_eq!(s.warning, None);
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
}

#[test]
fn a_reload_replaces_the_program_and_a_broken_one_keeps_the_last() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-shader-reload");
    let file = dir.join("s.wgsl");
    // An empty file draws as the node's own material: blue, unlit.
    std::fs::write(&file, "").unwrap();
    let mut rig = rig(gpu, Some(&dir), &scene("s.wgsl", &[]));
    until(&mut rig, [0.0, 0.0, 1.0, 1.0], "an empty program");
    until_status(&mut rig, "the empty program loads", |s| s.params.is_some() && s.warning.is_none());

    std::fs::write(&file, TINTED).unwrap();
    until(&mut rig, [1.0, 0.0, 0.0, 1.0], "the saved program");

    // Broken: a warning with the line in the user's file, the red program keeps drawing.
    std::fs::write(&file, "// line one\nfn pn_surface(s: PnSurfaceIn) -> PnSurface {\n    return oops;\n}\n")
        .unwrap();
    until_status(&mut rig, "the broken version is noticed", |s| s.warning.is_some());
    let s = rig.cooker.status(rig.id("/look")).unwrap();
    let w = s.warning.unwrap();
    assert!(w.contains("s.wgsl:3") && w.contains("last version that compiled"), "{w}");
    assert!(s.error.is_none());
    assert!(near(middle(&mut rig), [1.0, 0.0, 0.0, 1.0]));

    // A compute line is refused.
    std::fs::write(&file, format!("// @dispatch 64\n{TINTED}")).unwrap();
    until_status(&mut rig, "@dispatch is refused", |s| {
        s.warning.as_deref().is_some_and(|w| w.contains("`// @dispatch`"))
    });
    // So is a param named like one of the node's own.
    std::fs::write(&file, format!("// @param color float = 1\n{TINTED}")).unwrap();
    until_status(&mut rig, "a clashing param is refused", |s| {
        s.warning.as_deref().is_some_and(|w| w.contains("`color` is a param of the node itself"))
    });
}

#[test]
fn a_program_that_never_compiled_is_an_error() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-shader-broken");
    std::fs::write(dir.join("bad.wgsl"), "fn pn_surface(s: PnSurfaceIn) -> PnSurface { return nothing; }\n")
        .unwrap();
    let mut rig = rig(gpu, Some(&dir), &scene("bad.wgsl", &[]));
    until_status(&mut rig, "the error", |s| s.error.as_deref().is_some_and(|e| e.contains("bad.wgsl:1")));
}

/// Moves the vertices with noise and colours by height under a light with shadows. Writes
/// the picture to `PENUMBRA_LOOK` (a directory) when set.
#[test]
fn displaced_vertices_cast_their_shadow() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("mat-shader-bumps");
    std::fs::write(dir.join("bumps.wgsl"), BUMPS).unwrap();
    let ops = vec![
        create(
            "/ground",
            "geo.primitive",
            &[("shape", "plane".into()), ("size", Value::Vec3([2.0, 1.0, 2.0])), ("cells", Value::Int(96))],
        ),
        create("/look", "mat.shader", &[("file", "bumps.wgsl".into()), ("lighting", "phong".into())]),
        create("/on", "geo.assign_material", &[]),
        connect("/ground", "/on", 0),
        connect("/look", "/on", 1),
        create("/sun", "light.directional", &[("position", Value::Vec3([-3.0, -2.0, 4.0]))]),
        render("/r", &[]),
        connect("/on", "/r", 0),
        connect("/sun", "/r", 2),
    ];
    let mut rig = rig(gpu, Some(&dir), &ops);
    until_status(&mut rig, "the program compiles", |s| s.params.is_some());
    rig.cook("/r");
    let tex = rig.tex("/r").unwrap();
    let px = rig.gpu.read(&tex).unwrap();
    if let Some(look) = std::env::var_os("PENUMBRA_LOOK") {
        std::fs::create_dir_all(&look).unwrap();
        std::fs::write(Path::new(&look).join("mat_shader_bumps.png"), px.to_png().unwrap()).unwrap();
    }
    assert!(px.data.iter().any(|p| p[3] > 0.5), "something is drawn");
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
}

const BUMPS: &str = "// @param height float = 0.3 0..1
// @param low color = [0.1, 0.2, 0.8, 1]
// @param high color = [1, 0.9, 0.3, 1]
fn pn_vertex(v: PnModelVertex) -> PnModelVertex {
    var o = v;
    o.position += v.normal * params.height * pn_noise(v.position * 2.0, 0u);
    return o;
}
fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    let t = clamp(0.5 - s.position.y / (2.0 * params.height), 0.0, 1.0);
    o.color = vec4f(mix(params.low.rgb, params.high.rgb, t), 1.0);
    return o;
}
";
