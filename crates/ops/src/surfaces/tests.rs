use std::collections::BTreeSet;

use super::*;

const HD: (u32, u32) = (1920, 1080);
const SCENE: &str = "\
# the walls
wall_left quad in0 0.09,0.3 0.5,0.15 0.5,0.93 0.09,0.83 soft 0.012
wall_right quad in0 0.5,0.15 0.9,0.27 0.9,0.85 0.5,0.93 part 0.3,0 0.7,1 soft 0.012

win_1 quad in1 0.1308,0.396~-0.0135,-0.0532~0.011,-0.0624 0.2178,0.3748 0.2178,0.545 0.1308,0.555  # the small one
oculus path in2 0.7,0.3~0.01,-0.02~0.02,-0.01 0.78,0.4 0.72,0.5 0.65,0.4 soft 0.02 off
sign quad in3 0.12,0.618~0,0.03~0,0.03 0.43,0.618 0.43,0.76~0,0.03~0,0.03 0.12,0.76
";

fn close(a: [f64; 2], b: [f64; 2], by: f64) -> bool {
    (a[0] - b[0]).abs() < by && (a[1] - b[1]).abs() < by
}

/// The lines of `b` that are not in `a`.
fn changed<'a>(a: &str, b: &'a str) -> Vec<&'a str> {
    let old: BTreeSet<&str> = a.lines().collect();
    b.lines().filter(|l| !old.contains(l)).collect()
}

fn circle(n: usize) -> Surface {
    // A circle of four bent edges.
    let (c, r, k) = ([0.5, 0.5], 0.2, 0.5523);
    let at = |x: f64, y: f64| [c[0] + r * x, c[1] + r * y];
    let mut s = Surface::path("o", 0, &[at(0., -1.), at(1., 0.), at(0., 1.), at(-1., 0.)]);
    for (i, (a, b)) in
        [((k, -1.), (1., -k)), ((1., k), (k, 1.)), ((-k, 1.), (-1., k)), ((-1., -k), (-k, -1.))]
            .into_iter()
            .enumerate()
            .take(n)
    {
        s.set_handle(i, 0, at(a.0, a.1));
        s.set_handle(i, 1, at(b.0, b.1));
    }
    s
}

#[test]
fn the_text_round_trips() {
    let list = parse(SCENE).unwrap();
    assert_eq!(list.len(), 5);
    assert_eq!(parse(&to_text(&list)).unwrap(), list);
    assert_eq!(to_text(&parse(&to_text(&list)).unwrap()), to_text(&list));
    assert_eq!(list[1].part, [0.3, 0.0, 0.7, 1.0]);
    assert_eq!(list[2].points[0].bend, Some([[-0.0135, -0.0532], [0.011, -0.0624]]));
    assert!(list[3].off && list[3].soft == 0.02);
    assert_eq!(line(&list[4]), SCENE.lines().last().unwrap());
    assert!(parse("").unwrap().is_empty() && parse("\n # nothing\n").unwrap().is_empty());
    // A surface may be called like a word of the format.
    assert!(!parse("off path in0 0,0 1,0 1,1").unwrap()[0].off);
}

#[test]
fn each_way_a_picture_lies_has_one_spelling() {
    let read = |words: &str| parse(&format!("a quad in0 0,0 1,0 1,1 0,1 {words}")).unwrap().remove(0);
    let mut spellings = BTreeSet::new();
    for way in turn::all() {
        let mut s = read("part 0.25,0 0.5,1 soft 0.1 off");
        s.turn = way;
        let text = line(&s);
        assert_eq!(parse(&text).unwrap(), [s]);
        assert_eq!(line(&parse(&text).unwrap()[0]), text);
        spellings.insert(text);
    }
    assert_eq!(spellings.len(), 8);
    assert!(spellings.contains("a quad in0 0,0 1,0 1,1 0,1 part 0.25,0 0.5,1 mirror turn 90 soft 0.1 off"));
    // Typed in another order they apply in that order.
    for (typed, means) in [
        ("turn 90 mirror", "mirror turn 270"),
        ("turn 180 mirror", "mirror turn 180"),
        ("turn 90 soft 0 turn 180", "turn 270"),
        ("mirror mirror", ""),
        ("turn 0", ""),
    ] {
        assert_eq!(read(typed).turn, read(means).turn, "{typed}");
    }
}

