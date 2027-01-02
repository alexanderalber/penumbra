//! `tex.surface_mapper` on WARP: a straight quad is the mapper's picture, soft edges are as wide on
//! slants and curves as their number says, order, parts, what an unwired input
//! and crossed corners do, the grid, and what it asks of its inputs.

use penumbra_core::Value;
use penumbra_gpu::{Gpu, Pixels};
use penumbra_graph::Op;

use super::{Rig, connect, create, gpu, scratch, set};
use crate::surfaces::{Surface, line};

const W: u32 = 192;
const H: u32 = 108;
const NODE: &str = "/s";

fn constant(path: &str, color: [f64; 4]) -> Op {
    create(
        path,
        "tex.constant",
        &[("width", Value::Int(16)), ("height", Value::Int(16)), ("color", Value::Vec4(color))],
    )
}

fn mapper(surfaces: &str) -> Op {
    create(
        NODE,
        "tex.surface_mapper",
        &[
            ("width", Value::Int(i64::from(W))),
            ("height", Value::Int(i64::from(H))),
            ("surfaces", surfaces.into()),
        ],
    )
}

/// Red on in0, green on in1, white on in2, a half transparent blue on in3.
fn rig(gpu: Gpu, surfaces: &str) -> Rig {
    let mut ops = vec![
        constant("/red", [1.0, 0.0, 0.0, 1.0]),
        constant("/green", [0.0, 1.0, 0.0, 1.0]),
        constant("/white", [1.0; 4]),
        constant("/blue", [0.0, 0.0, 1.0, 0.5]),
        mapper(surfaces),
    ];
    ops.extend(["/red", "/green", "/white", "/blue"].iter().zip(0..).map(|(c, i)| connect(c, NODE, i)));
    Rig::new(gpu, None, &ops)
}

/// Sets the surfaces and gives the next picture.
fn show(rig: &mut Rig, surfaces: &str) -> Pixels {
    edit(rig, set("/s.surfaces", surfaces.into()))
}

fn edit(rig: &mut Rig, op: Op) -> Pixels {
    let before = rig.version(NODE);
    rig.edit(&[op]);
    rig.clock.advance(1);
    let tex = rig.cook_until_new(NODE, before);
    rig.gpu.read(&tex).unwrap()
}

fn warning(rig: &Rig) -> String {
    rig.cooker.status(rig.id(NODE)).unwrap().warning.unwrap_or_default()
}

fn at(px: &Pixels, x: u32, y: u32) -> [f32; 4] {
    px.get(x, y).unwrap()
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
const NONE: [f32; 4] = [0.0; 4];

fn close(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 2e-3)
}

#[test]
fn a_straight_quad_is_the_mappers_picture() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("surface-mapper-quad");
    let waves = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { \
        return vec4f(0.3 + 0.6 * v.uv.x, 0.9 - 0.6 * v.uv.y, 0.5 + 0.3 * sin(v.uv.x * 31.0 + v.uv.y * 17.0), 1.0); }";
    std::fs::write(dir.join("waves.wgsl"), waves).unwrap();
    let size = [("width", Value::Int(i64::from(W))), ("height", Value::Int(i64::from(H)))];
    let mut content = vec![("file", "waves.wgsl".into()), ("resolution", "custom".into())];
    content.extend(size.iter().cloned());
    // The second time mirrored and with a part of the input.
    for (corners, part) in [
        ([[0.15, 0.05], [0.95, 0.12], [0.9, 0.92], [0.02, 0.98]], [0.0, 0.0, 1.0, 1.0]),
        ([[0.9, 0.1], [0.2, 0.2], [0.1, 0.9], [0.8, 0.7]], [0.25, 0.1, 0.5, 0.75]),
    ] {
        let mut own = size.to_vec();
        own.extend([
            ("fit", "stretch".into()),
            ("region", Value::Vec4(part)),
            ("corner_tl", Value::Vec2([corners[0][0], corners[0][1]])),
            ("corner_tr", Value::Vec2([corners[1][0] - 1.0, corners[1][1]])),
            ("corner_br", Value::Vec2([corners[2][0] - 1.0, corners[2][1] - 1.0])),
            ("corner_bl", Value::Vec2([corners[3][0], corners[3][1] - 1.0])),
        ]);
        let mut s = Surface::path("a", 0, &corners);
        s.kind = crate::surfaces::Kind::Quad;
        s.part = part;
        let ops = vec![
            create("/c", "tex.shader", &content),
            create("/m", "tex.mapper", &own),
            mapper(&line(&s)),
            connect("/c", "/m", 0),
            connect("/c", NODE, 0),
        ];
        let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
        let (ours, theirs) = (rig.pixels(NODE), rig.pixels("/m"));
        let (mut worst, mut inner) = (0.0f32, 0);
        for y in 0..H {
            for x in 0..W {
                let (a, b) = (at(&ours, x, y), at(&theirs, x, y));
                // The mapper has hard edges, this node smooth ones.
                if a[3] == 1.0 {
                    inner += 1;
                    worst = (0..3).fold(worst, |w, c| w.max((a[c] - b[c]).abs()));
                } else if a[3] == 0.0 {
                    assert_eq!(b[..3], [0.0; 3], "{x} {y}");
                }
            }
        }
        assert!(inner > W * H / 5, "{inner}");
        assert!(worst < 3e-3, "off by up to {worst}");
        assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    }
}

