//! The geometry against a reference that knows only the corners: a point of the scene shows where
//! its line to the viewer crosses the screen. The fit against a search.

use super::*;

const SIZE: (u32, u32) = (640, 480);

/// Screens of different size, place and turn: upright, turned, leaning back, lying on its side.
fn screens() -> Vec<[V3; 4]> {
    let screen = |center: V3, size: [f64; 2], turn: V3| {
        let m = crate::geo::trs(center, turn, [1.0; 3]);
        [(-0.5, 0.5), (0.5, 0.5), (0.5, -0.5), (-0.5, -0.5)].map(|(x, z)| {
            let p = [x * size[0], 0.0, z * size[1]];
            std::array::from_fn(|k| m[k][0] * p[0] + m[k][1] * p[1] + m[k][2] * p[2] + m[k][3])
        })
    };
    vec![
        screen([0.0, 0.0, 1.5], [0.64, 0.48], [0.0; 3]),
        screen([1.1, 0.7, 0.9], [0.4, 0.3], [0.0, 0.0, -35.0]),
        screen([-1.4, -0.4, 0.5], [0.52, 0.39], [-25.0, 0.0, 30.0]),
        screen([0.6, 1.9, 2.3], [0.8, 0.6], [12.0, 90.0, 8.0]),
        screen([3.0, 2.0, 1.0], [0.64, 0.48], [0.0, 17.0, -40.0]),
    ]
}

const VIEWER: V3 = [0.2, -2.6, 1.65];

/// Where the line from `p` to the viewer crosses the plane of the corners, in picture sizes from
/// the top left.
fn reference(corners: [V3; 4], viewer: V3, p: V3) -> [f64; 2] {
    let [tl, tr, _, bl] = corners;
    let (e, f) = (sub(tr, tl), sub(bl, tl));
    let n = cross(e, f);
    let ray = sub(p, viewer);
    let q = along(viewer, ray, dot(sub(tl, viewer), n) / dot(ray, n));
    let d = sub(q, tl);
    [dot(d, e) / dot(e, e), dot(d, f) / dot(f, f)]
}

/// Where the rendered picture shows `p`, in picture sizes from the top left, and its depth.
fn shown(view: &Viewpoint, p: V3) -> ([f64; 2], f64) {
    let m = view.clip_from_world(SIZE, |w| panic!("{w}")).unwrap();
    let c: Vec<f64> = m.iter().map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]).collect();
    ([0.5 + 0.5 * c[0] / c[3], 0.5 - 0.5 * c[1] / c[3]], c[2] / c[3])
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
}

#[test]
fn points_land_where_their_line_to_the_viewer_crosses_the_screen() {
    for (i, corners) in screens().into_iter().enumerate() {
        // The one on its side has a picture as wide as it is high turned: 4:3 as the others.
        let screen = Screen::fit(corners).unwrap();
        assert!(screen.error(corners) < 1e-12, "{i}: {screen:?}");
        let view = screen.viewpoint(VIEWER, 0.05, 100.0).unwrap();
        // The corners of the screen are the corners of the picture.
        for (c, want) in corners.iter().zip([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]) {
            let (got, _) = shown(&view, *c);
            assert!(near(got, want), "{i}: {got:?}, not {want:?}");
        }
        // Points before, on and far behind the screen, inside and outside the picture.
        for k in 0..60 {
            let t = f64::from(k);
            let side = along(corners[0], sub(corners[2], corners[0]), (t * 0.37).sin());
            let side = along(side, sub(corners[1], corners[3]), (t * 0.61).cos());
            let p = along(VIEWER, sub(side, VIEWER), 0.3 + 0.2 * t);
            let (got, depth) = shown(&view, p);
            let want = reference(corners, VIEWER, p);
            assert!(near(got, want), "{i}, {k}: {got:?}, not {want:?}");
            assert!((0.0..1.0).contains(&depth), "{i}, {k}: depth {depth}");
        }
    }
}

