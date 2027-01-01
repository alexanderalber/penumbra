//! Options of the picture filters on WARP, each in a graph: the soft limit, the level on the
//! brightness, the overlapping tiles, the crop
//! and the round erode and dilate.

use penumbra_core::Value;
use penumbra_gpu::{Gpu, Pixels};
use penumbra_graph::Density;

use super::{Rig, connect, create, gpu, scratch, set};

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
    // The brightest value of a half float ends at max, and alpha stops without a bend: an opaque
    // picture stays opaque.
    let alpha = soft(&[("alpha", Value::Bool(true))]);
    let hot = "vec4f(65504.0, 1.0, 0.0, 1.0)";
    let p = through(&gpu, "soft_hot", hot, [1, 1], "tex.limit", &alpha).get(0, 0).unwrap();
    assert!(near(p, [1.0, 0.816, 0.0, 1.0], 1e-3), "{p:?}");
    // Infinity stays in the range and leaves the other channels alone. Which end it takes is up to
    // the GPU: a sampler may make no number of it, as the software GPU on Linux does.
    let hot = "vec4f(bitcast<f32>(0x7f800000u + u32(x * 0.0)), 1.0, 0.0, 1.0)";
    let p = through(&gpu, "soft_inf", hot, [1, 1], "tex.limit", &alpha).get(0, 0).unwrap();
    assert!((0.0..=1.0).contains(&p[0]), "{p:?}");
    assert!(near([0.0, p[1], p[2], p[3]], [0.0, 0.816, 0.0, 1.0], 1e-3), "{p:?}");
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
    // Lights so bright, or steps so steep, that the new brightness is beyond every number.
    let bright = "array<vec4f, 4>(vec4f(bitcast<f32>(0x7f800000u + u32(x * 0.0)), 0.0, 0.0, 1.0), \
        vec4f(65504.0, 0.0, 0.0, 1.0), vec4f(0.0, 4.0, 0.0, 1.0), vec4f(0.0, 0.0, 0.002, 1.0))[i32(x)]";
    for (gamma, brightness, opacity) in
        [(0.5, 1.0, 1.0), (0.1, 1.0, 1.0), (0.01, 1.0, 1.0), (0.01, 1e30, 0.0)]
    {
        let p = [("gamma", gamma), ("brightness", brightness), ("opacity", opacity)];
        let px = run("level_bright", bright, &p.map(|(n, v)| (n, Value::Float(v))));
        assert!(px.data.iter().flatten().all(|c| !c.is_nan() && *c >= 0.0), "{gamma}: {:?}", px.data);
    }
}