/// The soft edge at depth `d` pixels for a width of `soft` pixels.
fn softness(d: f64, soft: f64) -> f32 {
    let t = (d / soft).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

#[test]
fn soft_edges_are_as_wide_on_slants_and_curves() {
    let Some(gpu) = gpu() else { return };
    let soft = 12.0;
    let share = soft / f64::from(H);
    // A quad in strong perspective: 12 px from every edge, whatever the picture does there.
    let corners = [[30.0, 10.0], [170.0, 30.0], [150.0, 100.0], [10.0, 90.0]];
    let to = |p: &[f64; 2]| [p[0] / f64::from(W), p[1] / f64::from(H)];
    let mut s = Surface::path("a", 2, &corners.each_ref().map(to));
    (s.kind, s.soft) = (crate::surfaces::Kind::Quad, share);
    let mut rig = rig(gpu, &line(&s));
    let px = rig.pixels(NODE);
    let mut worst = 0.0f32;
    let mut partly = 0;
    for y in 0..H {
        for x in 0..W {
            let p = [f64::from(x) + 0.5, f64::from(y) + 0.5];
            // Clockwise, so inside is on the right of every edge.
            let d = (0..4)
                .map(|k| {
                    let (a, b) = (corners[k], corners[(k + 1) % 4]);
                    let e = [b[0] - a[0], b[1] - a[1]];
                    (e[0] * (p[1] - a[1]) - e[1] * (p[0] - a[0])) / e[0].hypot(e[1])
                })
                .fold(f64::INFINITY, f64::min);
            let a = at(&px, x, y);
            partly += u32::from(a[3] > 0.01 && a[3] < 0.99);
            worst = worst.max((a[3] - softness(d, soft)).abs());
            // Premultiplied white.
            assert!((a[0] - a[3]).abs() < 1e-3);
        }
    }
    assert!(partly > 3000 && worst < 0.01, "{partly} {worst}");

    // A circle of four bent edges, as a path and as a quad: the distance to the centre decides.
    let (c, r, k) = ([96.0, 54.0], 40.0, 0.5523);
    let on = |x: f64, y: f64| to(&[c[0] + r * x, c[1] + r * y]);
    let q = std::f64::consts::FRAC_1_SQRT_2;
    for (kind, turn) in [(crate::surfaces::Kind::Path, 0.0), (crate::surfaces::Kind::Quad, q)] {
        let (sin, cos) = if turn > 0.0 { (-q, q) } else { (0.0, 1.0) };
        let on = |x: f64, y: f64| on(x * cos - y * sin, x * sin + y * cos);
        let mut s = Surface::path("o", 2, &[on(0., -1.), on(1., 0.), on(0., 1.), on(-1., 0.)]);
        for (i, [a, b]) in [
            [on(k, -1.), on(1., -k)],
            [on(1., k), on(k, 1.)],
            [on(-k, 1.), on(-1., k)],
            [on(-1., -k), on(-k, -1.)],
        ]
        .into_iter()
        .enumerate()
        {
            s.set_handle(i, 0, a);
            s.set_handle(i, 1, b);
        }
        (s.kind, s.soft) = (kind, share);
        let px = show(&mut rig, &line(&s));
        let mut worst = 0.0f32;
        for y in 0..H {
            for x in 0..W {
                let d = r - (f64::from(x) + 0.5 - c[0]).hypot(f64::from(y) + 0.5 - c[1]);
                worst = worst.max((at(&px, x, y)[3] - softness(d, soft)).abs());
            }
        }
        // The curve itself is off a circle by 0.03 % of its radius, its pieces by 0.1 pixels.
        assert!(worst < 0.02, "{kind:?}: {worst}");
    }
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors());
}