#[test]
fn turning_follows_what_one_sees() {
    let corners = [[0.2, 0.1], [0.8, 0.2], [0.7, 0.9], [0.1, 0.8]];
    let quad = |order: [usize; 4]| {
        let mut s = Surface::path("a", 0, &order.map(|i| corners[i]));
        s.kind = Kind::Quad;
        s
    };
    // Where the point `p` of the picture is seen.
    let seen = |s: &Surface, p: [f64; 2]| Placement::new(s, HD).unwrap().at(s.turn.place(p)).unwrap();
    let ends = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    // The corners typed in every order round the face, one way and the other.
    for order in [
        [0, 1, 2, 3],
        [1, 2, 3, 0],
        [2, 3, 0, 1],
        [3, 0, 1, 2],
        [1, 0, 3, 2],
        [0, 3, 2, 1],
        [3, 2, 1, 0],
        [2, 1, 0, 3],
    ] {
        for way in turn::all() {
            let mut s = quad(order);
            s.turn = way;
            // Where a corner of the picture is seen, then where it goes: clockwise one on.
            for (by, to) in [
                (Turn::CLOCKWISE, [1, 2, 3, 0]),
                (Turn::MIRROR_LEFT_RIGHT, [1, 0, 3, 2]),
                (Turn::MIRROR_TOP_BOTTOM, [3, 2, 1, 0]),
            ] {
                let mut after = s.clone();
                after.turn_picture(by, HD);
                for p in ends {
                    let from = corners.iter().position(|c| close(*c, seen(&s, p), 1e-9)).unwrap();
                    assert!(close(seen(&after, p), corners[to[from]], 1e-9), "{order:?} {way:?} {by:?}");
                }
            }
        }
    }
}

#[test]
fn visible_inputs_are_those_parse_reads() {
    let text =
        format!("{SCENE}off path in63 0,0 1,0 1,1 soft 0.1 # off\nb path in7 0,0 1,0 1,1 part 0,0 1,1 off\n");
    let all = parse(&text).unwrap();
    let full: Vec<_> = all.iter().filter(|s| !s.off).map(|s| s.input).collect();
    assert_eq!(visible_inputs(&text).collect::<Vec<_>>(), full);
    assert_eq!(full, [0, 0, 1, 3, 63]);
}

#[test]
fn a_broken_line_is_named() {
    let good = "a quad in0 0,0 1,0 1,1 0,1\n";
    for (bad, says) in [
        ("a quad in0 0,0 1,0 1,1 0,1", "taken"),
        ("1a quad in0 0,0 1,0 1,1 0,1", "invalid name"),
        ("b box in0 0,0 1,0 1,1 0,1", "`quad` or `path`"),
        ("b", "`quad` or `path`"),
        ("b quad 0,0 1,0 1,1 0,1", "in0 to in63"),
        ("b quad in64 0,0 1,0 1,1 0,1", "in0 to in63"),
        ("b quad in+1 0,0 1,0 1,1 0,1", "in0 to in63"),
        ("b quad in0 0,0 1,0 1,1", "4 corners"),
        ("b path in0 0,0 1,0", "3 points"),
        ("b path in0 0,0 1,0 nan,1", "not a point"),
        ("b path in0 0,0 1,0 1,inf", "not a point"),
        ("b path in0 0,0 1,0 1,1e999", "not a point"),
        ("b path in0 0,0~1,1 1,0 1,1", "not a point"),
        ("b path in0 0,0~1,1~2,2~3,3 1,0 1,1", "not a point"),
        ("b path in0 0,0 1,0 1,1 part 0,0", "`part`"),
        ("b path in0 0,0 1,0 1,1 part 0,0 0,1", "above 0"),
        ("b path in0 0,0 1,0 1,1 soft", "`soft`"),
        ("b path in0 0,0 1,0 1,1 soft nan", "`soft`"),
        ("b path in0 0,0 1,0 1,1 turn", "`turn` takes 90"),
        ("b path in0 0,0 1,0 1,1 turn 45", "`turn` takes 90"),
        ("b path in0 0,0 1,0 1,1 turn -90", "`turn` takes 90"),
        ("b path in0 0,0 1,0 1,1 group walls", "`group` is not one of"),
        ("b path in0 0,0 1,0 1,1 off 1,1", "not one of"),
    ] {
        let e = parse(&format!("{good}# c\n{bad}\n")).unwrap_err();
        assert!(e.starts_with("surfaces, line 3: ") && e.contains(says), "{bad}: {e}");
    }
}

