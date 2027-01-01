//! `tex.blur` with a map on WARP, in a graph: an even map gives the blur without one, a jump in
//! the map keeps the sharp and the blurred side apart, and no map breaks the picture.

use penumbra_core::Value;
use penumbra_gpu::{Gpu, Pixels};

use super::{Rig, connect, create, gpu, scratch};

/// Bright specks of several sizes on a gradient, half of it transparent, with values above 1.
const SPECKS: &str = "select(vec4f(x / 97.0, 0.2, 0.1, 1.0) * step(y, 30.0), vec4f(6.0, 3.0, 0.5, 1.0), (x * 7.0 + y * 3.0) % 29.0 < 1.5)";

/// A 32f picture: what `body` gives for `x` and `y`, in pixels, and for `w` and `h`, the size.
pub(super) fn source(dir: &std::path::Path, path: &str, body: &str, [w, h]: [i64; 2]) -> penumbra_graph::Op {
    let shader = format!(
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f {{
            let x = floor(v.pos.x);
            let y = floor(v.pos.y);
            let w = pn.resolution.x;
            let h = pn.resolution.y;
            return {body};
        }}"
    );
    let file = format!("{}.wgsl", path.trim_start_matches('/'));
    std::fs::write(dir.join(&file), shader).unwrap();
    let size = |v: i64| Value::Int(v);
    create(
        path,
        "tex.shader",
        &[
            ("file", file.as_str().into()),
            ("resolution", "custom".into()),
            ("width", size(w)),
            ("height", size(h)),
            ("format", "32f".into()),
        ],
    )
}

/// `picture` blurred, with a map when one is given.
fn blurred(
    gpu: &Gpu,
    name: &str,
    (picture, size): (&str, [i64; 2]),
    map: Option<(&str, [i64; 2])>,
    params: &[(&str, Value)],
) -> Pixels {
    let dir = scratch(name);
    let mut ops =
        vec![source(&dir, "/src", picture, size), create("/b", "tex.blur", params), connect("/src", "/b", 0)];
    if let Some((body, size)) = map {
        ops.extend([source(&dir, "/map", body, size), connect("/map", "/b", 1)]);
    }
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let px = rig.pixels("/b");
    let s = rig.cooker.status(rig.id("/b")).unwrap();
    assert!(s.error.is_none() && s.warning.is_none(), "{s:?}");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    px
}

/// The largest difference of any channel.
fn apart(a: &Pixels, b: &Pixels) -> f32 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    a.data.iter().zip(&b.data).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0.0, f32::max)
}

#[test]
fn an_even_map_gives_the_blur_without_one() {
    let Some(gpu) = gpu() else { return };
    let picture = (SPECKS, [97, 61]);
    for (size, extend, direction, tolerance) in [
        (12.0, "hold", "both", 0.01),
        // Without a map two pixels share a read, and a pair across the edge counts as outside.
        (40.5, "zero", "both", 0.06),
        (30.0, "mirror", "horizontal", 0.01),
        // Beyond 64 pixels from the shrunk picture.
        (90.0, "hold", "both", 0.02),
        (90.0, "zero", "vertical", 0.1),
        (200.0, "repeat", "both", 0.02),
    ] {
        let p = |name| {
            vec![(name, Value::Float(size)), ("extend", extend.into()), ("direction", direction.into())]
        };
        let plain = blurred(&gpu, "blur_even", picture, None, &p("size"));
        let white = blurred(&gpu, "blur_even", picture, Some(("vec4f(1.0)", [3, 5])), &p("size"));
        let worst = apart(&plain, &white);
        assert!(worst < tolerance, "{size} {extend} {direction}: off by {worst}");
        let mut black = p("black_size");
        black.push(("size", Value::Float(0.0)));
        let black = blurred(&gpu, "blur_even", picture, Some(("vec4f(0.0)", [1, 1])), &black);
        assert_eq!(apart(&white, &black), 0.0, "black_size counts where the map is black");
    }
    // Black without a black_size: the picture, untouched.
    let size = [("size", Value::Float(200.0))];
    let sharp = blurred(&gpu, "blur_even", picture, Some(("vec4f(0.0, 0.0, 0.0, 1.0)", [97, 61])), &size);
    // Against the source itself: a blur of 0 without a map reads through a sampler, and the software
    // GPU on Linux mixes up to 1/256 of the next pixel in.
    let dir = scratch("blur_even_source");
    let input = Rig::new(gpu, Some(&dir), &[source(&dir, "/src", picture.0, picture.1)]).pixels("/src");
    let worst = apart(&sharp, &input);
    assert!(worst < 1e-3, "off by {worst}");
}