#[test]
fn overlapping_tiles_fade_into_each_other() {
    let Some(gpu) = gpu() else { return };
    let run = |name: &str, body: &str, size: [i64; 2], params: Params| {
        through(&gpu, name, body, size, "tex.tile", params)
    };
    // A ramp does not tile: without overlap it jumps back at every seam.
    let ramp = "vec4f((x + 0.5) / 128.0, 0.0, 0.0, 1.0)";
    let row = |px: &Pixels| -> Vec<f32> { (0..px.width).map(|x| px.get(x, 0).unwrap()[0]).collect() };
    let jump = |row: &[f32]| row.windows(2).map(|p| (p[1] - p[0]).abs()).fold(0.0, f32::max);
    let hard = row(&run("tile_hard", ramp, [128, 1], &[]));
    assert!(jump(&hard) > 0.9);
    for (name, mirror, repeat, offset) in
        [("tile_soft", false, 2.0, 0.0), ("tile_part", false, 1.7, -0.3), ("tile_mirror", true, 2.0, 0.25)]
    {
        let p = [
            ("overlap", Value::Float(0.4)),
            ("repeat", Value::Vec2([repeat, 1.0])),
            ("offset", Value::Vec2([offset, 0.0])),
            ("mirror", Value::Bool(mirror)),
        ];
        let soft = row(&run(name, ramp, [128, 1], &p));
        assert!(jump(&soft) < 0.08, "{name}: {}", jump(&soft));
    }
    // With repeat 1 the output itself tiles: its last column meets its first.
    let one = [("overlap", Value::Float(0.4)), ("repeat", Value::Vec2([1.0, 1.0]))];
    let tile = row(&run("tile_one", ramp, [128, 1], &one));
    assert!((tile[0] - tile[127]).abs() < 0.03, "{} {}", tile[0], tile[127]);
    // The middle of a copy stays in the middle of its tile.
    assert!((tile[63] + tile[64] - 1.0).abs() < 0.01);

    // The shares add up to one everywhere: a flat picture stays flat, half transparent and above
    // 1, also where four copies meet.
    let flat = "vec4f(2.0, 0.25, -0.5, 0.5)";
    let p = [("overlap", Value::Float(0.5)), ("repeat", Value::Vec2([3.0, 2.3]))];
    let px = run("tile_flat", flat, [48, 32], &p);
    assert!(px.data.iter().all(|p| near(*p, [2.0, 0.25, -0.5, 0.5], 2e-3)));
    // One pixel, and a transparent picture.
    assert!(near(run("tile_1", flat, [1, 1], &p).data[0], [2.0, 0.25, -0.5, 0.5], 2e-3));
    assert!(run("tile_clear", "vec4f(0.0)", [8, 8], &p).data.iter().all(|p| *p == [0.0; 4]));
}

#[test]
fn a_crop_copies_the_pixels_of_the_cut_and_has_its_size() {
    let Some(gpu) = gpu() else { return };
    // Every pixel says where it lies.
    let place = "vec4f(x, y, -2.0, 0.5)";
    let run = |name: &str, size: [i64; 2], center: [f64; 2], cut: [f64; 2]| {
        let p = [("center", Value::Vec2(center)), ("size", Value::Vec2(cut))];
        through(&gpu, name, place, size, "tex.crop", &p)
    };
    let corner = |px: &Pixels| (px.data[0][0], px.data[0][1]);
    for (name, center, cut, size, from) in [
        ("crop_all", [0.5, 0.5], [1.0, 1.0], (40, 20), (0.0, 0.0)),
        ("crop_mid", [0.5, 0.5], [0.5, 0.5], (20, 10), (10.0, 5.0)),
        // Between pixels: no blend, the nearest whole one.
        ("crop_between", [0.507, 0.51], [0.5, 0.5], (20, 10), (10.0, 5.0)),
        // Over the edge: moved in, the size stays.
        ("crop_edge", [0.0, 7.0], [0.25, 0.25], (10, 5), (0.0, 15.0)),
        // Nothing and less than nothing: one pixel. Far too much: all there is.
        ("crop_none", [0.5, 0.5], [0.0, -3.0], (1, 1), (20.0, 10.0)),
        ("crop_huge", [-1e300, 1e300], [1e-300, 1e300], (1, 20), (0.0, 0.0)),
    ] {
        let px = run(name, [40, 20], center, cut);
        assert_eq!((px.width, px.height), size, "{name}");
        if name == "crop_none" {
            let (x, y) = corner(&px);
            assert!((x - from.0).abs() <= 1.0 && (y - from.1).abs() <= 1.0, "{name}: {x} {y}");
            continue;
        }
        assert_eq!(corner(&px), from, "{name}");
        for (i, p) in px.data.iter().enumerate() {
            let (x, y) = (i as u32 % px.width, i as u32 / px.width);
            assert_eq!(*p, [from.0 + x as f32, from.1 + y as f32, -2.0, 0.5], "{name} at {x} {y}");
        }
    }
    assert_eq!(run("crop_1", [1, 1], [0.2, 0.9], [0.1, 0.1]).data, [[0.0, 0.0, -2.0, 0.5]]);
}

