//! `tex.math` on WARP, each in a graph: what an expression sees and gives, pictures of other
//! sizes, values no picture should hold, and what happens while someone types.

use std::time::{Duration, Instant};

use penumbra_core::{Rate, Value};
use penumbra_gpu::Pixels;
use penumbra_graph::{Density, JobStatus, Op, reads};

use super::{Rig, connect, create, gpu, set};

const KIND: &str = "tex.math";

fn math(path: &str, expression: &str, [w, h]: [i64; 2]) -> Op {
    let p = [("expression", expression.into()), ("width", Value::Int(w)), ("height", Value::Int(h))];
    create(path, KIND, &p)
}

fn colour(path: &str, c: [f64; 4], [w, h]: [i64; 2]) -> Op {
    let p = [("color", Value::Vec4(c)), ("width", Value::Int(w)), ("height", Value::Int(h))];
    create(path, "tex.constant", &p)
}

/// Cooks `/m` until nothing compiles any more and it has no error, and reads it.
fn settled(rig: &mut Rig) -> Pixels {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cook("/m");
        let s = rig.cooker.status(rig.id("/m")).unwrap();
        // On a busy machine the compile may still wait for a thread.
        let busy = matches!(s.job, Some(JobStatus::Queued | JobStatus::Running { .. }));
        if !busy
            && s.error.is_none()
            && let Some(t) = rig.tex("/m")
        {
            assert_eq!(rig.gpu.errors().count, 0, "{:?}", rig.gpu.errors().last);
            return rig.gpu.read(&t).unwrap();
        }
        assert!(Instant::now() < deadline, "{s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn say(rig: &mut Rig, expression: &str) -> Pixels {
    rig.edit(&[set("/m.expression", expression.into())]);
    settled(rig)
}

fn warning(rig: &Rig) -> Option<String> {
    rig.cooker.status(rig.id("/m")).unwrap().warning.clone()
}

fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 2e-3)
}

#[test]
fn an_expression_combines_pictures() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        colour("/a", [0.5, 2.0, 0.25, 1.0], [4, 2]),
        colour("/b", [0.75, 0.5, 0.25, 1.0], [7, 5]),
        create("/m", KIND, &[]),
        connect("/a", "/m", 0),
        connect("/b", "/m", 1),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    // As made it passes the picture on.
    let px = settled(&mut rig);
    assert_eq!((px.width, px.height), (4, 2), "the first input's size");
    assert_eq!(px.get(3, 1), Some([0.5, 2.0, 0.25, 1.0]));
    // Three numbers keep in0's alpha, above 1 stays, and another size is stretched.
    let p = say(&mut rig, "abs(in0.rgb - in1.rgb)").get(2, 1).unwrap();
    assert!(near(p, [0.25, 1.5, 0.0, 1.0]), "{p:?}");
    let p = say(&mut rig, "in0.rgb - in1.rgb").get(0, 0).unwrap();
    assert!(near(p, [-0.25, 1.5, 0.0, 1.0]), "below 0 stays: {p:?}");
    // Four numbers are the pixel as it goes out.
    let p = say(&mut rig, "mix(in0, in1, a) * b").get(0, 0).unwrap();
    assert_eq!(p, [0.0; 4]);
    rig.edit(&[set("/m.a", Value::Float(0.5)), set("/m.b", Value::Float(0.5))]);
    rig.cook("/m");
    let p = rig.gpu.read(&rig.tex("/m").unwrap()).unwrap().get(0, 0).unwrap();
    assert!(near(p, [0.3125, 0.625, 0.125, 0.5]), "new numbers show at the next cook: {p:?}");
    // One the expression reads and nobody wired is transparent black, and is shown.
    let p = say(&mut rig, "in0 + in5").get(0, 0).unwrap();
    assert_eq!(p, [0.5, 2.0, 0.25, 1.0]);
    let mask = rig.cooker.status(rig.id("/m")).unwrap().reads;
    assert!(reads(mask, 5) && !reads(mask, 1), "{mask:b}");
    // Without in0 the size is in1's, and the result is opaque.
    rig.edit(&[Op::Disconnect { to: "/m".parse().unwrap(), input: 0 }]);
    let px = say(&mut rig, "in1.g");
    assert_eq!((px.width, px.height), (7, 5));
    assert!(near(px.get(6, 4).unwrap(), [0.5, 0.5, 0.5, 1.0]));
}