#[test]
fn edges_are_smooth_without_softness() {
    let Some(gpu) = gpu() else { return };
    // An edge at x = 48.25, one at y = 27.5.
    let mut rig = rig(
        gpu,
        &format!(
            "a quad in2 {0:.5},{1:.5} 0.75,{1:.5} 0.75,0.75 {0:.5},0.75",
            48.25 / f64::from(W),
            27.5 / f64::from(H)
        ),
    );
    let px = rig.pixels(NODE);
    assert!((at(&px, 48, 50)[3] - 0.75).abs() < 0.01, "{:?}", at(&px, 48, 50));
    assert!((at(&px, 80, 27)[3] - 0.5).abs() < 0.01, "{:?}", at(&px, 80, 27));
    assert_eq!((at(&px, 47, 50), at(&px, 80, 26)), (NONE, NONE));
    assert_eq!(at(&px, 49, 50), [1.0; 4]);
}

const FULL: &str = "0,0 1,0 1,1 0,1";
const MIDDLE: &str = "0.25,0.25 0.75,0.25 0.75,0.75 0.25,0.75";

#[test]
fn later_surfaces_lie_in_front_and_hidden_ones_are_gone() {
    let Some(gpu) = gpu() else { return };
    let mut rig = rig(gpu, &format!("a quad in0 {FULL}\nb quad in1 {MIDDLE}"));
    let px = rig.pixels(NODE);
    assert_eq!((at(&px, 5, 5), at(&px, 96, 54)), (RED, GREEN));
    let px = show(&mut rig, &format!("b quad in1 {MIDDLE}\na quad in0 {FULL}"));
    assert_eq!(at(&px, 96, 54), RED);
    let px = show(&mut rig, &format!("b quad in1 {MIDDLE}\na quad in0 {FULL} off"));
    assert_eq!((at(&px, 5, 5), at(&px, 96, 54)), (NONE, GREEN));
    // Half transparent blue, premultiplied, over red and over nothing.
    let px = show(&mut rig, &format!("b quad in0 {MIDDLE}\na quad in3 {FULL}"));
    assert!(close(at(&px, 5, 5), [0.0, 0.0, 0.5, 0.5]), "{:?}", at(&px, 5, 5));
    assert!(close(at(&px, 96, 54), [0.5, 0.0, 0.5, 1.0]), "{:?}", at(&px, 96, 54));
    // Nothing at all is a transparent picture without a complaint.
    let px = show(&mut rig, "# empty");
    assert!(px.data.iter().all(|p| *p == NONE));
    assert_eq!(warning(&rig), "");
    // In the other formats too.
    for format in ["8", "32f"] {
        rig.edit(&[set("/s.surfaces", format!("a quad in0 {MIDDLE}").into())]);
        let px = edit(&mut rig, set("/s.format", format.into()));
        assert_eq!((at(&px, 5, 5), at(&px, 96, 54)), (NONE, RED), "{format}");
        // The pipelines of a format compile beside the show, which goes on in the one before.
        let wanted = if format == "8" { penumbra_gpu::BYTE_FORMAT } else { penumbra_gpu::FLOAT_FORMAT };
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while rig.tex(NODE).unwrap().format() != wanted {
            assert!(std::time::Instant::now() < until, "{format} never came");
            std::thread::sleep(std::time::Duration::from_millis(5));
            rig.cook(NODE);
        }
        assert_eq!(at(&rig.gpu.read(&rig.tex(NODE).unwrap()).unwrap(), 96, 54), RED, "{format}");
    }
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors());
}

#[test]
fn a_part_of_the_input_fills_the_surface() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("surface-mapper-part");
    // Red is the place across, green the place down.
    let places = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(v.uv, 0.0, 1.0); }";
    std::fs::write(dir.join("places.wgsl"), places).unwrap();
    let ops = vec![
        create(
            "/c",
            "tex.shader",
            &[
                ("file", "places.wgsl".into()),
                ("resolution", "custom".into()),
                ("width", Value::Int(256)),
                ("height", Value::Int(256)),
            ],
        ),
        mapper(&format!("a quad in0 {MIDDLE} part 0.5,0.25 0.25,0.5")),
        connect("/c", NODE, 0),
    ];
    let mut rig = Rig::new(gpu, Some(&dir), &ops);
    let check = |px: &Pixels| {
        let [r, g, ..] = at(px, 96, 54);
        assert!((r - 0.625).abs() < 0.01 && (g - 0.5).abs() < 0.01, "the middle: {r} {g}");
        let [r, g, ..] = at(px, 49, 28);
        assert!((r - 0.505).abs() < 0.01 && (g - 0.26).abs() < 0.02, "the top left: {r} {g}");
    };
    check(&rig.pixels(NODE));
    // A path stretches it over its box: here the corners are cut off.
    check(&show(
        &mut rig,
        "a path in0 0.25,0.25 0.7,0.25 0.75,0.3 0.75,0.75 0.25,0.75 part 0.5,0.25 0.25,0.5",
    ));
    // Turned it is the same part: its lower left corner lies at the top left.
    let px = show(&mut rig, &format!("a quad in0 {MIDDLE} part 0.5,0.25 0.25,0.5 turn 90"));
    let [r, g, ..] = at(&px, 96, 54);
    assert!((r - 0.625).abs() < 0.01 && (g - 0.5).abs() < 0.01, "the middle: {r} {g}");
    let [r, g, ..] = at(&px, 49, 28);
    assert!((r - 0.505).abs() < 0.01 && (g - 0.745).abs() < 0.01, "the top left: {r} {g}");
}