#[test]
fn a_crop_passes_its_need_on_to_the_whole_picture() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        create("/c", "tex.constant", &[("width", Value::Int(64)), ("height", Value::Int(32))]),
        create("/crop", "tex.crop", &[("size", Value::Vec2([0.25, 0.5]))]),
        connect("/c", "/crop", 0),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    assert_eq!(rig.cook_until_new("/crop", 0).size(), (16, 16));
    let d = rig.cooker.density(rig.id("/crop"), 0);
    assert_eq!(d, Some(Density::Linear([[0.25, 0.0], [0.0, 0.5]])));
    assert_eq!(d.unwrap().demand([16.0, 16.0]), Some([64.0, 32.0]));
    // Its size follows the input: res.optimize changes the source.
    assert!(!rig.cooker.sets_size(rig.id("/crop")));
    // The input at another size: the same part of it.
    rig.edit(&[set("/c.width", Value::Int(128))]);
    rig.cook("/c");
    let after = rig.version("/crop");
    assert_eq!(rig.cook_until_new("/crop", after).size(), (32, 16));
}

/// Pixel `i` of `n` under `extend`, `None` for nothing there.
fn placed(i: i64, n: i64, extend: &str) -> Option<i64> {
    match extend {
        "zero" => (0..n).contains(&i).then_some(i),
        "repeat" => Some(i.rem_euclid(n)),
        "mirror" => {
            let t = i.rem_euclid(2 * n);
            Some(if t < n { t } else { 2 * n - 1 - t })
        }
        _ => Some(i.clamp(0, n - 1)),
    }
}

/// `px` through a round minimum or maximum of `size`, pixel by pixel over the whole ellipse.
fn round_reference(px: &Pixels, size: [f64; 2], grow: bool, extend: &str) -> Vec<[f32; 4]> {
    let (w, h) = (i64::from(px.width), i64::from(px.height));
    let at = |x: i64, y: i64| match (placed(x, w, extend), placed(y, h, extend)) {
        (Some(x), Some(y)) => px.data[(y * w + x) as usize],
        _ => [0.0; 4],
    };
    let pick = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        std::array::from_fn(|c| if grow { a[c].max(b[c]) } else { a[c].min(b[c]) })
    };
    let mix = |a: [f32; 4], b: [f32; 4], t: f64| -> [f32; 4] {
        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t as f32)
    };
    let [rx, ry] = size;
    let row = |x: i64, y: i64, half: f64| {
        let n = half.floor() as i64;
        let m = (x - n..=x + n).fold(at(x, y), |m, i| pick(m, at(i, y)));
        mix(m, pick(m, pick(at(x - n - 1, y), at(x + n + 1, y))), half - half.floor())
    };
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let mut m = row(x, y, rx);
            for k in 1..=ry.ceil() as i64 {
                let d = k as f64 / (ry + 0.5);
                let half = ((rx + 0.5) * (1.0 - d * d).max(0.0).sqrt() - 0.5).max(0.0);
                let both = pick(m, pick(row(x, y - k, half), row(x, y + k, half)));
                m = mix(m, both, (ry - (k - 1) as f64).min(1.0));
            }
            out.push(m);
        }
    }
    out
}

/// Scattered bright and dark specks in every channel, smooth ground between them.
const SPECKS: &str = "vec4f(pn_noise(vec3f(x, y, 0.0) * 0.21, 3u), \
    f32(pn_hash(vec3u(u32(x), u32(y), 7u)).x % 23u == 0u), \
    -2.0 * f32(pn_hash(vec3u(u32(x), u32(y), 9u)).y % 31u == 0u), 1.0)";