#[test]
fn the_numbers_an_expression_gives_become_a_colour() {
    let Some(gpu) = gpu() else { return };
    // Half transparent orange: premultiplied [0.5, 0.25, 0, 0.5].
    let ops = [colour("/a", [1.0, 0.5, 0.0, 0.5], [1, 1]), create("/m", KIND, &[]), connect("/a", "/m", 0)];
    let mut rig = Rig::new(gpu, None, &ops);
    for (e, want) in [
        ("in0", [0.5, 0.25, 0.0, 0.5]),
        ("in0.r", [0.5, 0.5, 0.5, 0.5]),
        ("in0.rg", [0.5, 0.25, 0.0, 0.5]),
        ("in0.bgr", [0.0, 0.25, 0.5, 0.5]),
        ("vec4f(0.1, 0.2, 0.3, 1.0)", [0.1, 0.2, 0.3, 1.0]),
        ("pn_unpremultiply(in0).rgb * 0.5", [0.5, 0.25, 0.0, 0.5]),
        // Whole numbers and comparisons.
        ("2", [2.0, 2.0, 2.0, 0.5]),
        ("vec3i(pixel.xyx) + 1", [1.0, 1.0, 1.0, 0.5]),
        ("in0.r > in0.g", [1.0, 1.0, 1.0, 0.5]),
        ("in0.rgb > vec3f(0.3)", [1.0, 0.0, 0.0, 0.5]),
        // Written over lines, with a comment.
        ("in0.r // the red\n  * 2.0", [1.0, 1.0, 1.0, 0.5]),
    ] {
        let p = say(&mut rig, e).get(0, 0).unwrap();
        assert!(near(p, want), "{e}: {p:?}");
        assert!(warning(&rig).is_none(), "{e}: {:?}", warning(&rig));
    }
}