/// A rig with a picture of `w` x `h` blocks in colours that all differ, on in0.
fn rig_of_blocks(gpu: Gpu, dir: &std::path::Path, (w, h): (u32, u32), surfaces: &str) -> Rig {
    let blocks = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { \
        let b = floor(v.pos.xy / 4.0); \
        return vec4f(fract(b * vec2f(0.17, 0.23) + b.yx * 0.31), fract((b.x + b.y * 3.0) * 0.13), 1.0); }";
    std::fs::write(dir.join("blocks.wgsl"), blocks).unwrap();
    let params = [
        ("file", "blocks.wgsl".into()),
        ("resolution", "custom".into()),
        ("width", Value::Int(i64::from(w))),
        ("height", Value::Int(i64::from(h))),
    ];
    let ops = vec![create("/c", "tex.shader", &params), mapper(surfaces), connect("/c", NODE, 0)];
    Rig::new(gpu, Some(dir), &ops)
}

/// The pixels of a square picture of side `n`, mirrored left to right first, if at all, and then turned
/// clockwise `quarters` times, one pixel after the other.
fn turned(px: &Pixels, n: u32, way: crate::surfaces::Turn) -> Vec<Vec<[f32; 4]>> {
    let mut rows: Vec<Vec<_>> = (0..n).map(|y| (0..n).map(|x| at(px, x, y)).collect()).collect();
    if way.is_mirrored() {
        rows.iter_mut().for_each(|r| r.reverse());
    }
    for _ in 0..way.degrees() / 90 {
        // The lowest row becomes the left column.
        rows = (0..n as usize).map(|i| rows.iter().rev().map(|r| r[i]).collect()).collect();
    }
    rows
}

#[test]
fn a_picture_is_turned_and_mirrored_pixel_by_pixel() {
    let Some(gpu) = gpu() else { return };
    // A square of 48 pixels at 72, 30, as a quad and as a path.
    let (n, left, top) = (48, 72, 30);
    let to = |x: u32, y: u32| [f64::from(x) / f64::from(W), f64::from(y) / f64::from(H)];
    let points = [to(left, top), to(left + n, top), to(left + n, top + n), to(left, top + n)];
    let dir = scratch("surface-mapper-turn");
    let mut rig = rig_of_blocks(gpu, &dir, (n, n), "");
    let source = rig.pixels("/c");
    rig.pixels(NODE);
    for kind in [crate::surfaces::Kind::Quad, crate::surfaces::Kind::Path] {
        for way in crate::surfaces::turn::all() {
            let mut s = Surface::path("a", 0, &points);
            (s.kind, s.turn) = (kind, way);
            let text = line(&s);
            let px = show(&mut rig, &text);
            let want = turned(&source, n, way);
            for (y, row) in want.iter().enumerate().take(n as usize - 1).skip(1) {
                for (x, want) in row.iter().enumerate().take(n as usize - 1).skip(1) {
                    let got = at(&px, left + x as u32, top + y as u32);
                    assert!(
                        got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.01),
                        "{text}: {x} {y}: {got:?} {want:?}"
                    );
                }
            }
        }
    }
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors());
}

/// On a bent quad a turned picture is the picture on the same outline whose corners are counted
/// from elsewhere.
#[test]
fn a_turned_picture_bends_with_its_quad() {
    let Some(gpu) = gpu() else { return };
    let mut bent = Surface::path("a", 0, &[[0.2, 0.15], [0.8, 0.25], [0.7, 0.9], [0.15, 0.75]]);
    bent.kind = crate::surfaces::Kind::Quad;
    bent.bend_through(0, [0.5, 0.05]);
    bent.set_handle(1, 0, [0.95, 0.4]);
    let dir = scratch("surface-mapper-turn-bent");
    let mut rig = rig_of_blocks(gpu, &dir, (64, 48), "");
    rig.pixels("/c");
    rig.pixels(NODE);
    for way in crate::surfaces::turn::all().skip(1) {
        let mut s = bent.clone();
        (s.turn, s.part) = (way, [0.25, 0.0, 0.5, 0.75]);
        let mut same = Surface { turn: crate::surfaces::Turn::default(), ..s.clone() };
        // The picture's top left corner goes one corner on with each turn, and its top edge with it.
        same.points.rotate_left(way.degrees() as usize / 90);
        if way.is_mirrored() {
            // Round the other way: the corners swap in pairs, and each edge runs backwards.
            let p = same.points.clone();
            let edge = |from: usize, edge: usize| crate::surfaces::Point {
                at: p[from].at,
                bend: p[edge].bend.map(|[a, b]| [b, a]),
            };
            same.points = vec![edge(1, 0), edge(0, 3), edge(3, 2), edge(2, 1)];
        }
        let (a, b) = (show(&mut rig, &line(&s)), show(&mut rig, &line(&same)));
        let drawn = a.data.iter().filter(|p| p[3] == 1.0).count();
        // Two triangles of a cell cut it the other way: a little off inside a cell.
        let off: f32 =
            a.data.iter().zip(&b.data).map(|(a, b)| (0..4).map(|c| (a[c] - b[c]).abs()).sum::<f32>()).sum();
        let whole: f32 = a.data.iter().flatten().sum();
        assert!(drawn > 5000 && off < whole * 0.01, "{way:?}: {off} of {whole}, {drawn}");
    }
}