#[test]
fn a_round_erode_or_dilate_is_the_extreme_over_the_ellipse() {
    let Some(gpu) = gpu() else { return };
    let src = through(&gpu, "round_src", SPECKS, [61, 37], "tex.dilate", &[("size", Value::Vec2([0.0; 2]))]);
    for (i, (size, extend)) in [
        ([1.0, 1.0], "hold"),
        ([5.0, 3.0], "zero"),
        ([2.5, 6.25], "mirror"),
        // From 8 on through the runs; wider than the picture, too.
        ([12.0, 12.0], "hold"),
        ([12.4, 7.7], "zero"),
        // Narrow and high, through runs of two and three.
        ([2.0, 40.0], "zero"),
        ([3.5, 30.25], "repeat"),
        ([7.99, 36.0], "mirror"),
        ([17.0, 9.5], "mirror"),
        ([21.0, 20.0], "repeat"),
        ([9.0, 0.0], "repeat"),
        ([0.0, 9.3], "hold"),
        ([64.0, 4.0], "repeat"),
        ([64.0, 50.0], "mirror"),
    ]
    .into_iter()
    .enumerate()
    {
        for (kind, grow) in [("tex.erode", false), ("tex.dilate", true)] {
            let p = [("size", Value::Vec2(size)), ("shape", "round".into()), ("extend", extend.into())];
            let got = through(&gpu, &format!("round_{i}_{grow}"), SPECKS, [61, 37], kind, &p);
            let want = round_reference(&src, size, grow, extend);
            let worst = got
                .data
                .iter()
                .zip(&want)
                .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                .fold(0.0, f32::max);
            assert!(worst < 2e-3, "{kind} {size:?} {extend}: off by {worst}");
        }
    }
}

#[test]
fn a_round_dilate_makes_a_disc_of_a_dot_and_grows_smoothly() {
    let Some(gpu) = gpu() else { return };
    let dot = "vec4f(f32(x == 60.0 && y == 60.0))";
    let area = |size: [f64; 2]| -> f64 {
        let p = [("size", Value::Vec2(size)), ("shape", "round".into())];
        let px = through(&gpu, "round_dot", dot, [121, 121], "tex.dilate", &p);
        px.data.iter().map(|p| f64::from(p[0])).sum()
    };
    for size in [[10.0, 10.0], [30.0, 30.0], [40.0, 12.0], [55.5, 20.25]] {
        let want = std::f64::consts::PI * (size[0] + 0.5) * (size[1] + 0.5);
        let got = area(size);
        assert!((got / want - 1.0).abs() < 0.03, "{size:?}: {got}, want {want}");
    }
    // In steps of a tenth of a pixel no pixel jumps.
    let run = |r: f64| {
        let p = [("size", Value::Vec2([r, r])), ("shape", "round".into())];
        through(&gpu, "round_grow", dot, [121, 121], "tex.dilate", &p)
    };
    let mut before = run(7.0);
    for i in 1..=25 {
        let now = run(7.0 + f64::from(i) * 0.1);
        for (a, b) in before.data.iter().zip(&now.data) {
            assert!(b[0] >= a[0] - 1e-3 && b[0] - a[0] < 0.6, "{i}: {} to {}", a[0], b[0]);
        }
        before = now;
    }
}

#[test]
fn a_round_dilate_is_held_at_its_largest_size_with_a_warning() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        create("/c", "tex.constant", &[("width", Value::Int(1)), ("height", Value::Int(1))]),
        create("/d", "tex.dilate", &[("size", Value::Vec2([1e300, 300.0])), ("shape", "round".into())]),
        connect("/c", "/d", 0),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    let px = rig.pixels("/d");
    assert_eq!(px.data, [[0.0, 0.0, 0.0, 1.0]]);
    let warning = rig.cooker.status(rig.id("/d")).unwrap().warning.unwrap_or_default();
    assert!(warning.contains("up to size 64"), "{warning}");
    // The box goes further, without one.
    rig.edit(&[set("/d.shape", "box".into())]);
    rig.cook_until_new("/d", rig.version("/d"));
    assert_eq!(rig.cooker.status(rig.id("/d")).unwrap().warning, None);
}
