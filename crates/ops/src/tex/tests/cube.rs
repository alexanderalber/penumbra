//! `tex.lookup` with `.cube` files on WARP, in a graph: neutral tables, the interpolation against
//! one written out here, ranges and odd values, and files that are missing, broken or saved again.

use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use penumbra_core::Value;
use penumbra_gpu::{AdapterChoice, BYTE_FORMAT, Gpu, Pixels};
use penumbra_graph::{JobStatus, Port};

use super::{Rig, connect, create, gpu, scratch, set};

/// A 3D table of `n` points per side with what `f` makes of each.
fn cube(n: usize, f: impl Fn([f32; 3]) -> [f32; 3]) -> String {
    let mut s = format!("LUT_3D_SIZE {n}\n");
    let at = |i: usize| i as f32 / (n - 1) as f32;
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let c = f([at(r), at(g), at(b)]);
                writeln!(s, "{} {} {}", c[0], c[1], c[2]).unwrap();
            }
        }
    }
    s
}

/// A picture of `size` pixels, the WGSL expression `body` of `x` and `y`, into `/n`, a
/// tex.lookup with the file `look.cube`.
fn rig(gpu: &Gpu, dir: &Path, body: &str, size: [i64; 2], params: &[(&str, Value)]) -> Rig {
    let shader = format!(
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f {{
            let x = floor(v.pos.x);
            let y = floor(v.pos.y);
            return {body};
        }}"
    );
    std::fs::write(dir.join("src.wgsl"), shader).unwrap();
    let mut all: Vec<(&str, Value)> = vec![("file", "look.cube".into())];
    all.extend(params.iter().cloned());
    let ops = [
        create(
            "/src",
            "tex.shader",
            &[
                ("file", "src.wgsl".into()),
                ("resolution", "custom".into()),
                ("width", Value::Int(size[0])),
                ("height", Value::Int(size[1])),
                ("format", "32f".into()),
            ],
        ),
        create("/n", "tex.lookup", &all),
        connect("/src", "/n", 0),
    ];
    Rig::new(gpu.clone(), Some(dir), &ops)
}