#[test]
fn hostile_numbers_and_amounts_stay_in_bounds() {
    let s = parse("a quad in0 -1e300,0 1e300,0~9,9~-9,0 1,1 0,1 part -3,0.5 9,9 soft 77").unwrap().remove(0);
    assert_eq!(s.points[0].at, [-MAX_COORD, 0.0]);
    assert_eq!(s.points[1].bend, Some([[MAX_COORD, MAX_COORD], [-MAX_COORD, 0.0]]));
    assert_eq!((s.part, s.soft), ([0.0, 0.5, 1.0, 0.5], 1.0));
    let path = |n: usize| {
        let points: Vec<String> = (0..n)
            .map(|i| format!("{:.4},{:.4}~0.1,0.1~0,0.1", (i as f64).cos(), (i as f64).sin()))
            .collect();
        format!("path in0 {}\n", points.join(" "))
    };
    assert!(parse(&format!("p {}", path(MAX_POINTS + 1))).unwrap_err().contains("more than 1024 points"));
    let many: String = (0..9).map(|i| format!("p{i} {}", path(1000))).collect();
    assert!(parse(&many).unwrap_err().contains("line 9: more than 8192 points in all"));
    let many: String = (0..=MAX_SURFACES).map(|i| format!("p{i} {}", path(3))).collect();
    assert!(parse(&many).unwrap_err().contains("more than 200 surfaces"));
    // The largest path there may be: bounded work and finite numbers.
    let big = parse(&format!("p {}", path(MAX_POINTS))).unwrap().remove(0);
    let m = mesh(&big, (16384, 16384), 50.0).unwrap();
    assert!(m.outline.len() <= 4096 + MAX_POINTS && m.vertices.len() <= 33 * 33);
    assert!(m.vertices.iter().all(|v| v.pos.iter().chain(&v.uv).all(|f| f.is_finite())));
}

#[test]
fn a_part_at_the_border_is_read_and_stays_in_the_input() {
    for (part, want) in [
        ("1,0 1,1", [0.9999, 0.0, 0.0001, 1.0]),
        ("0,1 1,1", [0.0, 0.9999, 1.0, 0.0001]),
        ("0.9999,0 1,1", [0.9999, 0.0, 0.0001, 1.0]),
        ("0.99995,0.99985 0.5,0.5", [0.9999, 0.99985, 0.0001, 0.00015]),
        ("5,5 1,1", [0.9999, 0.9999, 0.0001, 0.0001]),
        ("-1,0.5 1e300,1e-300", [0.0, 0.5, 1.0, 0.0001]),
    ] {
        let s = parse(&format!("a quad in0 0,0 1,0 1,1 0,1 part {part}")).unwrap().remove(0);
        assert!(s.part.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-9), "{part}: {:?}", s.part);
        let again = parse(&line(&s)).unwrap().remove(0);
        assert_eq!(line(&again), line(&s), "{part}");
    }
    // Every start near the border, and what an edit may write.
    for i in 0..=3000 {
        let at = 0.9985 + f64::from(i) * 1e-6;
        let text = edit("a quad in0 0,0 1,0 1,1 0,1", 0, |s| s.part = [at, at, 1.0, 1.0]).unwrap();
        let [x, y, w, h] = parse(&text).unwrap()[0].part;
        assert!(w >= MIN_PART && h >= MIN_PART && x + w < 1.0 + 1e-5 && y + h < 1.0 + 1e-5, "{text}");
    }
}

#[test]
fn shapes_without_an_area_are_refused_not_drawn() {
    let m = |t: &str| mesh(&parse(t).unwrap()[0], HD, 0.0);
    assert_eq!(m("a quad in0 0.5,0.5 0.5,0.5 0.5,0.5 0.5,0.5").unwrap_err(), Problem::Crossed);
    assert_eq!(m("a quad in0 0,0 1,1 0.5,0.5 0.2,0.2").unwrap_err(), Problem::Crossed);
    assert_eq!(m("a quad in0 0,0 1,0 0,1 1,1").unwrap_err(), Problem::Crossed, "a bow tie");
    assert_eq!(m("a quad in0 0,0 1,0 0.3,0.3 0,1").unwrap_err(), Problem::Crossed, "concave");
    assert_eq!(m("a path in0 0.5,0.5 0.5,0.5 0.5,0.5").unwrap_err(), Problem::Flat);
    assert!(m("a quad in0 1,0 0,0 0,1 1,1").is_ok(), "mirrored");
    assert!(m("a path in0 3,3 3.5,3 3.5,3.5").unwrap().vertices.is_empty(), "outside the picture");
    assert!(parse("a quad in0 0,0 1,0 0,1 1,1").unwrap()[0].is_crossed());
    assert!(!parse("a path in0 0,0 1,0 0,1 1,1").unwrap()[0].is_crossed());
    // The wildest bends fold but give finite triangles.
    let wild = "a quad in0 0,0~4,4~-4,-4 1,0~-4,4~4,-4 1,1~4,-4~-4,4 0,1~4,4~-4,-4";
    let wild = m(wild).unwrap();
    assert!(wild.vertices.iter().all(|v| v.pos.iter().all(|f| f.is_finite())));
}

