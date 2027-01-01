//! `tex.text` on WARP, each in a graph: the outline against the distance to the letters, hollow
//! letters, and text wrapped or fitted to a box.

use penumbra_core::Value;
use penumbra_gpu::{Gpu, Pixels};

use super::{Rig, create, gpu, set};

fn f(v: f64) -> Value {
    Value::Float(v)
}

fn params<'a>([w, h]: [i64; 2], more: &[(&'a str, Value)]) -> Vec<(&'a str, Value)> {
    let mut p = vec![("width", Value::Int(w)), ("height", Value::Int(h)), ("format", "32f".into())];
    p.extend(more.iter().cloned());
    p
}

fn text(gpu: &Gpu, size: [i64; 2], more: &[(&str, Value)]) -> Pixels {
    let mut rig = Rig::new(gpu.clone(), None, &[create("/t", "tex.text", &params(size, more))]);
    let px = rig.pixels("/t");
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
    px
}

/// The columns and rows with ink, as left, top, right, bottom.
fn ink(px: &Pixels) -> [u32; 4] {
    let mut b = [u32::MAX, u32::MAX, 0, 0];
    for y in 0..px.height {
        for x in 0..px.width {
            if px.get(x, y).unwrap()[3] > 0.5 {
                b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
            }
        }
    }
    b
}

#[test]
fn the_outline_reaches_as_far_from_the_letters_everywhere() {
    let Some(gpu) = gpu() else { return };
    let size = [300, 130];
    // Serifs, holes and letters pushed into each other.
    let word = [
        ("text", Value::from("R8oak&")),
        ("font", "Noto Serif".into()),
        ("size", f(80.0)),
        ("spacing", f(-0.12)),
    ];
    let bare = text(&gpu, size, &word);
    // The pixels a letter covers by more than `least`.
    let covered = |least: f32| -> Vec<(f32, f32)> {
        (0..bare.height)
            .flat_map(|y| (0..bare.width).map(move |x| (x, y)))
            .filter(|&(x, y)| bare.get(x, y).unwrap()[3] > least)
            .map(|(x, y)| (x as f32, y as f32))
            .collect()
    };
    let (touched, solid) = (covered(0.0), covered(0.5));
    assert!(solid.len() > 2000);
    let distance = |to: &[(f32, f32)], x: u32, y: u32| {
        let square = |(ex, ey): &(f32, f32)| (ex - x as f32).powi(2) + (ey - y as f32).powi(2);
        to.iter().map(square).fold(f32::INFINITY, f32::min).sqrt()
    };
    // Red letters in a green outline of 2, 8 and 24 pixels.
    for wide in [2.0f32, 8.0, 24.0] {
        let mut p = word.to_vec();
        p.extend([
            ("outline", f(f64::from(wide) / 80.0)),
            ("outline_color", Value::Vec4([0.0, 1.0, 0.0, 1.0])),
            ("color", Value::Vec4([1.0, 0.0, 0.0, 1.0])),
        ]);
        let px = text(&gpu, size, &p);
        for y in 0..px.height {
            for x in 0..px.width {
                let got = px.get(x, y).unwrap();
                let letter = bare.get(x, y).unwrap()[3];
                assert!((got[0] - letter).abs() < 0.01, "{wide} at {x}, {y}: the letters stay");
                let (near, far) = (distance(&solid, x, y), distance(&touched, x, y));
                if near < wide - 1.0 {
                    assert!(got[3] > 0.95, "{wide} at {x}, {y}, {near} from a letter: {got:?}");
                } else if far > wide + 1.5 {
                    assert!(got[3] < 0.05, "{wide} at {x}, {y}, {far} from a letter: {got:?}");
                }
            }
        }
        // Hollow: the same outline, and nothing where the letters are.
        p.pop();
        p.push(("color", Value::Vec4([1.0, 0.0, 0.0, 0.0])));
        let hollow = text(&gpu, size, &p);
        for (h, full) in hollow.data.iter().zip(&px.data) {
            assert!((h[1] - full[1]).abs() < 1e-6 && h[0] == 0.0 && (h[3] - full[1]).abs() < 1e-6);
        }
    }
}

#[test]
fn a_wide_outline_is_solid_around_dots_and_in_bowls() {
    let Some(gpu) = gpu() else { return };
    let size = [330, 130];
    for font in ["Inter", "Noto Serif", "JetBrains Mono"] {
        let word = [("text", Value::from("i. \u{f6}o :-")), ("font", font.into()), ("size", f(50.0))];
        let bare = text(&gpu, size, &word);
        let solid: Vec<(f32, f32)> = (0..bare.height)
            .flat_map(|y| (0..bare.width).map(move |x| (x, y)))
            .filter(|&(x, y)| bare.get(x, y).unwrap()[3] > 0.5)
            .map(|(x, y)| (x as f32, y as f32))
            .collect();
        for outline in [0.05, 0.1, 0.2, 0.5, 1.0] {
            let mut p = word.to_vec();
            p.extend([("outline", f(outline)), ("outline_color", Value::Vec4([0.0, 1.0, 0.0, 1.0]))]);
            let px = text(&gpu, size, &p);
            let wide = outline as f32 * 50.0;
            for y in 0..px.height {
                for x in 0..px.width {
                    let square = |(ex, ey): &(f32, f32)| (ex - x as f32).powi(2) + (ey - y as f32).powi(2);
                    let near = solid.iter().map(square).fold(f32::INFINITY, f32::min).sqrt();
                    let got = px.get(x, y).unwrap()[3];
                    if near < wide - 1.0 {
                        assert!(got > 0.95, "{font} {outline} at {x}, {y}, {near} from a letter: {got}");
                    } else if near > wide + 2.0 {
                        assert!(got < 0.05, "{font} {outline} at {x}, {y}, {near} from a letter: {got}");
                    }
                }
            }
        }
    }
}