#[test]
fn an_unwired_input_leaves_its_surface_out_and_says_so() {
    let Some(gpu) = gpu() else { return };
    let mut rig = rig(gpu, &format!("a quad in0 {FULL}\nsign quad in9 {MIDDLE}"));
    let px = rig.pixels(NODE);
    assert_eq!(at(&px, 96, 54), RED, "never the grid");
    assert_eq!(warning(&rig), "nothing is wired to in9, which `sign` shows");
    show(&mut rig, &format!("a quad in0 {FULL}\nsign quad in9 {MIDDLE} off"));
    assert_eq!(warning(&rig), "");
}

/// The rig with a camera `/cam` on in4 that has not sent a picture yet, and on in5 a picture file
/// `/gone` that does not exist.
fn rig_with_late_inputs(gpu: Gpu, surfaces: &str) -> Rig {
    let mut rig = rig(gpu, surfaces);
    rig.edit(&[
        create("/cam", "tex.video_in", &[("device", "later".into())]),
        create("/gone", "tex.image_file", &[("file", "gone.png".into())]),
        connect("/cam", NODE, 4),
        connect("/gone", NODE, 5),
    ]);
    rig
}

/// The camera sends its first picture, a bright one.
fn arrive(rig: &Rig) {
    rig.camera.feed(&penumbra_camera::Key::new("later", ""), super::camera_frame(235, 128, 128));
}

/// Cooks a few frames and gives the picture and the warning.
fn frames(rig: &mut Rig) -> (Pixels, String) {
    for _ in 0..3 {
        rig.clock.advance(1);
        rig.cook(NODE);
    }
    let tex = rig.tex(NODE).unwrap();
    (rig.gpu.read(&tex).unwrap(), warning(rig))
}

const LEFT: &str = "0,0 0.5,0 0.5,1 0,1";
const RIGHT: &str = "0.5,0 1,0 1,1 0.5,1";

#[test]
fn a_surface_whose_input_has_to_come_keeps_its_picture_and_the_others_go_on() {
    let Some(gpu) = gpu() else { return };
    let mut rig = rig_with_late_inputs(gpu, &format!("a quad in0 {LEFT}\nb quad in1 {RIGHT}"));
    let px = rig.pixels(NODE);
    assert_eq!((at(&px, 20, 54), at(&px, 170, 54)), (RED, GREEN));
    // `a` shows the camera now, which still opens.
    rig.edit(&[set("/s.surfaces", format!("a quad in4 {LEFT}\nb quad in1 {RIGHT}").into())]);
    let (px, warning) = frames(&mut rig);
    assert_eq!((at(&px, 20, 54), at(&px, 170, 54)), (RED, GREEN), "no black");
    assert_eq!(warning, "in4 has no picture yet, so `a` keeps the last one it had");
    // `b` stays live meanwhile, and `a` can get another name and another edge.
    rig.edit(&[set("/green.color", Value::Vec4([0.0, 0.0, 1.0, 1.0]))]);
    assert_eq!(at(&frames(&mut rig).0, 170, 54), [0.0, 0.0, 1.0, 1.0]);
    rig.edit(&[set("/s.surfaces", format!("z quad in4 {LEFT} soft 0.01\nb quad in1 {RIGHT}").into())]);
    assert_eq!(at(&frames(&mut rig).0, 20, 54), RED);
    // The picture comes.
    arrive(&rig);
    let (px, warning) = frames(&mut rig);
    assert!(at(&px, 20, 54)[..3].iter().all(|v| *v > 0.9), "{:?}", at(&px, 20, 54));
    assert_eq!((at(&px, 170, 54), warning.as_str()), ([0.0, 0.0, 1.0, 1.0], ""));
}