#[test]
fn a_straight_line_goes_on_from_screen_to_screen() {
    // Seen from the viewer a straight line lies in one plane, so the light of every screen that
    // shows a part of it must come from that plane, too.
    let (a, b) = ([-3.0, 4.0, 0.3], [4.0, 2.5, 2.4]);
    let plane = cross(sub(a, VIEWER), sub(b, VIEWER));
    for corners in screens() {
        let screen = Screen::fit(corners).unwrap();
        let view = screen.viewpoint(VIEWER, 0.05, 100.0).unwrap();
        for k in 0..=20 {
            let p = along(a, sub(b, a), f64::from(k) / 20.0);
            let ([u, v], _) = shown(&view, p);
            // The pixel's place in the room.
            let [tl, tr, _, bl] = corners;
            let light = along(along(tl, sub(tr, tl), u), sub(bl, tl), v);
            let ray = sub(light, VIEWER);
            assert!(dot(ray, plane).abs() / (length(ray) * length(plane)) < 1e-9);
            // And in the direction of the point itself.
            let off = cross(ray, sub(p, VIEWER));
            assert!(length(off) / (length(ray) * length(sub(p, VIEWER))) < 1e-9);
        }
    }
}

#[test]
fn a_viewer_right_in_front_sees_as_a_plain_camera() {
    let screen = Screen::fit(screens()[0]).unwrap();
    let eye = [0.0, -2.0, 1.5];
    let ours = screen.viewpoint(eye, 0.05, 100.0).unwrap();
    let fov = ours.fov().unwrap();
    assert!((fov - 2.0 * (0.24f64 / 2.0).atan().to_degrees()).abs() < 1e-9, "{fov}");
    let camera = Viewpoint {
        pose: Pose::look_at(eye, [0.0, 0.0, 1.5], crate::geo::UP_AXIS).unwrap(),
        lens: Lens::Fov { degrees: fov, shift: [0.0; 2] },
        ..ours
    };
    let m = |v: &Viewpoint| v.clip_from_world(SIZE, |_| {}).unwrap();
    for (a, b) in m(&ours).iter().flatten().zip(m(&camera).iter().flatten()) {
        assert!((a - b).abs() < 1e-9, "{a} {b}");
    }
}

#[test]
fn bad_measurements_give_the_nearest_rectangle() {
    // Every corner a few centimetres off, each in its own direction.
    for (i, mut corners) in screens().into_iter().enumerate() {
        let truth = Screen::fit(corners).unwrap();
        for (k, c) in corners.iter_mut().enumerate() {
            for (j, v) in c.iter_mut().enumerate() {
                *v += 0.03 * ((i * 12 + k * 3 + j) as f64 * 2.3).sin();
            }
        }
        let fitted = Screen::fit(corners).unwrap();
        // Still a rectangle.
        assert!(dot(fitted.right, fitted.up).abs() < 1e-12);
        assert!((length(fitted.right) - 1.0).abs() < 1e-12 && (length(fitted.up) - 1.0).abs() < 1e-12);
        assert!(length(sub(fitted.center, truth.center)) < 0.06);
        // No rectangle beside it is nearer.
        let sum = |s: &Screen| -> f64 {
            s.corners().iter().zip(corners).map(|(a, b)| dot(sub(*a, b), sub(*a, b))).sum()
        };
        let best = sum(&fitted);
        for axis in [fitted.right, fitted.up, fitted.front()] {
            for d in [-1e-3, 1e-3] {
                // `axis` turned into the other two, by a small angle.
                let turn = |v: V3| along(v, cross(axis, v), d).map(|c| c / (1.0 + d * d).sqrt());
                let turned = |v: V3| if dot(v, axis).abs() > 0.5 { v } else { turn(v) };
                let other = Screen { right: turned(fitted.right), up: turned(fitted.up), ..fitted };
                assert!(sum(&other) > best, "{i}: a turn is nearer");
                let other = Screen { center: along(fitted.center, axis, d), ..fitted };
                assert!(sum(&other) > best, "{i}: a move is nearer");
            }
        }
        for d in [-1e-3, 1e-3] {
            assert!(sum(&Screen { width: fitted.width + d, ..fitted }) > best);
            assert!(sum(&Screen { height: fitted.height + d, ..fitted }) > best);
        }
    }
}