#[test]
fn exact_frames_wait_for_the_text() {
    let Some(gpu) = gpu() else { return };
    let ops = [create("/t", "tex.text", &params([200, 100], &[("text", "one".into())]))];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    rig.cooker.set_exact_frames(true);
    let shown = |rig: &mut Rig| {
        rig.cook("/t");
        ink(&gpu.read(&rig.tex("/t").expect("a picture at once")).unwrap())
    };
    let one = shown(&mut rig);
    rig.edit(&[set("/t.text", "one two".into())]);
    let two = shown(&mut rig);
    assert!(two[2] - two[0] > one[2] - one[0] + 20, "{one:?} {two:?}");
    // One started before is waited out, and the one this frame asks for comes at once.
    rig.cooker.set_exact_frames(false);
    rig.edit(&[set("/t.text", "three more words".into())]);
    rig.cook("/t");
    rig.cooker.set_exact_frames(true);
    rig.edit(&[set("/t.text", "one".into())]);
    assert_eq!(shown(&mut rig), one);
}

#[test]
fn without_an_outline_its_colour_changes_nothing() {
    let Some(gpu) = gpu() else { return };
    let p = [("text", Value::from("Ag")), ("size", f(60.0)), ("color", Value::Vec4([3.0, -1.0, 0.5, 0.7]))];
    let plain = text(&gpu, [128, 96], &p);
    let mut q = p.to_vec();
    q.push(("outline_color", Value::Vec4([5.0, 5.0, 5.0, 1.0])));
    assert!(plain.data == text(&gpu, [128, 96], &q).data);
    // A light above 1 and half an alpha reach the picture.
    let inside = plain.data.iter().find(|p| (p[3] - 0.7).abs() < 1e-3).unwrap();
    assert!((inside[0] - 2.1).abs() < 0.01 && (inside[1] + 0.7).abs() < 0.01, "{inside:?}");
}

#[test]
fn text_wraps_and_fits_its_box() {
    let Some(gpu) = gpu() else { return };
    let words = ("text", Value::from("one two three four five six seven eight"));
    let fit = |v: &str| ("fit", Value::from(v));
    let size = [400, 200];
    let area = |px: &Pixels| {
        let [l, t, r, b] = ink(px);
        (r - l, b - t)
    };
    let half = ("box", Value::Vec2([0.5, 0.8]));
    let wrapped = text(&gpu, size, &[words.clone(), ("size", f(30.0)), fit("wrap"), half.clone()]);
    let (w, h) = area(&wrapped);
    assert!((120..=202).contains(&w) && h > 90, "{w} x {h}");
    let small = text(&gpu, size, &[words.clone(), fit("size"), half.clone()]);
    let (w, h) = area(&small);
    assert!((190..=202).contains(&w) && h < 30, "{w} x {h}");
    let both = text(&gpu, size, &[words.clone(), fit("wrap_size"), half.clone()]);
    let (w, h) = area(&both);
    assert!((150..=202).contains(&w) && (110..=162).contains(&h), "{w} x {h}");
    // Flush left, the box starts at the position.
    let left = [words, fit("wrap"), half, ("size", f(30.0)), ("align", "left".into())];
    let mut left = left.to_vec();
    left.push(("position", Value::Vec2([0.1, 0.5])));
    let [l, _, r, _] = ink(&text(&gpu, size, &left));
    assert!((40..46).contains(&l) && r <= 242, "{l} to {r}");
}

#[test]
fn a_text_that_cannot_fit_says_so_and_other_params_leave_the_raster_alone() {
    let Some(gpu) = gpu() else { return };
    let endless = [("text", Value::from("x".repeat(3000).as_str())), ("fit", "wrap_size".into())];
    let ops = [create("/t", "tex.text", &params([200, 100], &endless))];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    rig.pixels("/t");
    let warning = |rig: &Rig| rig.cooker.status(rig.id("/t")).unwrap().warning.clone();
    assert!(warning(&rig).is_some_and(|w| w.contains("does not fit")), "{:?}", warning(&rig));
    for hostile in ["", "\n\n\n", "\u{633}\u{644}\u{627}\u{645} \u{1f600} \u{5e9}\u{5dc}"] {
        for fit in ["off", "wrap", "size", "wrap_size"] {
            let p = [
                ("text", hostile.into()),
                ("fit", fit.into()),
                ("box", Value::Vec2([0.0, 0.0])),
                ("spacing", f(-1.0)),
                ("line_spacing", f(0.0)),
                ("outline", f(1.0)),
            ];
            text(&gpu, [1, 1], &p);
        }
    }
    // The size that the box replaces starts no raster of its own, and draws nothing larger.
    let ops = [create("/t", "tex.text", &params([200, 100], &[("fit", "size".into())]))];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    let before = rig.pixels("/t");
    rig.edit(&[set("/t.size", f(500.0))]);
    rig.cook("/t");
    let tex = rig.tex("/t").unwrap();
    let after = rig.gpu.read(&tex).unwrap();
    // The software GPU may round its first draw differently from later ones.
    let same = after.data.iter().zip(&before.data).all(|(a, b)| (a[3] - b[3]).abs() < 1e-3);
    assert!(same, "{:?} became {:?}", ink(&before), ink(&after));
}