#[test]
fn a_straight_quad_is_a_homography_and_bent_edges_lie_on_their_curves() {
    let straight = parse("a quad in0 0.2,0.1 0.9,0.3 0.8,0.9 0.1,0.7").unwrap().remove(0);
    let corners = [[0.2, 0.1], [0.9, 0.3], [0.8, 0.9], [0.1, 0.7]];
    let h = penumbra_calib::Homography::square_to_quad(corners).unwrap();
    let p = Placement::new(&straight, HD).unwrap();
    for uv in [[0.0, 0.0], [0.3, 0.8], [1.0, 1.0], [0.5, 0.5]] {
        assert!(close(p.at(uv).unwrap(), h.apply(uv).unwrap(), 1e-9));
    }
    let mut bent = straight;
    for k in 0..4 {
        bent.set_handle(k, 0, [0.5, 0.4]);
        bent.set_handle(k, 1, [0.6, 0.6]);
    }
    let p = Placement::new(&bent, HD).unwrap();
    for i in 0..=20 {
        let t = f64::from(i) / 20.0;
        for (k, uv) in [(0, [t, 0.0]), (1, [1.0, t]), (2, [t, 1.0]), (3, [0.0, t])] {
            let d = bent.nearest_edge(p.at(uv).unwrap(), (1000, 1000)).unwrap();
            // In thousandths of the picture, against the line of straight pieces.
            assert!(d.distance < 0.3, "edge {k} at {t}: {d:?}");
        }
    }
    for (uv, c) in [([0.0, 0.0], 0), ([1.0, 0.0], 1), ([1.0, 1.0], 2), ([0.0, 1.0], 3)] {
        assert!(close(p.at(uv).unwrap(), corners[c], 1e-9));
    }
}

#[test]
fn inner_triangles_keep_their_distance_from_the_outline() {
    let mut quad = parse("a quad in0 0.2,0.1 0.9,0.3 0.8,0.9 0.1,0.7").unwrap().remove(0);
    quad.bend_through(0, [0.5, 0.3]);
    quad.bend_through(1, [0.95, 0.6]);
    for s in [quad, circle(4)] {
        let band = 20.0;
        let m = mesh(&s, HD, band).unwrap();
        assert!(m.core.len() > 30, "{}", m.core.len());
        let px = |i: &u32| {
            let [x, y, _, w] = m.vertices[*i as usize].pos;
            [f64::from(x / w + 1.0) * 960.0, f64::from(1.0 - y / w) * 540.0]
        };
        let outline: Vec<[f64; 2]> = m.outline.iter().map(|p| p.map(f64::from)).collect();
        for t in m.core.as_chunks::<3>().0 {
            let [a, b, c] = [px(&t[0]), px(&t[1]), px(&t[2])];
            for p in [a, b, c, lerp(a, b, 0.5), lerp(b, c, 0.5), lerp(a, c, 0.5)] {
                let d = outline
                    .iter()
                    .zip(outline.iter().cycle().skip(1))
                    .map(|(a, b)| to_segment(p, *a, *b).0)
                    .fold(f64::INFINITY, f64::min);
                assert!(inside(&outline, p) && d > band, "{p:?}: {d}");
            }
        }
    }
}