#[test]
fn a_sharp_thing_and_the_blurred_ground_around_it_stay_apart() {
    let Some(gpu) = gpu() else { return };
    // A red square, sharp, on a ground of green stripes, blurred. And the reverse.
    let inside = "(x >= 30.0 && x < 60.0 && y >= 20.0 && y < 40.0)";
    let picture =
        format!("select(vec4f(0.0, f32(x % 8.0 < 4.0), 0.0, 1.0), vec4f(1.0, 0.0, 0.0, 1.0), {inside})");
    for size in [20.0, 150.0] {
        for (map, sharp_inside) in [("vec4f(f32(!INSIDE))", true), ("vec4f(f32(INSIDE))", false)] {
            let map = map.replace("INSIDE", inside);
            let px = blurred(
                &gpu,
                "blur_step",
                (&picture, [96, 64]),
                Some((&map, [96, 64])),
                &[("size", Value::Float(size))],
            );
            for y in 0..64 {
                for x in 0..96 {
                    let [r, g, _, a] = px.get(x, y).unwrap();
                    let object = (30..60).contains(&x) && (20..40).contains(&y);
                    let case = format!("size {size}, sharp inside {sharp_inside}, {x} {y}: {r} {g}");
                    assert!((a - 1.0).abs() < 1e-3, "{case}");
                    if object {
                        assert!(r > 0.999 && g < 1e-3, "{case}");
                    } else if sharp_inside {
                        // Nor do cells of the shrunk picture that lie across the edge.
                        assert!(r < 1e-3, "{case}");
                        assert!((g - 0.5).abs() < 0.3, "the stripes are blurred: {case}");
                    } else {
                        let stripe = if x % 8 < 4 { 1.0 } else { 0.0 };
                        assert!(r < 1e-3 && (g - stripe).abs() < 1e-3, "{case}");
                    }
                }
            }
        }
    }
}

#[test]
fn the_blur_grows_evenly_along_a_ramp_in_the_map() {
    let Some(gpu) = gpu() else { return };
    // An edge across the picture, its blur growing from 0 to 128 along it: past the radius
    // where the node goes over to the shrunk picture, without a step.
    let px = blurred(
        &gpu,
        "blur_ramp",
        ("vec4f(vec3f(f32(y >= 128.0)), 1.0)", [512, 256]),
        Some(("vec4f(vec3f(x / 511.0), 1.0)", [512, 256])),
        &[("size", Value::Float(128.0)), ("direction", "vertical".into())],
    );
    for y in [90, 110, 120, 140, 160] {
        for x in 64..511 {
            let [a, b] = [x, x + 1].map(|x| px.get(x, y).unwrap()[0]);
            assert!((a - b).abs() < 0.006, "{x} {y}: {a} to {b}");
        }
    }
    let at = |x| px.get(x, 100).unwrap()[0];
    assert!(at(40) < 1e-3 && at(250) > 0.05 && at(500) > at(250) + 0.05);
}

#[test]
fn no_map_breaks_the_picture() {
    let Some(gpu) = gpu() else { return };
    let nan = "bitcast<f32>(0x7fc00000u + u32(x * 0.0))";
    let inf = "bitcast<f32>(0x7f800000u + u32(x * 0.0))";
    let maps = [
        format!("vec4f({nan})"),
        format!("select(vec4f({inf}), vec4f(-{inf}), x < 2.0)"),
        "vec4f(-1e9, 1e9, x * 1e9, 1.0)".to_string(),
        "vec4f(0.0)".to_string(),
    ];
    for map in &maps {
        for map_size in [[1, 1], [5, 200]] {
            for (size, [w, h]) in [(512.0, [1, 1]), (512.0, [70, 3]), (64.5, [1, 90]), (3.0, [2, 2])] {
                for extend in ["zero", "repeat"] {
                    let p = [
                        ("size", Value::Float(size)),
                        ("black_size", Value::Float(1e300)),
                        ("extend", extend.into()),
                    ];
                    let picture = ("vec4f(4.0, 0.5, 0.25, 1.0)", [w, h]);
                    let px = blurred(&gpu, "blur_hostile", picture, Some((map, map_size)), &p);
                    assert_eq!((i64::from(px.width), i64::from(px.height)), (w, h));
                    for c in px.data {
                        let fits = c
                            .iter()
                            .zip([4.0, 0.5, 0.25, 1.0])
                            .all(|(c, top)| (0.0..=top * 1.01).contains(c));
                        assert!(fits, "{map} {map_size:?} {size} {w} x {h} {extend}: {c:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn the_channel_of_the_map_sets_the_radius() {
    let Some(gpu) = gpu() else { return };
    let picture = ("vec4f(vec3f(x % 2.0), 1.0)", [64, 8]);
    // Sharp by its colour, blurred by its opacity.
    let map = ("vec4f(0.0, 0.0, 0.0, 1.0)", [64, 8]);
    for (channel, want) in [("luminance", 1.0), ("red", 1.0), ("alpha", 0.5)] {
        let p = [("size", Value::Float(9.0)), ("channel", channel.into()), ("format", "32f".into())];
        let px = blurred(&gpu, "blur_channel", picture, Some(map), &p);
        let got = px.get(33, 4).unwrap()[0];
        assert!((got - want).abs() < 0.02, "{channel}: {got}");
    }
}
