//! `tex.bloom` on WARP, in a graph: where the light goes and how far, what stays unchanged, and
//! how the glow follows the picture over time.

use penumbra_core::{LatePolicy, Rate, ShowClock, Value};
use penumbra_gpu::{Gpu, Pixels};

use super::blur::source;
use super::{Rig, connect, create, gpu, scratch, set};

type Params<'a> = &'a [(&'a str, Value)];

fn rig(gpu: &Gpu, name: &str, body: &str, size: [i64; 2], params: Params) -> Rig {
    let dir = scratch(name);
    let mut all = vec![("format", Value::from("32f"))];
    all.extend(params.iter().cloned());
    let ops = [source(&dir, "/src", body, size), create("/b", "tex.bloom", &all), connect("/src", "/b", 0)];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    // Once the 32f pass has compiled.
    while rig.cook_until_new("/b", 0).format() != penumbra_gpu::FLOAT_FORMAT {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    rig
}

/// The picture `body` gives for `x` and `y`, in pixels, with its glow.
fn bloom(gpu: &Gpu, name: &str, body: &str, size: [i64; 2], params: Params) -> Pixels {
    let mut rig = rig(gpu, name, body, size, params);
    let px = rig.pixels("/b");
    let s = rig.cooker.status(rig.id("/b")).unwrap();
    assert!(s.error.is_none() && s.warning.is_none(), "{s:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    px
}

fn glow(more: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut p =
        vec![("mode", Value::from("glow")), ("threshold", Value::Float(0.0)), ("soft", Value::Float(0.0))];
    p.extend(more.iter().cloned());
    p
}

fn red(px: &Pixels) -> Vec<f64> {
    px.data.iter().map(|p| f64::from(p[0])).collect()
}

/// The sum of the red channel and its centre, in pixels.
fn light(px: &Pixels) -> (f64, [f64; 2]) {
    let w = px.width as usize;
    let (mut sum, mut at) = (0.0, [0.0; 2]);
    for (i, r) in red(px).into_iter().enumerate() {
        sum += r;
        at[0] += r * ((i % w) as f64 + 0.5);
        at[1] += r * ((i / w) as f64 + 0.5);
    }
    (sum, at.map(|a| a / sum))
}

#[test]
fn without_strength_the_picture_passes_unchanged() {
    let Some(gpu) = gpu() else { return };
    let body = "vec4f(x * 0.5 - 2.0, y, 0.25, 1.0) * select(1.0, 0.5, x > 9.0) * f32(y > 3.0)";
    let input = bloom(&gpu, "bloom_off", body, [33, 17], &[("strength", Value::Float(0.0))]);
    for y in 0..17u32 {
        for x in 0..33u32 {
            let k = if x > 9 { 0.5 } else { 1.0 } * if y > 3 { 1.0 } else { 0.0 };
            let want = [(x as f32 * 0.5 - 2.0) * k, y as f32 * k, 0.25 * k, k];
            assert_eq!(input.get(x, y).unwrap(), want, "{x} {y}");
        }
    }
    // Nor does a picture change in which nothing reaches the threshold, in any mode on it.
    for mode in ["screen", "add"] {
        let p = [("mode", mode.into()), ("strength", Value::Float(4.0))];
        let px = bloom(&gpu, "bloom_off", "vec4f(0.5, 0.4, 0.1, 1.0)", [20, 9], &p);
        assert!(px.data.iter().all(|c| *c == [0.5, 0.4, 0.1, 1.0]), "{mode}");
    }
    // White stays white on the screen, whatever glows.
    let px = bloom(&gpu, "bloom_off", "vec4f(1.0)", [20, 9], &[("strength", Value::Float(4.0))]);
    assert!(px.data.iter().all(|c| *c == [1.0; 4]));
}

#[test]
fn a_light_keeps_its_place_and_amount_wherever_it_stands() {
    let Some(gpu) = gpu() else { return };
    // Odd sizes at many levels, and a light that stands on each phase of them.
    let size = [257i64, 203];
    for x in [120, 121, 122, 123, 127] {
        let body = format!("vec4f(f32(x == {x}.0 && y == 101.0) * 1000.0)");
        let px = bloom(&gpu, "bloom_place", &body, size, &glow(&[("size", Value::Float(0.16))]));
        let (sum, at) = light(&px);
        assert!((sum / 1000.0 - 1.0).abs() < 0.01, "{x}: {sum}");
        assert!((at[0] - (f64::from(x) + 0.5)).abs() < 0.1 && (at[1] - 101.5).abs() < 0.1, "{x}: {at:?}");
        // About as round as it is wide, and without steps from one pixel to the next.
        let r = |dx: i32, dy: i32| px.get((x + dx) as u32, (101 + dy) as u32).unwrap()[0];
        for d in [8, 16, 24] {
            let diagonal = (f64::from(d) * std::f64::consts::FRAC_1_SQRT_2).round() as i32;
            for other in [r(0, d), r(-d, 0), r(0, -d), r(diagonal, diagonal)] {
                assert!((other / r(d, 0) - 1.0).abs() < 0.2, "{x} {d}: {other} and {}", r(d, 0));
            }
        }
        for d in 8..40 {
            assert!(r(d + 1, 0) < r(d, 0) * 1.01, "{x}: the glow only falls, {d}");
            assert!(r(d + 1, 0) > r(d, 0) * 0.5, "{x}: no step at {d}");
        }
    }
}

#[test]
fn a_small_light_drifting_by_parts_of_a_pixel_does_not_flicker() {
    let Some(gpu) = gpu() else { return };
    // A soft-edged dot five pixels wide, no brighter than white, with the default threshold.
    let found: Vec<(f64, [f64; 2])> = (0..=16)
        .map(|i| {
            let at = 90.0 + f64::from(i) * 0.25;
            let body = format!("vec4f(clamp(3.0 - length(vec2f(x + 0.5 - {at:.2}, y - 60.25)), 0.0, 1.0))");
            light(&bloom(
                &gpu,
                "bloom_drift",
                &body,
                [180, 120],
                &[("mode", "glow".into()), ("size", Value::Float(0.3))],
            ))
        })
        .collect();
    let mean = found.iter().map(|(sum, _)| sum).sum::<f64>() / found.len() as f64;
    for (i, (sum, at)) in found.iter().enumerate() {
        assert!((sum / mean - 1.0).abs() < 0.03, "{i}: {found:?}");
        assert!((at[0] - 90.0 - i as f64 * 0.25).abs() < 0.15, "{i}: {found:?}");
    }
}

#[test]
fn the_edges_do_not_count() {
    let Some(gpu) = gpu() else { return };
    // A light near each corner of a small picture, and the same far from the edges of a large one,
    // moved by a whole pixel of every level. The same reach in pixels.
    let light = |[w, h]: [i64; 2], x: i32, y: i32| {
        let body = format!("vec4f(f32(x == {x}.0 && y == {y}.0) * 1000.0)");
        bloom(&gpu, "bloom_edges", &body, [w, h], &glow(&[("size", Value::Float(30.0 / w as f64))]))
    };
    for (x, y) in [(2, 3), (72, 3), (72, 37), (0, 40)] {
        let small = light([75, 41], x, y);
        let large = light([331, 297], x + 128, y + 128);
        for py in 0..41 {
            for px in 0..75 {
                let [a, b] = [small.get(px, py), large.get(px + 128, py + 128)].map(|c| c.unwrap()[0]);
                assert!((a - b).abs() < 0.01 * a.max(0.05), "{x} {y}, {px} {py}: {a} {b}");
            }
        }
    }
}

#[test]
fn the_glow_is_as_wide_as_its_size_at_any_resolution() {
    let Some(gpu) = gpu() else { return };
    // Half the light lies within this share of the longer side, and nearly all within `size`.
    let spread = |n: i64, size: f64| -> [f64; 2] {
        // A disc as large as the picture's 50th.
        let body = format!("vec4f(f32(length(vec2f(x, y) + 0.5 - {0}.0) < {0}.0 / 25.0) * 8.0)", n / 2);
        let px = bloom(&gpu, "bloom_wide", &body, [n, n], &glow(&[("size", Value::Float(size))]));
        let mut by_radius: Vec<(f64, f64)> = red(&px)
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let at = |k: usize| k as f64 + 0.5 - n as f64 / 2.0;
                (at(i % n as usize).hypot(at(i / n as usize)) / n as f64, r)
            })
            .collect();
        by_radius.sort_by(|a, b| a.0.total_cmp(&b.0));
        let all: f64 = by_radius.iter().map(|(_, r)| r).sum();
        let within = |share: f64| {
            let mut sum = 0.0;
            by_radius
                .iter()
                .find(|(_, r)| {
                    sum += r;
                    sum >= all * share
                })
                .map_or(0.0, |(d, _)| *d)
        };
        [within(0.5), within(0.98)]
    };
    for size in [0.15, 0.2, 0.3] {
        let sides = [180, 256, 300, 512];
        let found = sides.map(|n| spread(n, size));
        for (n, [half, most]) in sides.into_iter().zip(found) {
            // A tenth, and a pixel of the disc.
            let near = |a: f64, b: f64| (a - b).abs() < 0.1 * b + 1.0 / n as f64;
            assert!(near(half, found[3][0]) && near(most, found[3][1]), "{size}: {found:?}");
            assert!(most > 0.6 * size && most < 1.3 * size, "{size}: {found:?}");
        }
    }
}

#[test]
fn the_glow_grows_without_a_jump() {
    let Some(gpu) = gpu() else { return };
    let body = "vec4f(f32(x > 40.0 && x < 60.0 && y > 25.0 && y < 40.0))";
    let mut rig = rig(&gpu, "bloom_grow", body, [100, 64], &glow(&[("size", Value::Float(0.0))]));
    let mut before = rig.pixels("/b");
    for i in 1..=100 {
        let version = rig.version("/b");
        rig.edit(&[set("/b.size", Value::Float(f64::from(i) * 0.01))]);
        let tex = rig.cook_until_new("/b", version);
        let now = gpu.read(&tex).unwrap();
        for (a, b) in before.data.iter().zip(&now.data) {
            assert!((a[0] - b[0]).abs() < 0.13, "{i}: {} to {}", a[0], b[0]);
        }
        before = now;
    }
}

#[test]
fn a_light_glows_in_its_colour_from_the_threshold_on() {
    let Some(gpu) = gpu() else { return };
    // An even picture is as bright as its glow, in the middle.
    let middle = |color: &str, params: Params| {
        let mut p = vec![("mode", Value::from("glow")), ("size", Value::Float(0.1))];
        p.extend(params.iter().cloned());
        let px = bloom(&gpu, "bloom_threshold", color, [64, 64], &p);
        px.get(32, 32).unwrap()
    };
    let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01 * b.max(1.0));
    for (color, want) in [
        ("vec4f(0.5, 0.1, 0.1, 1.0)", [0.0; 4]),
        // Blue glows as red does, though it is a tenth as bright to the eye.
        ("vec4f(0.1, 0.0, 1.0, 1.0)", [0.1, 0.0, 1.0, 1.0]),
        ("vec4f(8.0, 2.0, -3.0, 1.0)", [8.0, 2.0, 0.0, 1.0]),
        ("vec4f(0.75, 0.3, 0.0, 1.0)", [0.375, 0.15, 0.0, 0.375]),
        // Half transparent: half the glow of the opaque picture.
        ("vec4f(0.5, 0.25, 0.0, 0.5)", [0.5, 0.25, 0.0, 0.5]),
        // Light without cover, as another glow adds it.
        ("vec4f(0.25, 0.0, 0.0, 0.0)", [0.25, 0.0, 0.0, 0.25]),
    ] {
        let got = middle(color, &[]);
        assert!(near(got, want), "{color}: {got:?}, want {want:?}");
    }
    let hard = [("soft", Value::Float(0.0)), ("threshold", Value::Float(0.6))];
    assert!(near(middle("vec4f(0.59, 0.1, 0.0, 1.0)", &hard), [0.0; 4]));
    assert!(near(middle("vec4f(0.61, 0.1, 0.0, 1.0)", &hard), [0.61, 0.1, 0.0, 0.61]));
    let tint = [("color", Value::Vec4([1.0, 0.5, 0.0, 0.5])), ("strength", Value::Float(3.0))];
    assert!(near(middle("vec4f(1.0)", &tint), [1.5, 0.75, 0.0, 1.0]));
}

#[test]
fn the_screen_never_passes_white_and_the_sum_does() {
    let Some(gpu) = gpu() else { return };
    let body = "select(vec4f(0.3, 0.2, 0.1, 1.0), vec4f(0.9, 1.0, 20.0, 1.0), x > 30.0 && x < 60.0)";
    let of = |mode: &str| {
        bloom(&gpu, "bloom_modes", body, [90, 50], &[("mode", mode.into()), ("strength", Value::Float(2.0))])
    };
    let [screen, add, glow] = [of("screen"), of("add"), of("glow")];
    for y in 0..50 {
        for x in 0..90 {
            let [s, a, g] = [&screen, &add, &glow].map(|p| p.get(x, y).unwrap());
            let src = if x > 30 && x < 60 { [0.9, 1.0, 20.0] } else { [0.3, 0.2, 0.1] };
            for c in 0..3 {
                assert!((a[c] - src[c] - g[c]).abs() < 2e-3 * a[c], "{x} {y}: the sum");
                assert!(s[c] >= src[c] && s[c] <= src[c].max(1.0), "{x} {y}: {s:?}");
            }
            assert_eq!((s[3], a[3]), (1.0, 1.0), "opaque stays opaque");
        }
    }
}

#[test]
fn bad_pixels_and_sizes_do_no_harm() {
    let Some(gpu) = gpu() else { return };
    let special = |bits: &str| format!("bitcast<f32>({bits}u + u32(y * 0.0))");
    for (name, value) in
        [("nan", special("0x7fc00000")), ("infinite", special("0x7f800000")), ("huge", "1e30".into())]
    {
        let body = format!("select(vec4f(0.2, 0.2, 0.2, 1.0), vec4f({value}), x == 20.0 && y == 10.0)");
        for mode in ["screen", "add"] {
            let px = bloom(
                &gpu,
                "bloom_bad",
                &body,
                [41, 23],
                &[("mode", mode.into()), ("strength", Value::Float(1e3))],
            );
            for (i, c) in px.data.iter().enumerate() {
                let own = i == 10 * 41 + 20;
                assert!(own || c.iter().all(|c| c.is_finite()), "{name} {mode}: {c:?} at {i}");
                assert!(own || name == "huge" || *c == [0.2, 0.2, 0.2, 1.0], "{name} {mode}: {c:?} at {i}");
            }
        }
    }
    for size in [[1, 1], [1, 300], [300, 1], [3, 2]] {
        for width in [0.0, 0.3, 1.0] {
            let px = bloom(
                &gpu,
                "bloom_tiny",
                "vec4f(1.0)",
                size,
                &[("size", Value::Float(width)), ("mode", "add".into())],
            );
            assert_eq!([i64::from(px.width), i64::from(px.height)], size);
            assert!(px.data.iter().all(|c| c[0] > 1.0 && c[0] <= 2.001 && c[3] == 1.0), "{size:?} {width}");
        }
    }
    // A ramp too narrow for the numbers of a shader is a hard threshold, also where a pixel is
    // exactly that bright.
    for soft in [1e-9, 1e-300, 0.0] {
        for smooth in [0.0, 0.5] {
            let p =
                [("threshold", 0.5), ("soft", soft), ("smooth", smooth)].map(|(n, v)| (n, Value::Float(v)));
            let px = bloom(&gpu, "bloom_narrow", "vec4f(0.5, 0.5, 0.5, 1.0)", [9, 9], &p);
            assert!(
                px.data.iter().all(|c| c[0] > 0.55 && c[0].is_finite()),
                "{soft} {smooth}: {:?}",
                px.data[0]
            );
        }
    }
    // Params that are no numbers.
    let p = ["threshold", "soft", "size", "strength", "smooth"].map(|n| (n, Value::Float(1e300)));
    let px = bloom(&gpu, "bloom_tiny", "vec4f(1.0)", [9, 9], &p);
    assert!(px.data.iter().flatten().all(|c| c.is_finite()));
}

/// The glow over time of a picture that is white from frame 30 to 60 (of 60 per second) and
/// black before and after, at `fps`, as the red of the middle at each of `at` (in those frames).
fn over_time(gpu: &Gpu, fps: u32, smooth: f64, at: &[i64]) -> Vec<f32> {
    let p = glow(&[("size", Value::Float(0.05)), ("smooth", Value::Float(smooth))]);
    let on = "vec4f(vec3f(f32(pn_time.seconds >= 0.49 && pn_time.seconds < 0.99)), 1.0)";
    let mut rig = rig(gpu, "bloom_time", on, [32, 32], &p);
    rig.clock = ShowClock::new(Rate::new(fps, 1).unwrap(), LatePolicy::Realtime);
    let mut found = Vec::new();
    for frame in 0..=at.last().copied().unwrap_or(0) * i64::from(fps) / 60 {
        // Twice in a frame counts once.
        rig.cook("/b");
        rig.edit(&[set("/b.strength", Value::Float(1.0 + 1e-6 * (frame % 2) as f64))]);
        rig.cook("/b");
        if at.iter().any(|a| a * i64::from(fps) == frame * 60) {
            found.push(gpu.read(&rig.tex("/b").unwrap()).unwrap().get(16, 16).unwrap()[0]);
        }
        rig.clock.advance(1);
    }
    found
}

#[test]
fn the_glow_follows_the_picture_in_time_at_any_frame_rate() {
    let Some(gpu) = gpu() else { return };
    let at = [28, 36, 48, 58, 70, 90];

    let [slow, fast] = [30, 120].map(|fps| over_time(&gpu, fps, 0.2, &at));
    // White from 30 on: the first white frame has covered the time since the one before it, so
    // the slower rate is up to a frame of its own ahead.
    for (i, (a, b)) in slow.iter().zip(&fast).enumerate() {
        assert!((a - b).abs() < 0.1, "{i}: {slow:?} {fast:?}");
    }
    let want = |since: f64| (1.0 - (-since / 60.0 / 0.2).exp()) as f32;
    assert!(fast[0] == 0.0 && (fast[2] - want(18.5)).abs() < 0.02, "{fast:?}");
    assert!(fast[3] > fast[2] && fast[4] < fast[3] && fast[5] < 0.1 && fast[5] > 0.0, "{fast:?}");
    // Off, it follows at once.
    let off = over_time(&gpu, 60, 0.0, &[29, 31, 58, 61]);
    assert!(off.iter().zip([0.0, 1.0, 1.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{off:?}");
}

#[test]
fn skipped_frames_count_and_a_seek_a_reset_or_a_new_size_starts_over() {
    let Some(gpu) = gpu() else { return };
    let p = glow(&[("size", Value::Float(0.05)), ("smooth", Value::Float(0.5))]);
    let start = || {
        let mut rig = rig(&gpu, "bloom_seek", "vec4f(1.0)", [32, 32], &p);
        rig.edit(&[create(
            "/black",
            "tex.constant",
            &[("width", Value::Int(32)), ("height", Value::Int(32))],
        )]);
        for _ in 0..3 {
            rig.clock.advance(1);
            rig.cook("/b");
        }
        rig.edit(&[
            penumbra_graph::Op::Disconnect { to: "/b".parse().unwrap(), input: 0 },
            connect("/black", "/b", 0),
        ]);
        rig
    };
    let middle = |rig: &mut Rig| {
        rig.cook("/b");
        gpu.read(&rig.tex("/b").unwrap()).unwrap().get(16, 16).unwrap()[0]
    };
    // 15 frames one by one, or only the last of them.
    let mut each = start();
    let mut last = 0.0;
    for _ in 0..15 {
        each.clock.advance(1);
        last = middle(&mut each);
    }
    let want = (-0.5f32).exp();
    assert!((last - want).abs() < 0.005, "{last}");
    let mut skipped = start();
    skipped.clock.advance(15);
    assert!((middle(&mut skipped) - want).abs() < 0.005);

    for (what, frame) in [("back", 1), ("far ahead", 300)] {
        let mut rig = start();
        rig.clock.seek(frame);
        assert_eq!(middle(&mut rig), 0.0, "{what}");
    }
    let mut rig = start();
    rig.clock.advance(1);
    let id = rig.id("/b");
    assert_eq!(rig.cooker.reset(id), penumbra_graph::ResetOutcome::Reset);
    assert_eq!(middle(&mut rig), 0.0, "a reset");
    let mut rig = start();
    rig.clock.advance(1);
    rig.edit(&[set("/black.width", Value::Int(40))]);
    assert_eq!(middle(&mut rig), 0.0, "a new size");

    // Nothing is kept without the time.
    let mut rig = start();
    let kept = rig.cooker.gpu_bytes(rig.id("/b")).unwrap();
    rig.clock.advance(1);
    rig.edit(&[set("/b.smooth", Value::Float(0.0))]);
    rig.cook("/b");
    rig.clock.advance(1);
    rig.edit(&[set("/b.strength", Value::Float(1.5))]);
    rig.cook("/b");
    assert!(rig.cooker.gpu_bytes(rig.id("/b")).unwrap() < kept);
}

#[test]
fn a_bad_pixel_does_not_stay_in_the_glow() {
    let Some(gpu) = gpu() else { return };
    let body = "select(vec4f(0.0, 0.0, 0.0, 1.0), vec4f(bitcast<f32>(0x7fc00000u + u32(y * 0.0))), x == 9.0 && y == 9.0 && pn_time.frame < 5.0)";
    let p = glow(&[("smooth", Value::Float(5.0))]);
    let mut rig = rig(&gpu, "bloom_stay", body, [32, 32], &p);
    for _ in 0..8 {
        rig.clock.advance(1);
        rig.cook("/b");
        let px = gpu.read(&rig.tex("/b").unwrap()).unwrap();
        assert!(px.data.iter().all(|c| *c == [0.0; 4]));
    }
}