#[test]
fn corners_without_an_area_are_no_screen() {
    let [tl, tr, br, bl] = screens()[1];
    for bad in [
        [tl; 4],
        [tl, tl, bl, bl],
        [tl, tr, tr, tl],
        // On a line.
        [[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0]],
        // Neighbours swapped.
        [tl, tr, bl, br],
        [tl, br, tr, bl],
        [[f64::NAN; 3], tr, br, bl],
        [[f64::INFINITY; 3], tr, br, bl],
        [[1e300; 3], tr, br, bl],
    ] {
        assert_eq!(Screen::fit(bad), None, "{bad:?}");
    }
    // Left and right swapped: the picture faces away from the viewer.
    let back = Screen::fit([tr, tl, bl, br]).unwrap();
    assert!(back.distance(VIEWER) < 0.0);
    assert_eq!(back.viewpoint(VIEWER, 0.05, 100.0), None);
    let screen = Screen::fit([tl, tr, br, bl]).unwrap();
    assert_eq!(screen.viewpoint(screen.center, 0.05, 100.0), None);
    assert_eq!(screen.viewpoint([f64::NAN; 3], 0.05, 100.0), None);
}

/// Evenly spread numbers in -1..1, the same in every run.
fn noise() -> impl FnMut() -> f64 {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

/// `corners` with every coordinate up to `off` metres wrong.
fn measured(corners: [V3; 4], off: f64, noise: &mut impl FnMut() -> f64) -> [V3; 4] {
    corners.map(|c| c.map(|v| v + off * noise()))
}

/// An upright screen of this size.
fn upright(w: f64, h: f64) -> [V3; 4] {
    [[-0.5 * w, 0.0, h], [0.5 * w, 0.0, h], [0.5 * w, 0.0, 0.0], [-0.5 * w, 0.0, 0.0]]
}

#[test]
fn a_tapes_error_passes_on_a_small_set_and_a_mistake_does_not() {
    let mut noise = noise();
    // A 14 inch set, and the picture it gets.
    let size = (640, 480);
    let warns = |corners: [V3; 4]| {
        let screen = Screen::fit(corners).unwrap();
        let warned = std::cell::Cell::new(false);
        let view = screen.viewpoint([0.0, -2.0, 0.3], 0.05, 100.0).unwrap();
        view.clip_from_world(size, |_| warned.set(true)).unwrap();
        (screen.error(corners) > screen.tolerance(), warned.get())
    };
    for _ in 0..2000 {
        assert_eq!(warns(measured(upright(0.285, 0.214), 0.005, &mut noise)), (false, false));
    }
    // One corner 5 cm wrong, and a 16:9 screen with a 4:3 picture.
    let mut one = upright(0.285, 0.214);
    one[0][1] += 0.05;
    assert!(warns(one).0);
    assert!(warns(upright(0.31, 0.174)).1);
    // On a large screen 1 % of the diagonal counts.
    assert!((Screen::fit(upright(1.6, 1.2)).unwrap().tolerance() - 0.02).abs() < 1e-12);
}

#[test]
fn swapped_neighbours_are_recognised_in_measured_numbers() {
    let mut noise = noise();
    for (w, h) in [(0.64, 0.48), (0.285, 0.214), (1.6, 0.9), (0.9, 1.6), (1.1, 0.31)] {
        for _ in 0..200 {
            let corners = measured(upright(w, h), 0.005, &mut noise);
            assert!(!Screen::fit(corners).unwrap().is_far_from(corners), "{w} x {h}");
            for i in 0..4 {
                let mut swapped = corners;
                swapped.swap(i, (i + 1) % 4);
                assert!(
                    Screen::fit(swapped).is_none_or(|s| s.is_far_from(swapped)),
                    "{w} x {h}, {i}: {swapped:?}"
                );
            }
        }
    }
}
