//! `tex.ramp` on WARP, each in a graph: where the colours lie once the ramp is moved, repeated,
//! mirrored or turned around another centre, and that repeats finer than a pixel average out.

use penumbra_core::Value;
use penumbra_gpu::{Gpu, Pixels};

use super::{Rig, create, gpu};

/// A black to white ramp of `w` x `h` pixels with `more` set.
fn ramp(gpu: &Gpu, [w, h]: [i64; 2], more: &[(&str, Value)]) -> Pixels {
    let mut params = vec![("width", Value::Int(w)), ("height", Value::Int(h)), ("format", "32f".into())];
    params.extend(more.iter().cloned());
    let mut rig = Rig::new(gpu.clone(), None, &[create("/r", "tex.ramp", &params)]);
    let px = rig.pixels("/r");
    let s = rig.cooker.status(rig.id("/r")).unwrap();
    assert!(s.error.is_none(), "{s:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    assert!(px.data.iter().flatten().all(|v| v.is_finite()));
    px
}

fn f(v: f64) -> Value {
    Value::Float(v)
}

fn row(px: &Pixels) -> Vec<f32> {
    (0..px.width).map(|x| px.get(x, 0).unwrap()[0]).collect()
}

/// The values of `got` are those `want` gives for each pixel's place from 0 to 1, apart from the
/// pixels next to a jump, which `skip` names.
fn follows(got: &[f32], want: impl Fn(f64) -> f64, skip: impl Fn(f64) -> bool) {
    let n = got.len() as f64;
    for (i, v) in got.iter().enumerate() {
        let t = (i as f64 + 0.5) / n;
        if !skip(t) {
            assert!((f64::from(*v) - want(t)).abs() < 0.01, "at {t}: {v}, want {}", want(t));
        }
    }
}

#[test]
fn a_ramp_repeats_moves_and_holds_or_mirrors_past_its_ends() {
    let Some(gpu) = gpu() else { return };
    let size = [512, 1];
    let extend = |e: &str| ("extend", Value::from(e));
    let none = |_: f64| false;
    let jump = |u: f64| !(0.02..0.98).contains(&u.rem_euclid(1.0));

    let held = ramp(&gpu, size, &[("repeat", f(2.0)), ("phase", f(0.5))]);
    follows(&row(&held), |t| (t * 2.0 - 0.5).clamp(0.0, 1.0), none);
    let repeated = ramp(&gpu, size, &[("repeat", f(3.0)), ("phase", f(0.25)), extend("repeat")]);
    follows(&row(&repeated), |t| (t * 3.0 - 0.25).rem_euclid(1.0), |t| jump(t * 3.0 - 0.25));
    let mirrored = ramp(&gpu, size, &[("repeat", f(3.0)), ("phase", f(0.25)), extend("mirror")]);
    follows(&row(&mirrored), |t| 1.0 - (1.0 - (t * 3.0 - 0.25).rem_euclid(2.0)).abs(), none);

    // A phase runs on without a jump: whole lengths later, and after days, the picture is the same.
    for (e, length) in [("repeat", 1.0), ("mirror", 2.0)] {
        let at = |phase: f64| row(&ramp(&gpu, size, &[("repeat", f(3.0)), ("phase", f(phase)), extend(e)]));
        let first = at(0.25);
        for later in [0.25 + length, 0.25 - length, 0.25 + length * 1e7] {
            let now = at(later);
            let worst = first.iter().zip(&now).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 1e-3, "{e} at {later}: {worst}");
        }
    }

    // Upwards on a vertical one.
    let up = ramp(&gpu, [1, 256], &[("shape", "vertical".into()), ("phase", f(0.5))]);
    assert!(up.get(0, 64).unwrap()[0] > 0.2 && up.get(0, 200).unwrap()[0] == 0.0);
}

/// The values on a circle of half the radius around `center`, by the turn counter-clockwise from
/// the right.
fn around(px: &Pixels, center: [f64; 2], steps: usize) -> Vec<f32> {
    let (w, h) = (f64::from(px.width), f64::from(px.height));
    (0..steps)
        .map(|i| {
            let a = (i as f64 + 0.5) / steps as f64 * std::f64::consts::TAU;
            let (x, y) = (center[0] * w + a.cos() * h * 0.25, center[1] * h - a.sin() * h * 0.25);
            px.get(x as u32, y as u32).unwrap()[0]
        })
        .collect()
}

