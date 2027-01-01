//! Options of the picture filters on WARP, each in a graph: the soft limit, the level on the
//! brightness.

use penumbra_core::Value;
use penumbra_gpu::{Gpu, Pixels};

use super::{Rig, connect, create, gpu, scratch};

type Params<'a> = &'a [(&'a str, Value)];

/// A `w` x `h` picture whose pixels are the WGSL expression `body` gives for `x` and `y`, the
/// pixel's column and row as `f32`, through a node of `kind`.
fn through(gpu: &Gpu, name: &str, body: &str, [w, h]: [i64; 2], kind: &str, params: Params) -> Pixels {
    let dir = scratch(name);
    let shader = format!(
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f {{
            let x = floor(v.pos.x);
            let y = floor(v.pos.y);
            return {body};
        }}"
    );
    std::fs::write(dir.join("src.wgsl"), shader).unwrap();
    let ops = [
        create(
            "/src",
            "tex.shader",
            &[
                ("file", "src.wgsl".into()),
                ("resolution", "custom".into()),
                ("width", Value::Int(w)),
                ("height", Value::Int(h)),
                ("format", "32f".into()),
            ],
        ),
        create("/n", kind, params),
        connect("/src", "/n", 0),
    ];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let px = rig.pixels("/n");
    let s = rig.cooker.status(rig.id("/n")).unwrap();
    assert!(s.error.is_none(), "{kind}: {s:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    px
}

fn near(a: [f32; 4], b: [f32; 4], tolerance: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

#[test]
fn a_soft_limit_approaches_max_without_a_kink() {
    let Some(gpu) = gpu() else { return };
    fn soft(more: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
        let mut p = vec![("mode", "soft".into())];
        p.extend(more.iter().cloned());
        p
    }
    // Grey from 0 to 4 in steps of 1/32.
    let grey = "vec4f(vec3f(x / 32.0), 1.0)";
    let px = through(&gpu, "soft_grey", grey, [129, 1], "tex.limit", &soft(&[]));
    let row: Vec<f32> = (0..129).map(|x| px.get(x, 0).unwrap()[0]).collect();
    for (i, v) in row.iter().enumerate() {
        let x = i as f32 / 32.0;
        if x <= 0.5 {
            assert!((v - x).abs() < 1e-3, "{x} stays: {v}");
        } else {
            let want = 1.0 - 0.5 * (-(x - 0.5) / 0.5).exp();
            assert!((v - want).abs() < 1e-3 && *v <= 1.0, "{x}: {v}, want {want}");
        }
    }
    // Always rising, and no step in the slope where the bend begins.
    assert!(row.windows(2).all(|p| p[1] >= p[0]));
    let slope = |i: usize| (row[i + 1] - row[i]) * 32.0;
    assert!((slope(15) - 1.0).abs() < 0.03 && slope(16) > 0.95, "{} {}", slope(15), slope(16));

    // The straight colour counts: half transparent, the same colour comes out, and alpha stays.
    let orange = "vec4f(vec3f(4.0, 1.0, 0.25) * (1.0 - 0.5 * x), 1.0 - 0.5 * x)";
    let px = through(&gpu, "soft_orange", orange, [3, 1], "tex.limit", &soft(&[]));
    for (x, a) in [(0, 1.0), (1, 0.5), (2, 0.0)] {
        let p = px.get(x, 0).unwrap();
        assert!(near(p, [0.9995 * a, 0.816 * a, 0.25 * a, a], 2e-3), "{p:?}");
    }
    // `soft` 0 is a clamp.
    let px = through(&gpu, "soft_hard", orange, [1, 1], "tex.limit", &soft(&[("soft", Value::Float(0.0))]));
    assert!(near(px.get(0, 0).unwrap(), [1.0, 1.0, 0.25, 1.0], 1e-3));

    // Below `min` a value stops hard; a range below zero keeps what lies in it.
    let dark = "vec4f(-3.0, -0.5, x * -0.25, 1.0)";
    let min = soft(&[("min", Value::Float(-1.0))]);
    let px = through(&gpu, "soft_min", dark, [2, 1], "tex.limit", &min);
    assert!(near(px.get(1, 0).unwrap(), [-1.0, -0.5, -0.25, 1.0], 1e-3), "{:?}", px.get(1, 0));
    // A range that lies below black altogether, and one turned round.
    for (lo, hi) in [(-2.0, -1.0), (0.25, 0.75), (0.75, 0.25), (0.0, 0.0)] {
        let p = soft(&[("min", Value::Float(lo)), ("max", Value::Float(hi))]);
        let px = through(&gpu, "soft_range", "vec4f(x - 4.0, 0.0, 9.0, 1.0)", [9, 1], "tex.limit", &p);
        for p in &px.data {
            let (lo, hi) = (lo as f32, hi.max(lo) as f32);
            assert!(p[..3].iter().all(|c| *c >= lo - 1e-3 && *c <= hi + 1e-3), "{lo} to {hi}: {p:?}");
        }
    }
    // Infinity ends at max, and alpha stops without a bend: an opaque picture stays opaque.
    let hot = "vec4f(bitcast<f32>(0x7f800000u + u32(x * 0.0)), 1.0, 0.0, 1.0)";
    let px = through(&gpu, "soft_inf", hot, [1, 1], "tex.limit", &soft(&[("alpha", Value::Bool(true))]));
    let p = px.get(0, 0).unwrap();
    assert!(near(p, [1.0, 0.816, 0.0, 1.0], 1e-3), "{p:?}");
}

#[test]
fn a_level_on_the_luminance_keeps_hue_and_saturation() {
    let Some(gpu) = gpu() else { return };
    let run = |name: &str, body: &str, params: Params| {
        let mut p = vec![("mode", "luminance".into())];
        p.extend(params.iter().cloned());
        through(&gpu, name, body, [4, 1], "tex.level", &p)
    };
    let luma = |p: [f32; 4]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    // An orange, the same darker, the same half transparent, and a transparent pixel.
    let orange = "array<vec4f, 4>(vec4f(0.8, 0.4, 0.1, 1.0), vec4f(0.08, 0.04, 0.01, 1.0), \
        vec4f(0.4, 0.2, 0.05, 0.5), vec4f(0.0))[i32(x)]";
    // Left alone, it is the input.
    let px = run("level_same", orange, &[]);
    assert!(near(px.get(0, 0).unwrap(), [0.8, 0.4, 0.1, 1.0], 1e-3));
    assert!(near(px.get(1, 0).unwrap(), [0.08, 0.04, 0.01, 1.0], 1e-4));
    assert!(near(px.get(2, 0).unwrap(), [0.4, 0.2, 0.05, 0.5], 1e-3));
    let steps: [(&str, Params, f32); 4] = [
        ("level_gamma", &[("gamma", Value::Float(2.0))], 0.463_35_f32.sqrt()),
        ("level_contrast", &[("contrast", Value::Float(0.5))], 0.481_68),
        ("level_black", &[("black", Value::Float(0.25)), ("white", Value::Float(0.75))], 0.426_7),
        ("level_invert", &[("invert", Value::Bool(true))], 0.536_65),
    ];
    for (name, params, want) in steps {
        let px = run(name, orange, params);
        let p = px.get(0, 0).unwrap();
        assert!((luma(p) - want).abs() < 2e-3, "{name}: {} for {want}", luma(p));
        assert!((p[1] / p[0] - 0.5).abs() < 2e-3 && (p[2] / p[0] - 0.125).abs() < 2e-3, "{name}: {p:?}");
        assert!(near(px.get(2, 0).unwrap(), p.map(|c| c * 0.5), 2e-3), "{name}: straight colour counts");
        assert_eq!(px.get(3, 0).unwrap(), [0.0; 4], "{name}: nothing stays nothing");
    }
    // Black has no hue: what the steps lift it to is grey. Just above black the grey prevails,
    // and no channel jumps.
    let dark = "vec4f(vec3f(1.0, 0.0, 0.0) * x * 0.0004, 1.0)";
    let px = run("level_dark", dark, &[("invert", Value::Bool(true))]);
    assert!(near(px.get(0, 0).unwrap(), [1.0; 4], 1e-3), "{:?}", px.get(0, 0));
    assert!(px.data.windows(2).all(|p| (p[1][0] - p[0][0]).abs() < 0.4), "{:?}", px.data);
    assert!(px.data.iter().all(|p| (luma(*p) - 1.0).abs() < 2e-3), "{:?}", px.data);
    // Negative and infinite values give finite ones, never below 0.
    let odd = "array<vec4f, 4>(vec4f(1.0, -0.3, 0.0, 1.0), vec4f(-1.0, -1.0, -1.0, 1.0), \
        vec4f(bitcast<f32>(0x7f800000u + u32(x * 0.0)), 0.0, 0.0, 1.0), vec4f(0.1, 0.1, 0.1, 1.0))[i32(x)]";
    let px = run("level_odd", odd, &[("contrast", Value::Float(2.0))]);
    assert!(px.data.iter().flatten().all(|c| !c.is_nan() && *c >= 0.0), "{:?}", px.data);
}