/// The pictures before and after a good file.
fn through(gpu: &Gpu, name: &str, file: &str, body: &str, size: [i64; 2], space: &str) -> [Pixels; 2] {
    let dir = scratch(name);
    std::fs::write(dir.join("look.cube"), file).unwrap();
    let mut rig = rig(gpu, &dir, body, size, &[("space", space.into())]);
    let after = looked(&mut rig);
    let s = rig.cooker.status(rig.id("/n")).unwrap();
    assert!(s.error.is_none() && s.warning.is_none(), "{name}: {s:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    [rig.pixels("/src"), after]
}

/// `/n` once its file is there.
fn looked(rig: &mut Rig) -> Pixels {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cook("/n");
        let s = rig.cooker.status(rig.id("/n")).unwrap();
        if s.job == Some(JobStatus::Done)
            && let Some(tex) = rig.tex("/n")
        {
            return rig.gpu.read(&tex).unwrap();
        }
        assert!(Instant::now() < deadline, "{s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn near(a: [f32; 4], b: [f32; 4], tolerance: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

/// Greys and colours from 0 to 1, opaque above and half transparent below, the last column
/// transparent.
const COLOURS: &str = "array<vec4f, 4>(vec4f(vec3f(x / 256.0), 1.0), vec4f(x / 256.0, 1.0 - x / 256.0, 0.3, 1.0), \
    vec4f(0.4, fract(x * 0.37), x * x / 65536.0, 1.0), vec4f(x / 256.0, 0.1, 0.9, 1.0) * 0.5)[i32(y)] * step(x, 256.0)";

#[test]
fn neutral_tables_return_the_picture() {
    let Some(gpu) = gpu() else { return };
    let one: String = (0..1024).fold("LUT_1D_SIZE 1024\n".into(), |mut s, i| {
        let v = f64::from(i) / 1023.0;
        writeln!(s, "{v:.6} {v:.6} {v:.6}").unwrap();
        s
    });
    // Both tables turn the picture round, so together they change nothing: the example in
    // Resolve's description of the format.
    let twice =
        "LUT_1D_SIZE 6\nLUT_1D_INPUT_RANGE 0.0 1.0\nLUT_3D_SIZE 3\nLUT_3D_INPUT_RANGE 0.0 1.0\n1.0 1.0 1.0\n\
         0.8 0.8 0.8\n0.6 0.6 0.6\n0.4 0.4 0.4\n0.2 0.2 0.2\n0.0 0.0 0.0\n"
            .to_string()
            + cube(3, |c| c.map(|v| 1.0 - v)).split_once('\n').unwrap().1;
    for (i, file) in [cube(2, |c| c), cube(33, |c| c), one, twice].iter().enumerate() {
        for space in ["srgb", "linear"] {
            let name = format!("cube_neutral_{i}_{space}");
            let [before, after] = through(&gpu, &name, file, COLOURS, [258, 4], space);
            for (b, a) in before.data.iter().zip(&after.data) {
                // A half float between 0.5 and 1 moves in steps of 1/2048.
                assert!(near(*a, *b, 1.0 / 2048.0), "{name}: {b:?} became {a:?}");
            }
            assert_eq!(after.get(257, 0).unwrap(), [0.0; 4], "nothing stays nothing");
        }
    }
}

/// Tetrahedral interpolation as the specification's readers do it: a walk from the lower corner
/// along the axes, the one with the largest fraction first.
fn tetrahedral(n: usize, table: impl Fn([usize; 3]) -> [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let p = c.map(|v| v.clamp(0.0, 1.0) * (n - 1) as f32);
    let mut i = p.map(|v| (v as usize).min(n - 2));
    let f = [0, 1, 2].map(|k| p[k] - i[k] as f32);
    let mut axes = [0, 1, 2];
    axes.sort_by(|a, b| f[*b].total_cmp(&f[*a]));
    let mut out = table(i);
    for axis in axes {
        let before = table(i);
        i[axis] += 1;
        let after = table(i);
        for k in 0..3 {
            out[k] += (after[k] - before[k]) * f[axis];
        }
    }
    out
}

#[test]
fn a_cube_is_read_red_fastest_and_blended_by_tetrahedra() {
    let Some(gpu) = gpu() else { return };
    // Values that follow no rule, and channels that differ.
    let value =
        |r: usize, g: usize, b: usize, k: usize| ((r * 7 + g * 13 + b * 29 + k * 5) % 17) as f32 / 16.0;
    let n = 5;
    let at = |v: f32| (v * (n - 1) as f32).round() as usize;
    let file = cube(n, |[r, g, b]| [0, 1, 2].map(|k| value(at(r), at(g), at(b), k)));
    let body = "vec4f(x / 63.0, y / 63.0, fract((x * 5.0 + y * 3.0) / 32.0), 1.0)";
    let [before, after] = through(&gpu, "cube_tetra", &file, body, [64, 64], "linear");
    for (b, a) in before.data.iter().zip(&after.data) {
        let want = tetrahedral(n, |[r, g, b]| [0, 1, 2].map(|k| value(r, g, b, k)), [b[0], b[1], b[2]]);
        assert!(near(*a, [want[0], want[1], want[2], 1.0], 1e-3), "{b:?}: {a:?}, want {want:?}");
    }
    // The same file in the display's values: 0.5 there is 0.214 in linear light.
    let file = cube(3, |c| c.map(|v| if v == 0.5 { 0.25 } else { v }));
    let grey = "vec4f(vec3f(0.21404114) * (1.0 - 0.5 * x), 1.0 - 0.5 * x)";
    let [_, px] = through(&gpu, "cube_srgb", &file, grey, [2, 1], "srgb");
    let want = 0.050_876;
    assert!(near(px.get(0, 0).unwrap(), [want, want, want, 1.0], 1e-4), "{:?}", px.get(0, 0));
    // Straight colour is looked up, and alpha stays.
    let half = want / 2.0;
    assert!(near(px.get(1, 0).unwrap(), [half, half, half, 0.5], 1e-4), "{:?}", px.get(1, 0));
}

#[test]
fn values_beyond_the_range_hold_its_ends_and_none_is_nan() {
    let Some(gpu) = gpu() else { return };
    // Infinity, minus infinity and NaN at 1 to 3, chosen as whole numbers: with such floats among the
    // constants, FXC (Direct3D's old compiler) made every pixel NaN.
    let odd = "select(
        array<vec4f, 8>(vec4f(-3.0, 0.5, 9.0, 1.0), vec4f(0.0), vec4f(0.0), vec4f(0.0), \
            vec4f(0.0), vec4f(1.0), vec4f(-1.0, 0.0, 3.0, 1.0), vec4f(60000.0, 1e-7, -1e-7, 1.0))[i32(x)],
        vec4f(vec3f(bitcast<f32>(array<u32, 4>(0u, 0x7f800000u, 0xff800000u, 0x7fc00000u)[i32(x) % 4])), 1.0),
        x >= 1.0 && x <= 3.0)";
    for (name, file) in
        [("cube_odd_3d", cube(3, |c| c)), ("cube_odd_1d", "LUT_1D_SIZE 2\n0 0 0\n1 1 1".into())]
    {
        for space in ["srgb", "linear"] {
            let [before, px] = through(&gpu, &format!("{name}_{space}"), &file, odd, [8, 1], space);
            let all = format!("{name} {space}: {:?} from {:?}", px.data, before.data);
            let [finite, more, less, nan] = [0, 1, 2, 3].map(|x| before.get(x, 0).unwrap()[0]);
            assert!(finite == -3.0 && more > 1e38 && less < -1e38 && nan.is_nan(), "the source: {all}");
            assert!(px.data.iter().flatten().all(|v| (0.0..=1.0005).contains(v)), "{all}");
            assert!(near(px.get(0, 0).unwrap(), [0.0, 0.5, 1.0, 1.0], 1e-3), "{all}");
            assert!(
                near(px.get(1, 0).unwrap(), [1.0; 4], 1e-3)
                    && near(px.get(2, 0).unwrap(), [0.0, 0.0, 0.0, 1.0], 1e-3),
                "{all}"
            );
        }
    }
    // A range that goes further, per channel, and values in the table past 0 to 1.
    let wide = "LUT_1D_SIZE 2\nDOMAIN_MIN -1 0 0\nDOMAIN_MAX 1 1 4\n-1 0 0\n1 1 8\n";
    let [_, px] = through(&gpu, "cube_wide", wide, odd, [8, 1], "linear");
    assert!(near(px.get(6, 0).unwrap(), [-1.0, 0.0, 6.0, 1.0], 1e-3), "{:?}", px.get(6, 0));
    // The sRGB curve goes on above 1 and below 0, so a neutral table with such a range is one.
    let wide = "LUT_1D_SIZE 2\nDOMAIN_MIN -2 -2 -2\nDOMAIN_MAX 2 2 2\n-2 -2 -2\n2 2 2\n";
    let [_, px] = through(&gpu, "cube_wide_srgb", wide, odd, [8, 1], "srgb");
    assert!(near(px.get(6, 0).unwrap(), [-1.0, 0.0, 3.0, 1.0], 3e-3), "{:?}", px.get(6, 0));
    // The largest values a table can hold stay finite, through the curve as well.
    let [_, px] = through(&gpu, "cube_huge", "LUT_1D_SIZE 2\n-1e37 0 0\n1e37 1 1", odd, [8, 1], "srgb");
    assert!(px.data.iter().flatten().all(|v| v.is_finite()), "{:?}", px.data);
}

/// Cooks `/n` until its file's job has ended and the cook after it is done, and gives the first
/// pixel and the warning.
fn settled(rig: &mut Rig, done: impl Fn([f32; 4], &str) -> bool) -> ([f32; 4], String) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cook("/n");
        let s = rig.cooker.status(rig.id("/n")).unwrap();
        assert!(s.error.is_none(), "{s:?}");
        let warning = s.warning.clone().unwrap_or_default();
        if !matches!(s.job, Some(JobStatus::Queued | JobStatus::Running { .. }))
            && let Some(t) = rig.tex("/n")
        {
            let px = rig.gpu.read(&t).unwrap().get(0, 0).unwrap();
            if done(px, &warning) {
                return (px, warning);
            }
        }
        assert!(Instant::now() < deadline, "{s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_bad_file_warns_and_the_picture_goes_on() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("cube_bad");
    let file = dir.join("look.cube");
    let grey = "vec4f(0.25, 0.25, 0.25, 1.0)";
    let params = [("palette", "ff0000".into()), ("space", "linear".into())];
    let mut rig = rig(&gpu, &dir, grey, [2, 2], &params);
    let plain = [0.25, 0.25, 0.25, 1.0];
    // Nothing there yet: the very picture of the input.
    let (px, warning) = settled(&mut rig, |_, w| !w.is_empty());
    assert!(
        near(px, plain, 1e-6) && warning.contains("look.cube") && warning.contains("unchanged"),
        "{warning}"
    );
    let out = |rig: &Rig, p: &str| rig.cooker.output(Port { node: rig.id(p), output: 0 }).unwrap().clone();
    assert!(out(&rig, "/n").same(&out(&rig, "/src")), "no copy");
    // Cut short.
    std::fs::write(&file, "LUT_1D_SIZE 2\n1 1 1\n").unwrap();
    let (px, _) = settled(&mut rig, |_, w| w.contains("the file ends after 1 of 2 rows"));
    assert!(near(px, plain, 1e-6));
    // Repaired: the look is there, without touching the node.
    std::fs::write(&file, "LUT_1D_SIZE 2\n1 1 1\n0 0 0\n").unwrap();
    let turned = |px, w: &str| near(px, [0.75, 0.75, 0.75, 1.0], 1e-3) && w.is_empty();
    settled(&mut rig, turned);
    // Broken again: the last look stays, and the warning names the line.
    std::fs::write(&file, "LUT_1D_SIZE 2\n1 1 1\n0 nan 0\n").unwrap();
    let (px, warning) = settled(&mut rig, |_, w| w.contains("line 3: `nan`"));
    assert!(
        near(px, [0.75, 0.75, 0.75, 1.0], 1e-3) && warning.contains("last file that loaded"),
        "{warning}"
    );
    // Without a file the palette is back, and a file after that starts afresh.
    rig.edit(&[set("/n.file", "".into())]);
    settled(&mut rig, |px, w| near(px, [1.0, 0.0, 0.0, 1.0], 1e-3) && w.is_empty());
    rig.edit(&[set("/n.file", "look.cube".into())]);
    let (px, _) = settled(&mut rig, |_, w| w.contains("unchanged"));
    assert!(near(px, plain, 1e-6));
}

#[test]
fn the_picture_goes_on_while_the_first_file_loads() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("cube_first");
    std::fs::write(dir.join("look.cube"), "LUT_1D_SIZE 2\n1 1 1\n0 0 0\n").unwrap();
    let moving = "vec4f(vec3f(pn_time.seconds), 1.0)";
    let red = |px: &Pixels| px.get(0, 0).unwrap();
    for palette in ["", "ff0000 00ff00"] {
        let mut rig =
            rig(&gpu, &dir, moving, [2, 2], &[("palette", palette.into()), ("space", "linear".into())]);
        rig.pixels("/src");
        // Every cook has the picture of its frame, from the first one on.
        for frame in 1..=3 {
            rig.edit(&[set("/n.file", "".into())]);
            rig.cook("/n");
            rig.edit(&[set("/n.file", "look.cube".into())]);
            rig.clock.advance(12);
            rig.cook("/n");
            let p = red(&gpu.read(&rig.tex("/n").expect("a picture at once")).unwrap());
            let s = rig.clock.now().seconds() as f32;
            let want = if palette.is_empty() { [s, s, s, 1.0] } else { [1.0 - s, s, 0.0, 1.0] };
            assert!(near(p, want, 2e-3), "{palette:?} {frame}: {p:?}, want {want:?}");
        }
        // And then the look.
        let (p, s) = (red(&looked(&mut rig)), rig.clock.now().seconds() as f32);
        assert!(near(p, [1.0 - s, 1.0 - s, 1.0 - s, 1.0], 2e-3), "{p:?}");
    }
    // Exact frames wait for the file, so the first one of a recording has the look.
    let mut rig = rig(&gpu, &dir, "vec4f(0.25, 0.25, 0.25, 1.0)", [2, 2], &[("space", "linear".into())]);
    rig.pixels("/src");
    rig.cooker.set_exact_frames(true);
    rig.cook("/n");
    let p = red(&gpu.read(&rig.tex("/n").unwrap()).unwrap());
    assert!(near(p, [0.75, 0.75, 0.75, 1.0], 1e-3), "{p:?}");
}

#[test]
fn formats_and_a_gpu_that_cannot_filter_floats() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("cube_formats");
    let look = cube(9, |[r, g, b]| [r * r, (g + b) / 2.0, 1.0 - b]);
    std::fs::write(dir.join("look.cube"), &look).unwrap();
    let body = "vec4f(x / 15.0, y / 15.0, 0.5, 1.0)";
    let want = looked(&mut rig(&gpu, &dir, body, [16, 16], &[]));
    // 8 bits, once that pass has compiled.
    let mut eight = rig(&gpu, &dir, body, [16, 16], &[("format", "8".into())]);
    let deadline = Instant::now() + Duration::from_secs(20);
    let tex = loop {
        eight.cook("/n");
        if let Some(t) = eight.tex("/n").filter(|t| t.format() == BYTE_FORMAT) {
            break t;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    };
    for (a, b) in gpu.read(&tex).unwrap().data.iter().zip(&want.data) {
        assert!(near(*a, *b, 0.006), "{a:?}, want {b:?}");
    }
    let Ok(poor) = Gpu::headless_without_float_filtering(AdapterChoice::Software) else { return };
    let mut rig = rig(&poor, &dir, body, [16, 16], &[]);
    for (a, b) in looked(&mut rig).data.iter().zip(&want.data) {
        assert!(near(*a, *b, 1.5e-3), "{a:?}, want {b:?}");
    }
    assert_eq!(poor.errors().count, 0, "{:?}", poor.errors());
}

#[test]
fn what_a_file_or_a_palette_replaces_is_greyed() {
    let grey = |params: &[(&str, Value)]| -> Vec<&str> {
        let types = crate::builtin_types().unwrap();
        let net = penumbra_graph::Network::new();
        let net = net.apply(&types, &[create("/n", "tex.lookup", params)]).unwrap().network;
        let node = net.node(net.resolve(&"/n".parse().unwrap()).unwrap()).unwrap();
        let kind = types.get("tex.lookup").unwrap();
        let names = ["index", "row", "palette", "steps", "file", "space", "format"];
        names.into_iter().filter(|n| kind.inactive(node, n).is_some()).collect()
    };
    assert_eq!(grey(&[]), ["steps", "space"]);
    assert_eq!(grey(&[("palette", "magma".into())]), ["row", "space"]);
    let file = ("file", "a.cube".into());
    assert_eq!(grey(std::slice::from_ref(&file)), ["index", "row", "palette", "steps"]);
    assert_eq!(grey(&[file, ("palette", "magma".into())]), ["index", "row", "palette", "steps"]);
}