#[test]
fn a_sweep_has_one_line_at_the_right_and_closes_when_repeated() {
    let Some(gpu) = gpu() else { return };
    let sweep = |more: &[(&str, Value)]| {
        let mut p = vec![("shape", Value::from("circular"))];
        p.extend(more.iter().cloned());
        ramp(&gpu, [256, 256], &p)
    };
    let plain = around(&sweep(&[]), [0.5, 0.5], 64);
    assert!(plain[0] < 0.03 && plain[63] > 0.97 && plain.windows(2).all(|p| p[1] > p[0]), "{plain:?}");

    // Mirrored twice there is no line anywhere, neither at the right nor where the phase turned it.
    for phase in [0.0, 0.3] {
        let px = sweep(&[("repeat", f(2.0)), ("extend", "mirror".into()), ("phase", f(phase))]);
        let v = around(&px, [0.5, 0.5], 64);
        let step = (0..64).map(|i| (v[i] - v[(i + 1) % 64]).abs()).fold(0.0, f32::max);
        assert!(step < 0.06, "phase {phase}: a step of {step}");
    }
    // Three repeats have three lines, one of them where the sweep starts, and no fourth.
    let px = sweep(&[("repeat", f(3.0)), ("extend", "repeat".into())]);
    let v = around(&px, [0.5, 0.5], 96);
    let lines: Vec<usize> = (0..96).filter(|&i| (v[i] - v[(i + 1) % 96]).abs() > 0.5).collect();
    assert_eq!(lines, [31, 63, 95]);

    // Held, the phase turns the whole sweep: half a length is half a turn.
    let px = sweep(&[("phase", f(0.5))]);
    let v = around(&px, [0.5, 0.5], 64);
    assert!(v[31] > 0.95 && v[32] < 0.05 && (v[0] - 0.5).abs() < 0.03, "{v:?}");

    // Another centre, for the sweep and for the rings.
    let px = sweep(&[("center", Value::Vec2([0.6, 0.4]))]);
    let v = around(&px, [0.6, 0.4], 64);
    assert!(v[0] < 0.03 && v[63] > 0.97, "{v:?}");
    let rings = ramp(&gpu, [256, 128], &[("shape", "radial".into()), ("center", Value::Vec2([0.25, 0.5]))]);
    let at = |x: u32| rings.get(x, 64).unwrap()[0];
    assert!(at(64) < 0.02 && (at(96) - 0.5).abs() < 0.02 && at(200) == 1.0);
}

#[test]
fn repeats_finer_than_a_pixel_are_their_average() {
    let Some(gpu) = gpu() else { return };
    for (shape, size) in [("horizontal", [64, 1]), ("vertical", [1, 64]), ("radial", [64, 64])] {
        for (extend, repeat) in
            [("repeat", 64.0), ("repeat", 97.3), ("repeat", 1024.0), ("mirror", 200.0), ("repeat", 1e9)]
        {
            let px = ramp(
                &gpu,
                size,
                &[
                    ("shape", shape.into()),
                    ("extend", extend.into()),
                    ("repeat", f(repeat)),
                    ("phase", f(0.1)),
                ],
            );
            for p in &px.data {
                assert!((p[0] - 0.5).abs() < 0.08 && p[3] == 1.0, "{shape} {extend} {repeat}: {p:?}");
            }
        }
    }
}

#[test]
fn bands_light_above_one_and_transparency_survive_repeats() {
    let Some(gpu) = gpu() else { return };
    let bands = ramp(
        &gpu,
        [80, 1],
        &[
            ("palette", "ff0000 00ff00 0000ff ffffff".into()),
            ("steps", true.into()),
            ("repeat", f(2.0)),
            ("extend", "repeat".into()),
        ],
    );
    for (x, want) in
        [(5, [1.0, 0.0, 0.0]), (15, [0.0, 1.0, 0.0]), (45, [1.0, 0.0, 0.0]), (65, [0.0, 0.0, 1.0])]
    {
        assert_eq!(bands.get(x, 0).unwrap()[..3], want, "{x}");
    }
    let keys = ("keys", Value::from("0 4 -1 0 0.5\n1 4 -1 0 0.5"));
    let px = ramp(&gpu, [9, 9], &[keys, ("repeat", f(2.5)), ("extend", "repeat".into()), ("phase", f(0.7))]);
    assert!(px.data.iter().all(|p| *p == [2.0, -0.5, 0.0, 0.5]), "{:?}", px.data[0]);
    // One pixel, no repeats, and values that are no use.
    for shape in ["horizontal", "radial", "circular"] {
        for (repeat, phase) in [(0.0, 0.5), (-3.0, 1e300), (1e300, -1e300)] {
            for extend in ["hold", "repeat", "mirror"] {
                let p = [
                    ("shape", shape.into()),
                    ("repeat", f(repeat)),
                    ("phase", f(phase)),
                    ("extend", extend.into()),
                    ("center", Value::Vec2([-1e30, 1e30])),
                ];
                ramp(&gpu, [1, 1], &p);
            }
        }
    }
}
