//! `view.screen_mapper` with `tex.render` on WARP: screens in a room that show their pictures give,
//! seen from the viewer's position, the scene itself; what stands before the screen; what the node
//! says about bad measurements and bad places.

use penumbra_core::Value;
use penumbra_gpu::{Geo, Pixels};
use penumbra_graph::{Op, Port};

use super::{Rig, connect, create, gpu, set};

const VIEWER: [f64; 3] = [0.1, -2.5, 0.2];

/// Two screens at different depth, turn and lean.
const LEFT: [[f64; 3]; 4] = [[-0.9, 0.1, 0.5], [-0.1, 0.4, 0.5], [-0.1, 0.4, -0.1], [-0.9, 0.1, -0.1]];
const RIGHT: [[f64; 3]; 4] = [[0.1, -0.5, 0.45], [0.7, -0.8, 0.45], [0.7, -0.8, 0.0], [0.1, -0.5, 0.0]];

/// Behind the scene.
const BACK: [f32; 4] = [0.5, 0.25, 0.0, 1.0];

fn screen(path: &str, corners: [[f64; 3]; 4]) -> Op {
    let [tl, tr, br, bl] = corners.map(Value::Vec3);
    create(
        path,
        "view.screen_mapper",
        &[
            ("viewer", Value::Vec3(VIEWER)),
            ("top_left", tl),
            ("top_right", tr),
            ("bottom_right", br),
            ("bottom_left", bl),
        ],
    )
}

fn render(path: &str, width: i64, height: i64) -> Op {
    create(path, "tex.render", &[("width", Value::Int(width)), ("height", Value::Int(height))])
}

/// The scene behind (and a little before) the screens: a striped ball and a slanting bar.
fn scene() -> Vec<Op> {
    vec![
        create("/ball", "geo.primitive", &[("shape", "sphere".into()), ("size", Value::Vec3([2.2; 3]))]),
        create("/ball_at", "geo.transform", &[("translate", Value::Vec3([-0.4, 2.5, 0.1]))]),
        create("/bar", "geo.primitive", &[("size", Value::Vec3([9.0, 0.2, 0.2]))]),
        create(
            "/bar_at",
            "geo.transform",
            &[("rotate", Value::Vec3([0.0, -8.0, 12.0])), ("translate", Value::Vec3([0.0, 1.2, 0.2]))],
        ),
        create("/scene", "geo.merge", &[]),
        connect("/ball", "/ball_at", 0),
        connect("/bar", "/bar_at", 0),
        connect("/ball_at", "/scene", 0),
        connect("/bar_at", "/scene", 1),
    ]
}

fn from_output(from: &str, output: u32, to: &str, input: u32) -> Op {
    Op::Connect { from: from.parse().unwrap(), output, to: to.parse().unwrap(), input }
}

fn warning(rig: &Rig, path: &str) -> String {
    rig.cooker.status(rig.id(path)).unwrap().warning.unwrap_or_default()
}

fn error(rig: &Rig, path: &str) -> String {
    rig.cooker.status(rig.id(path)).unwrap().error.unwrap_or_default()
}

fn at(px: &Pixels, x: u32, y: u32) -> [f32; 4] {
    px.get(x, y).unwrap()
}