#[test]
fn an_expression_without_inputs_is_a_generator() {
    let Some(gpu) = gpu() else { return };
    let mut rig = Rig::new(gpu, None, &[math("/m", "vec3f(uv, aspect)", [8, 2])]);
    let px = settled(&mut rig);
    assert_eq!((px.width, px.height), (8, 2));
    assert!(near(px.get(0, 0).unwrap(), [1.0 / 16.0, 0.25, 4.0, 1.0]), "top left, opaque");
    let px = say(&mut rig, "vec3f(pixel, resolution.x)");
    assert_eq!(px.get(7, 1), Some([7.0, 1.0, 8.0, 1.0]));
    // rand goes by pixel and key, and stays the same.
    let px = say(&mut rig, "vec3f(rand(0u), rand(1u), rand3(0u).x)");
    let (p, q) = (px.get(0, 0).unwrap(), px.get(1, 0).unwrap());
    assert!(p[0] == p[2] && p[0] != p[1] && p[0] != q[0], "{p:?} {q:?}");
    assert!(px.data.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
    let id = rig.id("/m");
    assert!(!rig.cooker.status(id).unwrap().time_dependent);
    assert_eq!(rig.cooker.density(id, 0), Some(Density::SAME));

    // Without `time` nothing cooks anew while the clock runs; with it, every frame does.
    let before = rig.version("/m");
    for _ in 0..3 {
        rig.clock.advance(1);
        rig.cook("/m");
    }
    assert_eq!(rig.version("/m"), before);
    say(&mut rig, "vec3f(time, f32(frame), 0.0)");
    assert!(rig.cooker.status(id).unwrap().time_dependent);
    rig.clock.seek(120);
    rig.cook("/m");
    let p = rig.gpu.read(&rig.tex("/m").unwrap()).unwrap().get(0, 0).unwrap();
    assert!(near(p, [(120.0 / Rate::FPS_60.as_f64()) as f32, 120.0, 0.0, 1.0]), "{p:?}");

    // One that reads an input says what is missing.
    rig.edit(&[set("/m.expression", "in0 * 0.5".into())]);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cook("/m");
        let s = rig.cooker.status(id).unwrap();
        if let Some(e) = &s.error {
            assert!(e.contains("none is wired"), "{e}");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_input_is_read_at_another_place() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        math("/a", "vec3f(pixel, 1.0)", [4, 4]),
        create("/m", KIND, &[("expression", "in0(uv + vec2f(0.25, 0.0))".into())]),
        connect("/a", "/m", 0),
    ];
    let mut rig = Rig::new(gpu, None, &ops);
    let row = |px: &Pixels| (0..4).map(|x| px.get(x, 2).unwrap()[0].round()).collect::<Vec<_>>();
    assert_eq!(row(&settled(&mut rig)), [1.0, 2.0, 3.0, 3.0], "held at the edge");
    rig.edit(&[set("/m.extend", "repeat".into())]);
    assert_eq!(row(&settled(&mut rig)), [1.0, 2.0, 3.0, 0.0]);
    // Both ways to read in one expression.
    let px = say(&mut rig, "in0.r * 10.0 + in0 (uv.yx).r");
    assert_eq!(row(&px), [2.0, 12.0, 22.0, 32.0]);
}

#[test]
fn what_is_no_number_does_not_get_into_a_picture() {
    let Some(gpu) = gpu() else { return };
    let mut rig = Rig::new(gpu, None, &[math("/m", "0.0", [2, 1])]);
    for (format, most) in [("8", 1.0), ("16f", 65504.0), ("32f", 3.4e38)] {
        rig.edit(&[set("/m.format", format.into())]);
        // `a` is 0, and the compiler does not know it.
        for (e, want) in [
            ("1.0 / a", most),
            ("log(a) * -1.0", most),
            ("1e38 * (a + 10.0)", most),
            ("sqrt(a - 1.0)", 0.0),
            ("a / a", 0.0),
            ("pow(a - 2.0, 0.5)", 0.0),
        ] {
            let p = say(&mut rig, e).get(1, 0).unwrap();
            assert!((p[0] - want).abs() <= want * 0.01, "{format} {e}: {p:?}");
            assert_eq!(p[3], 1.0, "{format} {e}");
        }
    }
    let p = say(&mut rig, "vec4f(-1.0 / a, 0.0, 0.0, a / a)").get(0, 0).unwrap();
    assert!(p[0] < -3e38 && p[0].is_finite() && p[3] == 0.0, "{p:?}");
}

#[test]
fn exact_frames_wait_for_the_expression() {
    let Some(gpu) = gpu() else { return };
    let mut rig = Rig::new(gpu, None, &[math("/m", "0.25 + a * 0.123", [2, 2])]);
    rig.cooker.set_exact_frames(true);
    for (e, want) in [("", 0.25), ("0.5 + a * 0.321", 0.5)] {
        if !e.is_empty() {
            rig.edit(&[set("/m.expression", e.into())]);
        }
        // One cook has it, whatever the compiler takes.
        rig.cook("/m");
        let px = rig.gpu.read(&rig.tex("/m").expect("a picture at once")).unwrap();
        assert!(near(px.get(0, 0).unwrap(), [want, want, want, 1.0]), "{e}: {:?}", px.get(0, 0));
    }
}

#[test]
fn the_last_good_picture_stays_while_someone_types() {
    let Some(gpu) = gpu() else { return };
    let mut rig = Rig::new(gpu, None, &[math("/m", "0.25", [2, 2])]);
    settled(&mut rig);
    for (e, place, says) in [
        ("0.5 +", "character 6", "expected"),
        ("0.5 * foo", "character 7", "foo"),
        ("0.5 +\n  (vec2f(1.0) + vec3f(1.0))", "line 2, character 4", "vec2f) and"),
        ("in1(1.0, 2.0)", "character ", "in1"),
        ("1.0); } fn more() { loop { } } fn x() { let y = (1.0", "character 4", "closes no bracket"),
        ("a; discard", "character 2", "`;`"),
        ("main(v)", "", "recursive"),
        ("pn_resample(1)", "character 1", "cannot use `pn_resample`"),
        ("textureLoad(in0, vec2i(0), 0)", "character 1", "in0(place)"),
        ("array<f32, 60000>()[i32(uv.x)]", "character 1", "needs its values"),
        ("mat2x2f(1.0, 0.0, 0.0, 1.0)", "", "a matrix"),
        ("pn_time", "", "neither a number nor a vector"),
        ("", "", "empty"),
    ] {
        let px = say(&mut rig, e);
        assert_eq!(px.get(1, 1), Some([0.25, 0.25, 0.25, 1.0]), "{e}");
        let w = warning(&rig).unwrap_or_default();
        assert!(w.contains(place) && w.contains(says) && w.contains("last expression"), "{e}: {w}");
        assert!(!w.contains("pn_value`") && !w.contains("at1"), "{e}: {w}");
    }
    let hostile = ["!".repeat(4000), "(".repeat(2000), "a+".repeat(2000) + "a", "-".repeat(3000) + "a"];
    for e in hostile {
        say(&mut rig, &e);
    }
    say(&mut rig, "0.75");
    assert!(warning(&rig).is_none());
    // A new node with an error has nothing to show and fails.
    rig.edit(&[math("/new", "0.5 *", [2, 2])]);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cook("/new");
        if let Some(e) = &rig.cooker.status(rig.id("/new")).unwrap().error {
            assert!(e.contains("character 6"), "{e}");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}