#[test]
fn inserting_a_point_keeps_the_curve_and_deleting_it_gives_the_old_one_back() {
    for s in [circle(4), circle(2)] {
        for (k, t) in [(0, 0.3), (1, 0.5), (3, 0.8)] {
            let mut more = s.clone();
            assert_eq!(more.insert_point(k, t), Some(k + 1));
            // Through the text, as an edit would.
            let more = parse(&line(&more)).unwrap().remove(0);
            let before = s.edge_point(k, t).unwrap();
            assert!(close(more.points[k + 1].at, before, 1e-5));
            for i in 0..=10 {
                let x = f64::from(i) / 10.0;
                let first = more.edge_point(k, x).unwrap();
                let second = more.edge_point(k + 1, x).unwrap();
                assert!(close(first, s.edge_point(k, t * x).unwrap(), 2e-5), "{k} {t} {x}");
                assert!(close(second, s.edge_point(k, t + (1.0 - t) * x).unwrap(), 2e-5), "{k} {t} {x}");
            }
            let mut less = more;
            assert!(less.delete_point(k + 1, HD));
            for i in 0..=10 {
                let x = f64::from(i) / 10.0;
                assert!(close(less.edge_point(k, x).unwrap(), s.edge_point(k, x).unwrap(), 1e-4));
            }
        }
    }
    let mut quad = Surface::quad("q", 0, [0.1, 0.1, 0.5, 0.5]);
    assert!(quad.insert_point(0, 0.5).is_none());
    let mut three = Surface::path("p", 0, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]);
    assert!(!three.delete_point(0, HD));
    for t in [0.0, 1.0, f64::NAN] {
        assert!(three.insert_point(0, t).is_none());
    }
    assert!(three.insert_point(9, 0.5).is_none());
}

/// A quad without one corner is a path; the other bends stay, and the picture lies as it did, also when
/// the quad's own corners lay turned.
#[test]
fn a_quad_loses_a_corner_and_becomes_a_path() {
    let mut s = Surface::quad("q", 0, [0.1, 0.1, 0.5, 0.5]);
    s.bend_through(2, [0.35, 0.7]);
    let bend = s.points[2].bend;
    let mut path = s.clone();
    assert!(path.delete_point(0, HD));
    assert_eq!((path.kind, path.points.len(), path.turn), (Kind::Path, 3, Turn::default()));
    assert_eq!(path.points[1].bend, bend);
    assert!(!path.is_bent(0) && !path.is_bent(2), "a straight edge takes the corner's place");
    // The top left corner at the top right: the picture lies turned.
    s.points.rotate_right(1);
    let before = s.clone();
    assert!(s.delete_point(3, HD));
    assert_eq!(s.turn, before.turn.then(before.lies(HD)));
    assert_ne!(s.turn, Turn::default());
}

#[test]
fn bends_go_along_with_corners_and_through_the_pointer() {
    let mut s = Surface::quad("q", 0, [0.1, 0.1, 0.5, 0.5]);
    s.bend_through(0, [0.3, 0.02]);
    assert!(close(s.edge_point(0, 0.5).unwrap(), [0.3, 0.02], 1e-12));
    let bend = s.points[0].bend;
    s.set_point(1, [0.9, 0.2]);
    assert_eq!(s.points[0].bend, bend);
    s.set_handle(0, 1, [0.5, 0.5]);
    assert!(close(s.controls(0).unwrap()[2], [0.5, 0.5], 1e-12));
    s.straighten(0);
    assert!(!s.is_bent(0));
    // Back on the straight line is no bend.
    s.bend_through(1, s.edge_point(1, 0.5).unwrap());
    assert!(!s.is_bent(1));
    // At the border the shape stops as a whole.
    let before = s.clone();
    s.move_by([100.0, 0.0]);
    let width = |s: &Surface| s.points[1].at[0] - s.points[0].at[0];
    assert!((width(&s) - width(&before)).abs() < 1e-9 && s.points[1].at[0] == MAX_COORD);
    s.move_by([f64::NAN, f64::INFINITY]);
    s.set_point(0, [f64::NAN, 1.0]);
    assert!(s.points.iter().all(|p| p.at.iter().all(|v| v.is_finite())));
}

#[test]
fn hits_take_the_topmost_visible_one_first() {
    let list = parse(
        "a quad in0 0,0 1,0 1,1 0,1\nb quad in0 0.2,0.2 0.8,0.2 0.8,0.8 0.2,0.8\nc quad in0 0.4,0.4 0.6,0.4 0.6,0.6 0.4,0.6 off\nd quad in0 2,2 3,2 3,3 2,3 off",
    )
    .unwrap();
    assert_eq!(hit(&list, [0.5, 0.5], HD), Some(1));
    assert_eq!(hit(&list, [0.1, 0.5], HD), Some(0));
    assert_eq!(hit(&list, [2.5, 2.5], HD), Some(3), "a hidden one where nothing else is");
    assert_eq!(hit(&list, [1.5, 0.5], HD), None);
    // Inside the bulge of a bent edge, outside the corners' quadrilateral.
    let mut s = Surface::quad("q", 0, [0.2, 0.4, 0.4, 0.4]);
    s.bend_through(0, [0.4, 0.2]);
    assert!(s.contains([0.4, 0.25], HD) && !s.contains([0.22, 0.25], HD));
    let on = s.nearest_edge([0.4, 0.15], HD).unwrap();
    assert!(on.edge == 0 && (on.t - 0.5).abs() < 0.01 && (on.distance - 54.0).abs() < 0.2, "{on:?}");
}