#[test]
fn with_nothing_else_to_draw_the_last_picture_stays_until_the_input_comes() {
    let Some(gpu) = gpu() else { return };
    let both = |a: &str, b: &str| format!("a quad in0 {FULL} {a}\nb quad in4 {FULL} {b}");
    let mut rig = rig_with_late_inputs(gpu, &both("", "off"));
    assert_eq!(at(&rig.pixels(NODE), 96, 54), RED);
    // From one to the other in one edit: no black frame between them.
    rig.edit(&[set("/s.surfaces", both("off", "").into())]);
    let (px, warning) = frames(&mut rig);
    assert_eq!(at(&px, 96, 54), RED);
    assert_eq!(warning, "in4 has no picture yet, so `b` does not show");
    // Hidden too, nothing waits any more.
    assert_eq!(at(&show(&mut rig, &both("off", "off")), 96, 54), NONE);
    // A camera that never comes does not keep a surface on the projector that is hidden later.
    let px = show(&mut rig, &both("", ""));
    assert_eq!((at(&px, 96, 54), super::surface_mapper::warning(&rig).is_empty()), (RED, false));
    assert_eq!(at(&show(&mut rig, &both("off", "")), 96, 54), NONE);
    arrive(&rig);
    let (px, warning) = frames(&mut rig);
    assert!(at(&px, 96, 54)[0] > 0.9 && warning.is_empty(), "{:?} {warning}", at(&px, 96, 54));
}

#[test]
fn an_input_whose_source_failed_is_named() {
    let Some(gpu) = gpu() else { return };
    // From the start: nothing to show, and not waiting for ever without a word.
    let mut rig = rig_with_late_inputs(gpu, &format!("sign quad in5 {LEFT}"));
    let px = rig.pixels(NODE);
    assert!(px.data.iter().all(|p| *p == NONE));
    assert!(rig.cooker.status(rig.id("/gone")).unwrap().error.is_some());
    assert_eq!(warning(&rig), "in5 gives no picture, so `sign` does not show");
    // One that showed something goes on showing it.
    show(&mut rig, &format!("sign quad in0 {LEFT}"));
    let px = show(&mut rig, &format!("sign quad in5 {LEFT}"));
    assert_eq!(at(&px, 20, 54), RED);
    assert_eq!(warning(&rig), "in5 gives no picture, so `sign` keeps the last one it had");
    // Unwired is the user's own doing: that surface goes dark.
    let px = edit(&mut rig, Op::Disconnect { to: NODE.parse().unwrap(), input: 5 });
    assert_eq!(at(&px, 20, 54), NONE);
    assert_eq!(warning(&rig), "nothing is wired to in5, which `sign` shows");
}

#[test]
fn crossed_corners_keep_the_last_shape_and_the_picture_goes_on() {
    let Some(gpu) = gpu() else { return };
    let crossed = "0.25,0.25 0.75,0.25 0.25,0.75 0.75,0.75";
    // Crossed from the start: left out.
    let mut rig = rig(gpu, &format!("a quad in0 {crossed}"));
    let px = rig.pixels(NODE);
    assert!(px.data.iter().all(|p| *p == NONE));
    assert!(warning(&rig).contains("`a` cross, so it does not show"), "{}", warning(&rig));
    let good = show(&mut rig, &format!("a quad in0 {MIDDLE}"));
    let held = show(&mut rig, &format!("a quad in0 {crossed}"));
    assert_eq!(good.data, held.data);
    assert!(warning(&rig).contains("`a` cross, so it stays as it was"), "{}", warning(&rig));
    // Another name while they cross.
    let renamed = show(&mut rig, &format!("b quad in0 {crossed}"));
    assert_eq!(good.data, renamed.data);
    assert!(warning(&rig).contains("`b` cross, so it stays as it was"), "{}", warning(&rig));
    show(&mut rig, &format!("a quad in0 {crossed}"));
    // Hidden and shown again it still has it, and its picture is live.
    show(&mut rig, &format!("a quad in0 {crossed} off"));
    assert_eq!(show(&mut rig, &format!("a quad in0 {crossed}")).data, good.data);
    let px = edit(&mut rig, set("/red.color", Value::Vec4([0.0, 0.0, 1.0, 1.0])));
    assert_eq!(at(&px, 96, 54), [0.0, 0.0, 1.0, 1.0]);
    // A broken line: an error, and the last picture stays.
    let before = rig.tex(NODE).unwrap();
    rig.edit(&[set("/s.surfaces", "a quad in0 0,0".into())]);
    rig.cook(NODE);
    let status = rig.cooker.status(rig.id(NODE)).unwrap();
    assert!(status.error.unwrap().starts_with("surfaces, line 1: "));
    assert!(rig.tex(NODE).unwrap().same(&before));
}

