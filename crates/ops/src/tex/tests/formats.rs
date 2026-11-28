//! `format` on the built-in pass nodes and on `tex.shader`, on WARP: each of 8, 16f and 32f is
//! the texture format written, 8 clips to 0 to 1, a change re-renders, a node without the param
//! writes 16f, a fold keeps 16f between its layers when it writes 8, and 32f falls back to 16f
//! with a warning where the GPU cannot render it.

use std::time::{Duration, Instant};

use penumbra_core::Value;
use penumbra_gpu::{BYTE_FORMAT, FLOAT_FORMAT, FORMAT, Gpu, Tex, TextureFormat};
use penumbra_graph::Op;

use super::{Rig, connect, create, gpu, scratch, set};

/// A 4 x 2 `tex.constant` of `rgb` (alpha 1), `format` set when given.
fn constant(path: &str, rgb: [f64; 3], format: Option<&str>) -> Op {
    let mut params = vec![
        ("color", Value::Vec4([rgb[0], rgb[1], rgb[2], 1.0])),
        ("width", Value::Int(4)),
        ("height", Value::Int(2)),
    ];
    if let Some(f) = format {
        params.push(("format", f.into()));
    }
    create(path, "tex.constant", &params)
}

/// Cooks `path` until its output is of `format`; a format other than 16f compiles in a job.
fn cook_until_format(rig: &mut Rig, path: &str, format: TextureFormat) -> Tex {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut after = 0;
    loop {
        let t = rig.cook_until_new(path, after);
        if t.format() == format {
            return t;
        }
        after = rig.version(path);
        assert!(Instant::now() < deadline, "{path} never wrote {format:?}, still {:?}", t.format());
    }
}

fn first_pixel(gpu: &Gpu, tex: &Tex) -> [f32; 4] {
    gpu.read(tex).unwrap().get(0, 0).unwrap()
}

fn close(a: [f32; 4], b: [f32; 4], tolerance: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

fn no_warning(rig: &Rig, path: &str) {
    let s = rig.cooker.status(rig.id(path)).unwrap();
    assert!(s.warning.is_none() && s.error.is_none(), "{path}: {s:?}");
}

#[test]
fn each_format_is_written_and_8_clips_to_0_to_1() {
    let Some(gpu) = gpu() else { return };
    let rgb = [2.0, 0.5, -0.25];
    for (name, format, want, tolerance) in [
        ("16f", FORMAT, [2.0, 0.5, -0.25, 1.0], 0.0),
        ("32f", FLOAT_FORMAT, [2.0, 0.5, -0.25, 1.0], 0.0),
        // sRGB-encoded 8 bits: 0.5 comes back within a step of the curve there.
        ("8", BYTE_FORMAT, [1.0, 0.5, 0.0, 1.0], 0.003),
    ] {
        let mut rig = Rig::new(gpu.clone(), None, &[constant("/c", rgb, Some(name))]);
        let tex = cook_until_format(&mut rig, "/c", format);
        assert_eq!(tex.size(), (4, 2));
        let px = first_pixel(&gpu, &tex);
        assert!(close(px, want, tolerance), "{name}: {px:?}");
        no_warning(&rig, "/c");
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
}

#[test]
fn a_node_without_the_param_writes_16f_and_a_change_renders_again() {
    let Some(gpu) = gpu() else { return };
    // As in a project saved before the param existed: no `format` on either node.
    let ops = [
        constant("/c", [0.25, 1.5, 0.75], None),
        create("/l", "tex.level", &[("brightness", Value::Float(2.0))]),
        connect("/c", "/l", 0),
    ];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    let tex = rig.cook_until_new("/l", 0);
    assert_eq!(tex.format(), FORMAT);
    assert_eq!(first_pixel(&gpu, &tex), [0.5, 3.0, 1.5, 1.0]);

    rig.edit(&[set("/l.format", "8".into())]);
    let tex = cook_until_format(&mut rig, "/l", BYTE_FORMAT);
    assert!(close(first_pixel(&gpu, &tex), [0.5, 1.0, 1.0, 1.0], 0.003));
    no_warning(&rig, "/l");

    // Back to 16f: at once, from the pass every tex.level shares.
    let before = rig.version("/l");
    rig.edit(&[set("/l.format", "16f".into())]);
    let tex = rig.cook_until_new("/l", before);
    assert_eq!(tex.format(), FORMAT);
    assert_eq!(first_pixel(&gpu, &tex), [0.5, 3.0, 1.5, 1.0]);

    // And 8 again: compiled before, so it comes from the GPU's cache.
    rig.edit(&[set("/l.format", "8".into())]);
    let tex = cook_until_format(&mut rig, "/l", BYTE_FORMAT);
    assert_eq!(tex.bytes(), 4 * 4 * 2);
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
}

#[test]
fn a_composite_in_8_keeps_16f_between_its_layers() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        constant("/a", [0.6, 0.0, 0.0], None),
        constant("/b", [0.6, 0.0, 0.0], None),
        constant("/c", [-0.5, 0.0, 0.0], None),
        create("/comp", "tex.composite", &[("op", "add".into()), ("format", "8".into())]),
        connect("/a", "/comp", 0),
        connect("/b", "/comp", 1),
        connect("/c", "/comp", 2),
    ];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    let tex = cook_until_format(&mut rig, "/comp", BYTE_FORMAT);
    // 0.6 + 0.6 - 0.5. Clipped to 1 after the first step, it would be 0.5.
    let red = first_pixel(&gpu, &tex)[0];
    assert!((red - 0.7).abs() < 0.005, "{red}");
}

#[test]
fn a_shader_in_8_clips_to_0_to_1() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("format_shader_8");
    std::fs::write(
        dir.join("bright.wgsl"),
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(2.0, 0.5, -1.0, 1.0); }",
    )
    .unwrap();
    let ops = [create(
        "/s",
        "tex.shader",
        &[
            ("file", "bright.wgsl".into()),
            ("resolution", "custom".into()),
            ("width", Value::Int(4)),
            ("height", Value::Int(2)),
            ("format", "8".into()),
        ],
    )];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let tex = cook_until_format(&mut rig, "/s", BYTE_FORMAT);
    assert!(close(first_pixel(&gpu, &tex), [1.0, 0.5, 0.0, 1.0], 0.003));
    no_warning(&rig, "/s");
}

#[test]
fn a_builtin_in_32f_falls_back_to_16f_with_a_warning_without_float_filtering() {
    let Ok(gpu) = Gpu::headless_without_float_filtering(penumbra_gpu::AdapterChoice::Software) else {
        return;
    };
    let mut rig = Rig::new(gpu.clone(), None, &[constant("/c", [2.0, 0.5, 0.25], Some("32f"))]);
    let tex = rig.cook_until_new("/c", 0);
    assert_eq!(tex.format(), FORMAT);
    assert_eq!(first_pixel(&gpu, &tex), [2.0, 0.5, 0.25, 1.0]);
    let warning = rig.cooker.status(rig.id("/c")).unwrap().warning.unwrap_or_default();
    assert!(warning.contains("cannot filter or render 32-bit floats, so the node writes 16f"), "{warning}");
    assert_eq!(gpu.errors().count, 0);
}