#[test]
fn an_edit_rewrites_only_its_own_line() {
    let moved = edit(SCENE, 2, |s| s.move_by([0.01, 0.0])).unwrap();
    let new = changed(SCENE, &moved);
    assert!(new.len() == 1 && new[0].starts_with("win_1 quad in1 0.1408,0.396~-0.0135,-0.0532~"), "{new:?}");
    assert!(new[0].ends_with("0.555  # the small one"), "{new:?}");
    assert_eq!(moved.lines().count(), SCENE.lines().count());
    assert_eq!(edit(SCENE, 2, |_| {}).unwrap(), SCENE);
    // What was typed in another form stays as long as it is not touched, line ends too.
    let typed = "a  quad  in0  0,0  1.0,0  1,1  0,1\r\nb path in1 0,0 1,0 1,1\r\n";
    let edited = edit(typed, 1, |s| s.off = true).unwrap();
    assert_eq!(edited, "a  quad  in0  0,0  1.0,0  1,1  0,1\r\nb path in1 0,0 1,0 1,1 off\r\n");
    // The fields.
    let edited = edit(typed, 0, |s| {
        s.input = 99;
        s.part = [0.5, f64::NAN, 9.0, 0.5];
        s.soft = 0.25;
        s.name = "wall".into();
    })
    .unwrap();
    assert!(
        edited.starts_with("wall quad in63 0,0 1,0 1,1 0,1 part 0.5,0 0.5,0.5 soft 0.25\r\n"),
        "{edited}"
    );
    for (name, says) in [("b", "taken"), ("no name", "invalid"), ("", "empty")] {
        let e = edit(typed, 0, |s| s.name = name.into()).unwrap_err();
        assert!(e.contains(says), "{e}");
    }
    assert!(edit(typed, 7, |_| {}).is_err());
    assert!(edit("broken", 0, |_| {}).is_err());
}

#[test]
fn surfaces_come_go_and_change_places() {
    let quad = Surface::quad("sign", 2, [0.1, 0.1, 0.2, 0.2]);
    let (text, at) = add(SCENE, &quad).unwrap();
    assert_eq!((at, changed(SCENE, &text)), (5, vec!["sign_2 quad in2 0.1,0.1 0.3,0.1 0.3,0.3 0.1,0.3"]));
    assert_eq!(add("", &quad).unwrap(), ("sign quad in2 0.1,0.1 0.3,0.1 0.3,0.3 0.1,0.3\n".into(), 0));
    assert!(add("a path in0 0,0 1,0 1,1", &quad).unwrap().0.starts_with("a path in0 0,0 1,0 1,1\nsign "));

    let (text, at) = duplicate(SCENE, 2, [0.02, 0.02]).unwrap();
    let list = parse(&text).unwrap();
    assert_eq!((at, list[3].name.as_str()), (3, "win_2"));
    assert!(
        close(list[3].points[0].at, [0.1508, 0.416], 1e-9)
            && list[3].points[0].bend == list[2].points[0].bend
    );
    assert_eq!(text.lines().count(), SCENE.lines().count() + 1);
    assert!(duplicate("a path in0 0,0 1,0 1,1", 0, [0.0; 2]).unwrap().0.ends_with("\n"));
    assert!(duplicate(SCENE, 99, [0.0; 2]).is_err());

    let text = delete(SCENE, 2).unwrap();
    assert_eq!(
        parse(&text).unwrap().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["wall_left", "wall_right", "oculus", "sign"]
    );
    assert!(text.starts_with("# the walls\n") && !text.contains("small one"));
    assert!(delete(SCENE, 99).is_err());

    let order = |i: usize, o: Order| {
        let text = reorder("# c\na path in0 0,0 1,0 1,1 # first\n\nb path in0 0,0 1,0 1,1\nc path in0 0,0 1,0 1,1\nd path in0 0,0 1,0 1,1", i, o).unwrap();
        assert!(text.starts_with("# c\n") && text.lines().nth(2) == Some(""), "{text}");
        assert!(text.contains("a path in0 0,0 1,0 1,1 # first"));
        parse(&text).unwrap().iter().map(|s| s.name.clone()).collect::<String>()
    };
    assert_eq!(order(0, Order::Forward), "bacd");
    assert_eq!(order(0, Order::Front), "bcda");
    assert_eq!(order(3, Order::Back), "dabc");
    assert_eq!(order(3, Order::Backward), "abdc");
    assert_eq!(order(3, Order::Forward), "abcd");
    assert_eq!(order(0, Order::Backward), "abcd");
    assert!(reorder(SCENE, 99, Order::Front).is_err());
}