#[test]
fn a_path_that_crosses_itself_is_filled_even_odd() {
    let Some(gpu) = gpu() else { return };
    // A square run round twice, the second time smaller: a hole in the middle.
    let mut rig = rig(
        gpu,
        "a path in0 0.1,0.1 0.9,0.1 0.9,0.9 0.1,0.9 0.1,0.1 0.3,0.3 0.7,0.3 0.7,0.7 0.3,0.7 0.3,0.3",
    );
    let px = rig.pixels(NODE);
    assert_eq!((at(&px, 96, 54), at(&px, 30, 54), at(&px, 96, 20)), (NONE, RED, RED));
    // An eight: both halves.
    let px = show(&mut rig, "a path in0 0.1,0.1 0.9,0.9 0.9,0.1 0.1,0.9");
    assert_eq!((at(&px, 40, 54), at(&px, 150, 54), at(&px, 96, 10)), (RED, RED, NONE));
}

#[test]
fn a_bend_that_folds_does_not_add_up() {
    let Some(gpu) = gpu() else { return };
    // The top edge bulges down through the bottom one. Half transparent, so a pixel drawn twice
    // would be denser.
    let mut s = Surface::quad("a", 3, [0.2, 0.3, 0.6, 0.3]);
    s.bend_through(0, [0.5, 0.95]);
    s.bend_through(1, [0.4, 0.5]);
    let mut rig = rig(gpu, &line(&s));
    let px = rig.pixels(NODE);
    let most = px.data.iter().fold(0.0f32, |m, p| m.max(p[3]));
    let drawn = px.data.iter().filter(|p| p[3] > 0.49).count();
    assert!(most <= 0.501 && drawn > 500, "{most} {drawn}");
}

#[test]
fn the_smooth_edge_goes_all_round_a_strongly_bent_quad() {
    let Some(gpu) = gpu() else { return };
    let mut rig = rig(gpu, "");
    rig.pixels(NODE);
    let mut rnd = crate::surfaces::tests::random();
    let size = (W, H);
    let (mut edge, mut missing) = (0, 0);
    for _ in 0..40 {
        let mut s = Surface::quad("a", 2, [0.3, 0.3, 0.4, 0.4]);
        for k in 0..4 {
            s.set_handle(k, 0, [rnd(), rnd()]);
            s.set_handle(k, 1, [rnd(), rnd()]);
        }
        // Through the text, as the node reads it.
        let s = crate::surfaces::parse(&line(&s)).unwrap().remove(0);
        let px = show(&mut rig, &line(&s));
        let mesh = crate::surfaces::mesh(&s, size, 0.0).unwrap();
        for y in 0..H {
            for x in 0..W {
                let d = crate::surfaces::tests::depth(&mesh.outline, [x as f32 + 0.5, y as f32 + 0.5]);
                if d.abs() < 0.45 {
                    edge += 1;
                    missing += u32::from((at(&px, x, y)[3] - (d + 0.5)).abs() > 0.02);
                }
            }
        }
    }
    assert!(edge > 5000 && missing == 0, "{missing} of {edge}");
}

