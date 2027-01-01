//! `tex.surface_mapper` on WARP: a straight quad is the mapper's picture, soft edges are as wide on
//! slants and curves as their number says, order, parts, brightness by name, what an unwired input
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
fn level_fades_by_surface_and_by_group_and_an_unseen_input_rests() {
    let Some(gpu) = gpu() else { return };
    let text = format!(
        "a quad in0 0,0 0.5,0 0.5,1 0,1 group walls\nb quad in1 0.5,0 1,0 1,1 0.5,1 group walls\nc quad in2 {MIDDLE} off"
    );
    let mut rig = rig(gpu, &text);
    rig.edit(&[
        create(
            "/l",
            "chan.constant",
            &[("rows", Value::Int(2)), ("name0", "a".into()), ("value0", Value::Float(0.5))],
        ),
        connect("/l", NODE, 64),
    ]);
    rig.cook("/l");
    rig.edit(&[set("/l.name1", "walls".into()), set("/l.value1", Value::Float(0.5))]);
    let px = rig.pixels(NODE);
    let cooks = |rig: &Rig, path: &str| rig.cooker.status(rig.id(path)).map_or(0, |s| s.version);
    // The surface's own channel times its group's; brightness is alpha too.
    assert!(close(at(&px, 20, 54), [0.25, 0.0, 0.0, 0.25]), "{:?}", at(&px, 20, 54));
    assert!(close(at(&px, 170, 54), [0.0, 0.5, 0.0, 0.5]), "{:?}", at(&px, 170, 54));
    assert_eq!((cooks(&rig, "/white"), cooks(&rig, "/blue")), (0, 0), "nobody shows them");
    // At 0 the input rests: a change upstream does not reach it.
    let px = edit(&mut rig, set("/l.value0", Value::Float(0.0)));
    assert_eq!(at(&px, 20, 54), NONE);
    let rested = cooks(&rig, "/red");
    rig.edit(&[set("/red.color", Value::Vec4([0.0, 0.0, 1.0, 1.0]))]);
    rig.clock.advance(1);
    rig.cook(NODE);
    assert_eq!(cooks(&rig, "/red"), rested);
    // Above 1 is 1.
    rig.edit(&[set("/l.value1", Value::Float(7.0))]);
    let px = edit(&mut rig, set("/l.value0", Value::Float(1.0)));
    assert_eq!((at(&px, 20, 54), at(&px, 170, 54)), ([0.0, 0.0, 1.0, 1.0], GREEN));
    // The whole group out: nothing is left, and nothing of it is an error.
    let px = edit(&mut rig, set("/l.value1", Value::Float(-1.0)));
    assert!(px.data.iter().all(|p| *p == NONE));
    assert_eq!(warning(&rig), "");
    // The grid shows the surfaces whatever the level, without any input.
    let px = edit(&mut rig, set("/s.pattern", Value::Bool(true)));
    assert_eq!(at(&px, 20, 54)[3], 1.0);
}

#[test]
fn a_surface_called_like_its_group_fades_once() {
    use penumbra_core::{Channel, Chans};
    let channel = |name: &str, v: f64| Channel { name: name.parse().unwrap(), samples: vec![v] };
    let chans = Chans::new(60.0, vec![channel("sun", 0.5), channel("sky", 0.5)]).unwrap();
    let level = |name, group| super::super::surface_mapper::level(Some(&chans), name, group);
    assert_eq!(level("sun", Some("sun")), 0.5);
    assert_eq!(level("sun", Some("sky")), 0.25);
    assert_eq!((level("moon", Some("sky")), level("moon", None)), (0.5, 1.0));
}

#[test]
fn the_grid_has_the_groups_colour_and_covers_what_lies_behind() {
    let Some(gpu) = gpu() else { return };
    let text = format!(
        "a quad in0 {FULL} group walls soft 0.3\nwindow quad in60 0.2,0.2 0.8,0.2 0.8,0.8 0.2,0.8 group windows\nc path in0 0.4,0.85 0.6,0.85 0.5,0.95"
    );
    let mut rig = rig(gpu, &text);
    rig.cook(NODE);
    rig.edit(&[set("/s.width", Value::Int(960)), set("/s.height", Value::Int(540))]);
    let px = edit(&mut rig, set("/s.pattern", Value::Bool(true)));
    assert_eq!(warning(&rig), "", "the grid needs no inputs");
    let linear = penumbra_gpu::readback::srgb_to_linear;
    let colour = |i: usize| crate::shapes::PALETTE[i].map(linear);
    let is = |p: [f32; 4], c: [f32; 3]| p[3] == 1.0 && (0..3).all(|k| (p[k] - c[k]).abs() < 0.01);
    assert!(is(at(&px, 0, 270), colour(0)), "{:?}", at(&px, 0, 270));
    // The window's outline at its left edge, x = 192, and black between its lines.
    assert!(is(at(&px, 192, 250), colour(1)), "{:?}", at(&px, 192, 250));
    assert_eq!(at(&px, 240, 120), [0.0, 0.0, 0.0, 1.0]);
    assert!(is(at(&px, 480, 459), crate::surfaces::PLAIN.map(linear)), "{:?}", at(&px, 480, 459));
    // The name is white on black in the middle.
    let white = (300..660)
        .flat_map(|x| (230..310).map(move |y| (x, y)))
        .filter(|(x, y)| at(&px, *x, *y) == [1.0; 4])
        .count();
    assert!(white > 400, "{white}");
    if let Some(dir) = std::env::var_os("PENUMBRA_LOOK") {
        std::fs::write(std::path::Path::new(&dir).join("grid.png"), px.to_png().unwrap()).unwrap();
    }
    assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors());
}

#[test]
fn the_inputs_get_the_size_their_surfaces_need() {
    let Some(gpu) = gpu() else { return };
    let size = [("width", Value::Int(1920)), ("height", Value::Int(1080))];
    let mut ops: Vec<Op> =
        ["/big", "/part", "/idle"].iter().map(|p| create(p, "tex.constant", &size)).collect();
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
                "a quad in0 0,0 0.3333,0 0.3333,0.3333 0,0.3333\nb quad in1 0.5,0 1,0 1,0.5 0.5,0.5 part 0,0 0.25,0.25\nc path in1 0,0.9 0.1,0.9 0.1,1 0,1"
                    .into(),
            ),
        ],
    ));
    ops.push(create("/p", "out.projector", &[("fit", "stretch".into())]));
    ops.extend([connect("/big", NODE, 0), connect("/part", NODE, 1), connect("/idle", NODE, 2)]);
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
    assert!(node("/idle").is_none(), "no surface shows it");
}