#[test]
fn colours_stay_with_their_surfaces_and_neighbours_differ() {
    let named = |names: &[&str]| -> Vec<Surface> {
        names.iter().map(|n| Surface::quad(n, 0, [0.0, 0.0, 1.0, 1.0])).collect()
    };
    let of = |list: &[Surface]| -> Vec<(String, [f32; 3])> {
        list.iter().zip(colors(list)).map(|(s, c)| (s.name.clone(), c)).collect()
    };
    // Counted names run through the whole palette.
    let windows: Vec<String> = (1..=8).map(|i| format!("window_{i}")).collect();
    let windows = named(&windows.iter().map(String::as_str).collect::<Vec<_>>());
    let all = colors(&windows);
    assert!((0..8).all(|i| (0..i).all(|j| all[i] != all[j])), "{all:?}");
    // In any order, without some, with more: neighbours differ, and few colours change.
    let names =
        ["wall_left", "wall_right", "door", "roof", "sign", "oculus", "column", "ball", "arch", "gable"];
    let list = named(&names);
    let first = of(&list);
    let (mut kept, mut seen) = (0, 0);
    for k in 1..names.len() {
        let mut other = list.clone();
        match k % 3 {
            0 => other.rotate_left(k),
            1 => drop(other.remove(k)),
            _ => other.insert(k, Surface::quad("surface_1", 0, [0.0, 0.0, 1.0, 1.0])),
        }
        let now = of(&other);
        assert!(now.windows(2).all(|w| w[0].1 != w[1].1), "{now:?}");
        seen += first.len();
        kept += first.iter().filter(|f| now.contains(f)).count();
    }
    assert!(kept * 10 >= seen * 8, "{kept} of {seen}");
}

#[test]
fn free_names_count_on() {
    let taken: BTreeSet<String> = ["win_1", "win_2", "sign", "a_"].map(String::from).into();
    for (base, want) in [("win_1", "win_3"), ("sign", "sign_2"), ("new", "new"), ("a_", "a__2")] {
        assert_eq!(unique_name(&taken, base), want);
    }
    let long = "x".repeat(64);
    let name = unique_name(&[long.clone()].into(), &long);
    assert!(name.len() <= 64 && name != long, "{name}");
}

#[test]
fn the_input_needs_the_pixels_the_surface_covers() {
    // Half the picture wide showing half the input: the input one to one; a path of a quarter.
    let list = parse(
        "a quad in0 0,0 0.5,0 0.5,1 0,1 part 0,0 0.5,1\nb path in0 0,0 0.25,0 0.25,0.5 0,0.5\nc quad in0 2,2 3,2 3,3 2,3",
    )
    .unwrap();
    let need = |s: &Surface| demand(s, HD);
    assert!(close(need(&list[0]).unwrap(), [1920.0, 1080.0], 0.01));
    assert!(close(need(&list[1]).unwrap(), [480.0, 540.0], 0.01));
    assert_eq!(need(&list[2]), None);
    // On its side, the input's width runs down the surface; mirrored it runs as before.
    let mut s = list[0].clone();
    for (way, want) in [(Turn::CLOCKWISE, [2160.0, 960.0]), (Turn::MIRROR_TOP_BOTTOM, [1920.0, 1080.0])] {
        s.turn = way;
        assert!(close(need(&s).unwrap(), want, 0.01), "{way:?}: {:?}", need(&s));
    }
}