#[test]
fn from_the_viewers_position_the_screens_show_the_scene_itself() {
    let Some(gpu) = gpu() else { return };
    let mut ops = scene();
    // The scene as an eye at the viewer's position sees it, and the room with the screens there.
    let eye = [
        ("position", Value::Vec3(VIEWER)),
        ("target", Value::Vec3([0.0, 0.0, 0.2])),
        ("fov", Value::Float(30.0)),
    ];
    ops.extend([
        create("/eye", "view.camera", &eye),
        render("/direct", 480, 270),
        connect("/scene", "/direct", 0),
        connect("/eye", "/direct", 3),
        create("/screens", "geo.merge", &[]),
        render("/room", 480, 270),
        connect("/screens", "/room", 0),
        connect("/eye", "/room", 3),
        set("/direct.surface", "normals".into()),
        set("/direct.background", Value::Vec4(BACK.map(f64::from))),
        set("/room.antialias", Value::Bool(false)),
    ]);
    for (i, (name, corners)) in [("left", LEFT), ("right", RIGHT)].into_iter().enumerate() {
        let p = |what: &str| format!("/{name}_{what}");
        ops.extend([
            screen(&p("view"), corners),
            // The left screen is 0.85 x 0.6, the right one 0.67 x 0.45.
            render(&p("picture"), if i == 0 { 1024 } else { 1072 }, 720),
            set(&format!("{}.surface", p("picture")), "normals".into()),
            set(&format!("{}.background", p("picture")), Value::Vec4(BACK.map(f64::from))),
            connect("/scene", &p("picture"), 0),
            connect(&p("view"), &p("picture"), 3),
            create(&p("glass"), "mat.constant", &[]),
            connect(&p("picture"), &p("glass"), 0),
            create(&p("lit"), "geo.assign_material", &[]),
            from_output(&p("view"), 1, &p("lit"), 0),
            connect(&p("glass"), &p("lit"), 1),
            connect(&p("lit"), "/screens", i as u32),
        ]);
    }
    let mut rig = Rig::new(gpu, None, &ops);
    let direct = rig.pixels("/direct");
    let room = rig.pixels("/room");
    for name in ["/left", "/right"] {
        assert_eq!(warning(&rig, &format!("{name}_view")), "");
        assert_eq!(warning(&rig, &format!("{name}_picture")), "");
    }
    if let Some(dir) = std::env::var_os("PENUMBRA_LOOK") {
        let dir = std::path::Path::new(&dir);
        std::fs::write(dir.join("direct.png"), direct.to_png().unwrap()).unwrap();
        std::fs::write(dir.join("room.png"), room.to_png().unwrap()).unwrap();
    }
    let data = rig.cooker.output(Port { node: rig.id("/room"), output: 1 }).unwrap();
    let data = rig.gpu.read(data.get::<penumbra_gpu::Tex>().unwrap()).unwrap();
    let (mut seen, mut lit, mut off) = (0, 0, 0);
    for y in 1..269 {
        for x in 1..479 {
            // Only inside a screen: its outline is smoothed in neither picture alike.
            let uv = at(&data, x, y);
            let inside = uv[3] > 0.0 && uv[..2].iter().all(|c| (0.01..0.99).contains(c));
            if !inside {
                continue;
            }
            seen += 1;
            let (want, shown) = (at(&direct, x, y), at(&room, x, y));
            lit += usize::from(want != BACK);
            off += usize::from((0..3).any(|k| (want[k] - shown[k]).abs() > 0.06));
            // An outline may be smoothed differently, but lies within a pixel.
            for k in 0..3 {
                let around = (0..9).map(|i| at(&direct, x + i % 3 - 1, y + i / 3 - 1)[k]);
                let (low, high) = around.fold((1.0f32, 0.0f32), |(l, h), c| (l.min(c), h.max(c)));
                let c = shown[k];
                assert!(c > low - 0.06 && c < high + 0.06, "{x}, {y}: {shown:?} is not in the scene there");
            }
        }
    }
    assert!(seen > 20_000 && lit > 8_000, "{seen} pixels of screens, {lit} show the scene");
    assert!(off * 100 < seen * 3, "{off} of {seen} pixels show something else");
}

#[test]
fn what_stands_before_the_screen_shows_or_is_cut() {
    let Some(gpu) = gpu() else { return };
    // A box halfway between viewer and screen, covering the middle of the picture.
    let mut rig = Rig::new(
        gpu,
        None,
        &[
            create("/box", "geo.primitive", &[("size", Value::Vec3([0.2; 3]))]),
            create("/box_at", "geo.transform", &[("translate", Value::Vec3([0.0, -1.5, 0.0]))]),
            create("/view", "view.screen_mapper", &[]),
            render("/r", 64, 36),
            connect("/box", "/box_at", 0),
            connect("/box_at", "/r", 0),
            connect("/view", "/r", 3),
        ],
    );
    assert!(at(&rig.pixels("/r"), 32, 18)[3] > 0.99, "shown unless asked otherwise");
    let before = rig.version("/r");
    rig.edit(&[set("/view.in_front", "cut".into())]);
    let tex = rig.cook_until_new("/r", before);
    let px = rig.gpu.read(&tex).unwrap();
    assert!(px.data.iter().all(|p| p[3] == 0.0), "nothing before the glass");
    let before = rig.version("/r");
    rig.edit(&[set("/box_at.translate", Value::Vec3([0.0, 0.3, 0.0]))]);
    let tex = rig.cook_until_new("/r", before);
    assert!(at(&rig.gpu.read(&tex).unwrap(), 32, 18)[3] > 0.99, "behind the glass it shows");
}