#[test]
fn an_unseen_input_rests() {
    let Some(gpu) = gpu() else { return };
    let text = |off: &str| format!("a quad in0 {LEFT}{off}\nb quad in1 {RIGHT}\nc quad in2 {MIDDLE} off");
    let mut rig = rig(gpu, &text(""));
    rig.pixels(NODE);
    let cooks = |rig: &Rig, path: &str| rig.cooker.status(rig.id(path)).map_or(0, |s| s.version);
    assert_eq!((cooks(&rig, "/white"), cooks(&rig, "/blue")), (0, 0), "nobody shows them");
    // Hidden: a change upstream does not reach the input.
    assert_eq!(at(&show(&mut rig, &text(" off")), 20, 54), NONE);
    let rested = cooks(&rig, "/red");
    rig.edit(&[set("/red.color", Value::Vec4([0.0, 0.0, 1.0, 1.0]))]);
    rig.clock.advance(1);
    rig.cook(NODE);
    assert_eq!(cooks(&rig, "/red"), rested);
    assert_eq!(at(&show(&mut rig, &text("")), 20, 54), [0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn the_grid_has_the_surfaces_colour_and_covers_what_lies_behind() {
    let Some(gpu) = gpu() else { return };
    let text = format!(
        "a quad in0 {FULL} soft 0.3\nwindow quad in60 0.2,0.2 0.8,0.2 0.8,0.8 0.2,0.8\nc path in0 0.4,0.85 0.6,0.85 0.5,0.95"
    );
    let mut rig = rig(gpu, &text);
    rig.cook(NODE);
    rig.edit(&[set("/s.width", Value::Int(960)), set("/s.height", Value::Int(540))]);
    let px = edit(&mut rig, set("/s.pattern", Value::Bool(true)));
    assert_eq!(warning(&rig), "", "the grid needs no inputs");
    let linear = penumbra_gpu::readback::srgb_to_linear;
    let colors = crate::surfaces::colors(&crate::surfaces::parse(&text).unwrap());
    let colour = |i: usize| colors[i].map(linear);
    let is = |p: [f32; 4], c: [f32; 3]| p[3] == 1.0 && (0..3).all(|k| (p[k] - c[k]).abs() < 0.01);
    assert!(is(at(&px, 0, 270), colour(0)), "{:?}", at(&px, 0, 270));
    // The window's outline at its left edge, x = 192, and black between its lines.
    assert!(is(at(&px, 192, 250), colour(1)), "{:?}", at(&px, 192, 250));
    assert_eq!(at(&px, 240, 120), [0.0, 0.0, 0.0, 1.0]);
    assert!(is(at(&px, 480, 459), colour(2)), "{:?}", at(&px, 480, 459));
    // The name is white on black in the middle.
    let white = (300..660)
        .flat_map(|x| (230..310).map(move |y| (x, y)))
        .filter(|(x, y)| at(&px, *x, *y) == [1.0; 4])
        .count();
    assert!(white > 400, "{white}");
    if let Some(dir) = std::env::var_os("PENUMBRA_LOOK") {
        std::fs::write(std::path::Path::new(&dir).join("grid.png"), px.to_png().unwrap()).unwrap();
    }
    // Turned, the name runs down.
    let mut extent = |words: &str| {
        let px = show(&mut rig, &format!("window quad in0 0.2,0.2 0.8,0.2 0.8,0.8 0.2,0.8 {words}"));
        let ink: Vec<(u32, u32)> = (0..540)
            .flat_map(|y| (0..960).map(move |x| (x, y)))
            .filter(|(x, y)| at(&px, *x, *y) == [1.0; 4])
            .collect();
        let size = |v: Vec<u32>| v.iter().max().unwrap() - v.iter().min().unwrap();
        (size(ink.iter().map(|p| p.0).collect()), size(ink.iter().map(|p| p.1).collect()))
    };
    let ((w, h), (tw, th)) = (extent(""), extent("turn 90"));
    assert!(w > 3 * h && th > 3 * tw, "{w} {h}, turned {tw} {th}");
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors());
}

#[test]
fn the_inputs_get_the_size_their_surfaces_need() {
    let Some(gpu) = gpu() else { return };
    let size = [("width", Value::Int(1920)), ("height", Value::Int(1080))];
    let mut ops: Vec<Op> =
        ["/big", "/part", "/idle", "/side"].iter().map(|p| create(p, "tex.constant", &size)).collect();
    ops.push(create(
        NODE,
        "tex.surface_mapper",
        &[
            size[0].clone(),
            size[1].clone(),
            // A third of the picture wide and high; a half showing a quarter of its input, and
            // the same input small elsewhere.
            (
                "surfaces",
                "a quad in0 0,0 0.3333,0 0.3333,0.3333 0,0.3333\nb quad in1 0.5,0 1,0 1,0.5 0.5,0.5 part 0,0 0.25,0.25\nc path in1 0,0.9 0.1,0.9 0.1,1 0,1\nd quad in3 0,0.5 0.3333,0.5 0.3333,0.8333 0,0.8333 mirror turn 90"
                    .into(),
            ),
        ],
    ));
    ops.push(create("/p", "out.projector", &[("fit", "stretch".into())]));
    ops.extend([
        connect("/big", NODE, 0),
        connect("/part", NODE, 1),
        connect("/idle", NODE, 2),
        connect("/side", NODE, 3),
    ]);
    ops.push(connect(NODE, "/p", 0));
    let mut rig = Rig::new(gpu, None, &ops);
    rig.pixels(NODE);
    let report = crate::res::analyze(&crate::res::Scene {
        net: &rig.net,
        types: &rig.types,
        cooker: &rig.cooker,
        board: None,
        max_side: 16384,
    });
    let node = |path: &str| report.nodes.iter().find(|n| n.path == path);
    let near = |a: [u32; 2], b: [u32; 2]| a[0].abs_diff(b[0]) < 3 && a[1].abs_diff(b[1]) < 3;
    assert!(near(node("/big").unwrap().needed, [640, 360]), "{:?}", node("/big"));
    assert_eq!(node("/big").unwrap().suggested, Some([640, 360]));
    assert!(near(node("/part").unwrap().needed, [3840, 2160]), "{:?}", node("/part"));
    assert!(node(NODE).unwrap().sets_size);
    assert!(near(node("/side").unwrap().needed, [360, 640]), "on its side: {:?}", node("/side"));
    assert!(node("/idle").is_none(), "no surface shows it");
}