/// Numbers from 0 to 1, always the same ones.
pub(crate) fn random() -> impl FnMut() -> f64 {
    let mut r = 777u64;
    move || {
        r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (r >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// How far `p` is inside the whole outline, piece by piece in the shader's numbers.
pub(crate) fn depth(outline: &[[f32; 2]], p: [f32; 2]) -> f32 {
    let (mut d2, mut inside) = (1e18f32, false);
    for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
        let (e, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
        let t = ((q[0] * e[0] + q[1] * e[1]) / (e[0] * e[0] + e[1] * e[1]).max(1e-12)).clamp(0.0, 1.0);
        let r = [q[0] - e[0] * t, q[1] - e[1] * t];
        d2 = d2.min(r[0] * r[0] + r[1] * r[1]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            inside = !inside;
        }
    }
    if inside { d2.sqrt() } else { -d2.sqrt() }
}

#[test]
fn the_squares_give_the_distance_of_the_whole_outline() {
    let mut rnd = random();
    let size = (160, 90);
    let mut cut = 0;
    for i in 0..120 {
        // Triangles to stars of 300 points, in and out of the picture, straight and bent, some of them
        // with corners on whole and half pixels.
        let n = [3, 4, 9, 30, 300][i % 5];
        let snap = |v: f64, by: f64| if i % 3 == 0 { (v * by * 2.0).round() / (by * 2.0) } else { v };
        let wide = [1.0, 1.6, 5.0][i % 3];
        let points: Vec<[f64; 2]> = (0..n)
            .map(|_| [(rnd() - 0.5) * wide + 0.5, (rnd() - 0.5) * wide + 0.5])
            .map(|p| [snap(p[0], f64::from(size.0)), snap(p[1], f64::from(size.1))])
            .collect();
        let mut s = Surface::path("p", 0, &points);
        if i % 2 == 0 {
            for k in 0..n {
                let c = s.controls(k).unwrap();
                s.set_handle(k, 0, [c[1][0] + rnd() * 0.1, c[1][1] - rnd() * 0.1]);
            }
        }
        let reach = [1.5, 12.0, 300.0][i % 3];
        let outline: Vec<[f32; 2]> =
            s.outline(size).iter().map(|p| [(p[0] * 160.0) as f32, (p[1] * 90.0) as f32]).collect();
        let near = Near::new(&outline, size, reach);
        cut += usize::from(near.nodes.len() > 1);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let (want, got) = (depth(&outline, p), near.depth(p).0);
                // Outside, only the smooth edge counts.
                let reach = if want < 0.0 { 1.5 } else { reach };
                if f64::from(want.abs()) <= reach {
                    assert_eq!(got, want, "outline {i} at {x}, {y}");
                } else {
                    // Too far to matter: on the same side, and not nearer than the reach.
                    assert!(got.signum() == want.signum() && f64::from(got.abs()) >= reach, "{i} {x} {y}");
                }
            }
        }
    }
    assert!(cut > 40, "{cut}");
}

/// The pieces a pixel measures on average, over the whole picture, and the most of any pixel.
fn pieces_per_pixel(near: &Near, size: (u32, u32)) -> (f64, usize) {
    let (mut sum, mut most, mut n) = (0, 0, 0);
    for y in (0..size.1).step_by(7) {
        for x in (0..size.0).step_by(7) {
            let found = near.depth([x as f32 + 0.5, y as f32 + 0.5]).1;
            (sum, most, n) = (sum + found, most.max(found), n + 1);
        }
    }
    (sum as f64 / f64::from(n), most)
}

#[test]
fn a_pixel_measures_few_pieces_of_a_long_outline() {
    let size = (3840, 2160);
    let ring = |n: usize, r: &dyn Fn(usize) -> f64, bend: f64| {
        let at = |i: usize| {
            let a = i as f64 / n as f64 * std::f64::consts::TAU;
            [0.5 + r(i) * a.cos(), 0.5 + r(i) * a.sin()]
        };
        let mut s = Surface::path("p", 0, &(0..n).map(at).collect::<Vec<_>>());
        for k in 0..n {
            let m = s.edge_point(k, 0.5).unwrap();
            s.bend_through(k, add2(m, [bend, bend]));
        }
        s
    };
    let star = |i: usize| if i.is_multiple_of(2) { 0.45 } else { 0.05 };
    for (s, soft, average) in [
        (ring(300, &|_| 0.45, 0.002), 0.02, 5.0),
        (ring(MAX_POINTS, &star, 0.02), 0.0, 12.0),
        (ring(MAX_POINTS, &star, 0.02), 1.0, 30.0),
    ] {
        let m = mesh(&s, size, soft * f64::from(size.1)).unwrap();
        let (mean, most) = pieces_per_pixel(&m.near, size);
        assert!(mean < average, "{mean} of {} pieces, at most {most}", m.outline.len());
        assert!(m.near.pieces.len() <= (1 << 18) + 4096);
    }
}