#[test]
fn bad_measurements_and_places_say_what_to_do() {
    let Some(gpu) = gpu() else { return };
    let mut rig = Rig::new(
        gpu,
        None,
        &[
            create("/box", "geo.primitive", &[]),
            create("/view", "view.screen_mapper", &[]),
            render("/r", 64, 36),
            connect("/box", "/r", 0),
            connect("/view", "/r", 3),
        ],
    );
    rig.cook_until_new("/r", 0);
    assert_eq!(warning(&rig, "/view") + &warning(&rig, "/r") + &error(&rig, "/view"), "");
    let default = |name: &str| set(&format!("/view.{name}"), rig_default(name));
    fn rig_default(name: &str) -> Value {
        Value::Vec3(match name {
            "viewer" => [0.0, -3.0, 0.0],
            "top_left" => [-0.8, 0.0, 0.45],
            "top_right" => [0.8, 0.0, 0.45],
            _ => [0.8, 0.0, -0.45],
        })
    }
    let mut check = |name: &str, value: [f64; 3], in_error: bool, says: &str| {
        rig.edit(&[set(&format!("/view.{name}"), Value::Vec3(value))]);
        rig.clock.advance(1);
        rig.cook("/r");
        let got = if in_error { error(&rig, "/view") } else { warning(&rig, "/view") };
        assert!(got.contains(says), "{name} {value:?}: {got:?} does not say {says:?}");
        assert!(rig.tex("/r").is_some(), "the last picture stays");
        rig.edit(&[default(name)]);
        rig.clock.advance(1);
        rig.cook("/r");
        assert_eq!(error(&rig, "/view") + &warning(&rig, "/view"), "");
    };
    check("viewer", [0.0, 0.0, 0.0], true, "in the plane of the screen");
    check("viewer", [2.0, 0.0005, 0.0], true, "in the plane of the screen");
    check("viewer", [0.0, 2.0, 0.0], true, "2.00 m behind the screen");
    check("viewer", [0.0, -0.03, 0.0], false, "only 3.0 cm from the plane");
    check("viewer", [0.0, -2e6, 0.0], true, "`viewer` must be three distances");
    check("top_right", [-0.8, 0.0, 0.45], false, "away from a flat rectangle");
    // 12 cm out of the plane: an error of 3 cm at every corner.
    check("top_left", [-0.8, 0.12, 0.45], false, "up to 3.0 cm away from a flat rectangle");
    check("bottom_right", [2e6, 0.0, 0.0], true, "`bottom_right` must be three distances");

    // The screen has no size.
    rig.edit(
        &["top_left", "top_right", "bottom_right", "bottom_left"]
            .map(|c| set(&format!("/view.{c}"), Value::Vec3([0.0; 3]))),
    );
    rig.cook("/r");
    assert!(error(&rig, "/view").contains("span no area"), "{}", error(&rig, "/view"));
    rig.edit(&[
        set("/view.top_left", rig_default("top_left")),
        set("/view.top_right", rig_default("top_right")),
        set("/view.bottom_right", rig_default("bottom_right")),
        set("/view.bottom_left", Value::Vec3([-0.8, 0.0, -0.45])),
    ]);

    // Depths that leave nothing to draw.
    rig.edit(&[set("/view.in_front", "cut".into()), set("/view.far", Value::Float(2.0))]);
    rig.cook("/r");
    assert!(error(&rig, "/view").contains("Raise `far`"), "{}", error(&rig, "/view"));
    rig.edit(&[set("/view.in_front", "show".into()), set("/view.near", Value::Float(5.0))]);
    rig.cook("/r");
    assert!(error(&rig, "/view").contains("beyond `near`"), "{}", error(&rig, "/view"));
    rig.edit(&[set("/view.near", Value::Float(0.05)), set("/view.far", Value::Float(100.0))]);

    // A picture of another shape than the screen's.
    rig.edit(&[set("/r.width", Value::Int(48))]);
    rig.cook("/r");
    assert_eq!(error(&rig, "/view"), "");
    assert!(warning(&rig, "/r").contains("fits with 64x36"), "{}", warning(&rig, "/r"));
}

#[test]
fn the_screen_is_a_rectangle_between_the_corners() {
    let Some(gpu) = gpu() else { return };
    let mut rig = Rig::new(
        gpu,
        None,
        &[screen("/view", RIGHT), create("/out", "geo.null", &[]), from_output("/view", 1, "/out", 0)],
    );
    rig.cook("/view");
    let port = Port { node: rig.id("/view"), output: 1 };
    assert!(rig.cooker.output(port).is_none_or(|d| d.get::<Geo>().is_none()), "made only when read");
    rig.cook("/out");
    let geo = rig.cooker.output(port).unwrap().get::<Geo>().unwrap().clone();
    let b = geo.bounds().unwrap();
    for (got, want) in b.min.iter().chain(&b.max).zip([0.1, -0.8, 0.0, 0.7, -0.5, 0.45]) {
        assert!((f64::from(*got) - want).abs() < 1e-5, "{b:?}");
    }
}
