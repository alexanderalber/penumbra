//! The editor driven through its automation ids, as a user's mouse and keys drive it.

use std::sync::Arc;

use penumbra_core::scratch::ScratchDir;
use penumbra_engine::Engine;
use penumbra_ops::surfaces::{self, Surface};
use penumbra_project::Session;
use serde_json::{Value as Json, json};

use crate::tests::{element, rect_of, reply, run_framed};
use crate::viewer_tests::Live;

/// Three pictures, `b` in front of `a`, and a path.
pub(crate) const SCENE: &str = "a quad in0 0.1,0.1 0.5,0.1 0.5,0.5 0.1,0.5  # the big one
b quad in1 0.2,0.2 0.4,0.2 0.4,0.4 0.2,0.4
# between
c path in2 0.6,0.5 0.9,0.5 0.9,0.9 0.6,0.9
";

pub(crate) fn engine(name: &str, text: &str) -> (ScratchDir, Arc<Engine>) {
    let dir = ScratchDir::unborn(name);
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let text = text.replace('\n', "\\n");
    let content = penumbra_project::parse(
        &format!(
            r#"(
            version: 1,
            nodes: {{
                "/red": (kind: "tex.constant", params: {{"width": 64, "height": 32, "color": [1.0, 0.0, 0.0, 1.0]}}),
                "/green": (kind: "tex.constant", params: {{"width": 64, "height": 36, "color": [0.0, 1.0, 0.0, 1.0]}}),
                "/blue": (kind: "tex.constant", params: {{"width": 64, "height": 36, "color": [0.0, 0.0, 1.0, 1.0]}}),
                "/m": (kind: "tex.surface_mapper", params: {{"width": 480, "height": 270, "surfaces": "{text}"}},
                    inputs: {{"in0": "red", "in1": "green", "in2": "blue"}}),
            }},
        )"#
        ),
        &types,
    )
    .unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    (dir, Engine::start(session).unwrap())
}

/// A script on the node, line by line.
struct Script(Vec<Json>);

impl Script {
    fn new() -> Self {
        Self(vec![
            json!({"method": "ui.select", "params": {"paths": ["/m"]}}),
            json!({"wait_for": "viewer.pick"}),
            json!({"wait": 0.5}),
        ])
    }

    fn call(mut self, method: &str, params: Json) -> Self {
        self.0.push(json!({"method": method, "params": params}));
        self.0.push(json!({"wait": 0.25}));
        self
    }

    fn click(self, id: &str) -> Self {
        self.call("ui.click", json!({"id": id}))
    }

    fn double(self, id: &str) -> Self {
        self.call("ui.click", json!({"id": id, "double": true}))
    }

    fn right(self, id: &str) -> Self {
        self.call("ui.click", json!({"id": id, "button": "right"}))
    }

    fn drag(self, from: &str, to: &str) -> Self {
        self.call("ui.drag", json!({"from": {"id": from}, "to": {"id": to}, "steps": 5}))
    }

    fn key(self, key: &str) -> Self {
        self.call("ui.key", json!({"key": key}))
    }

    fn undo(self) -> Self {
        self.call("ui.key", json!({"key": "Z", "ctrl": true}))
    }

    /// Chooses the `n`th surface from the front in the dropdown.
    fn pick(self, n: usize) -> Self {
        self.click("viewer.pick").click(&format!("viewer.pick.{n}"))
    }

    fn typed(self, id: &str, text: &str) -> Self {
        self.click(id)
            .call("ui.key", json!({"key": "A", "ctrl": true}))
            .call("ui.type", json!({"text": text}))
            .key("Enter")
    }

    /// The text and the elements as they are now.
    fn look(self) -> Self {
        self.call("node.info", json!({"path": "/m"})).call("ui.elements", json!({"prefix": "viewer"}))
    }

    fn run(self, engine: &Arc<Engine>) -> Looks {
        let replies = run_framed(engine, &self.0);
        // Every step found its element.
        for (method, r) in &replies {
            assert_eq!(r["ok"], true, "{method}: {r}");
        }
        engine.shutdown();
        Looks(replies)
    }
}

struct Looks(Vec<(String, Json)>);

impl Looks {
    fn param(&self, nth: usize, name: &str) -> Json {
        let info = reply(&self.0, "node.info", nth);
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["value"].clone()
    }

    fn text(&self, nth: usize) -> String {
        self.param(nth, "surfaces").as_str().unwrap().to_string()
    }

    fn list(&self, nth: usize) -> Vec<Surface> {
        surfaces::parse(&self.text(nth)).unwrap()
    }

    fn named(&self, nth: usize, name: &str) -> Surface {
        let found = self.list(nth).into_iter().find(|s| s.name == name);
        found.unwrap_or_else(|| panic!("no {name} in {}", self.text(nth)))
    }

    fn names(&self, nth: usize) -> Vec<String> {
        self.list(nth).into_iter().map(|s| s.name).collect()
    }

    fn shows(&self, nth: usize, id: &str) -> bool {
        element(&self.0, nth, id).is_some()
    }

    fn label(&self, nth: usize, id: &str) -> String {
        let e = element(&self.0, nth, id).unwrap_or_else(|| panic!("no {id} in look {nth}"));
        e["label"].as_str().unwrap().to_string()
    }

    fn center(&self, nth: usize, id: &str) -> egui::Pos2 {
        rect_of(&self.0, nth, id).center()
    }
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 0.004 && (a[1] - b[1]).abs() < 0.007
}

#[test]
fn a_surface_is_selected_moved_and_reshaped_in_single_undo_steps() {
    let (_dir, engine) = engine("ui-surfaces-move", SCENE);
    let looks = Script::new()
        .click("viewer.surface.a")
        .look() // 0: `b` covers the middle of `a`
        .drag("viewer.surface.b", "viewer.point.2")
        .look() // 1
        .undo()
        .look() // 2
        .drag("viewer.point.1", "viewer.surface.c")
        .look() // 3
        .undo()
        .key("ArrowRight")
        .key("ArrowRight")
        .call("ui.key", json!({"key": "ArrowDown", "shift": true}))
        .look() // 4
        .undo()
        .look() // 5
        .run(&engine);
    assert_eq!(looks.label(0, "viewer.pick"), "b", "the topmost one");
    let corner = |nth, k: usize| looks.named(nth, "b").points[k].at;
    assert!(near(corner(1, 0), [0.3, 0.3]) && near(corner(1, 2), [0.5, 0.5]), "{}", looks.text(1));
    assert!(looks.text(1).contains("# the big one") && looks.text(1).contains("# between"));
    assert_eq!(looks.text(2), SCENE, "one drag is one step");
    assert!(near(corner(3, 1), [0.75, 0.7]), "{}", looks.text(3));
    assert!(near(corner(3, 0), [0.2, 0.2]), "only that corner");
    let nudged = corner(4, 1);
    assert!((nudged[0] - 0.4 - 2.0 / 480.0).abs() < 1e-4, "the selected corner by pixels: {nudged:?}");
    assert!((nudged[1] - 0.2 - 10.0 / 270.0).abs() < 1e-4, "Shift moves ten: {nudged:?}");
    assert_eq!(looks.text(5), SCENE, "a run of nudges is one step");
}

#[test]
fn shift_moves_a_tenth() {
    let (_dir, engine) = engine("ui-surfaces-fine", SCENE);
    let fine = json!({"from": {"id": "viewer.surface.b"}, "to": {"id": "viewer.point.2"}, "steps": 5, "shift": true});
    let looks = Script::new().click("viewer.surface.b").call("ui.drag", fine).look().run(&engine);
    assert!(near(looks.named(0, "b").points[0].at, [0.21, 0.21]), "{}", looks.text(0));
}

#[test]
fn an_edge_bends_and_a_double_click_straightens_it() {
    let (_dir, engine) = engine("ui-surfaces-bend", SCENE);
    let looks = Script::new()
        .click("viewer.surface.b")
        .look() // 0
        .drag("viewer.edge.0", "viewer.surface.b")
        .look() // 1
        .drag("viewer.bend.0.0", "viewer.point.3")
        .look() // 2
        .undo()
        .double("viewer.edge.0")
        .look() // 3
        .undo()
        .right("viewer.edge.0")
        .click("viewer.menu.straighten")
        .look() // 4
        .run(&engine);
    assert!(
        looks.shows(0, "viewer.edge.0") && !looks.shows(0, "viewer.bend.0.0"),
        "straight edges have none"
    );
    let b = |nth| looks.named(nth, "b");
    assert!(near(b(1).edge_point(0, 0.5).unwrap(), [0.3, 0.3]), "through the pointer: {}", looks.text(1));
    assert!(looks.shows(1, "viewer.bend.0.0") && !looks.shows(1, "viewer.bend.1.0"));
    assert!(near(b(2).controls(0).unwrap()[1], [0.2, 0.4]), "{}", looks.text(2));
    assert_eq!(looks.text(3), SCENE, "straight again");
    assert_eq!(looks.text(4), SCENE, "by the menu too");
}

#[test]
fn a_path_gets_and_loses_points() {
    let (_dir, engine) = engine("ui-surfaces-points", SCENE);
    let looks = Script::new()
        .click("viewer.surface.c")
        .double("viewer.edge.1")
        .look() // 0
        .key("Delete")
        .look() // 1: the new point was selected
        .right("viewer.edge.2")
        .click("viewer.menu.point.add")
        .look() // 2
        .right("viewer.point.0")
        .click("viewer.menu.point.delete")
        .look() // 3
        .click("viewer.point.1")
        .key("Delete")
        .look() // 4: three are left
        .click("viewer.surface.b")
        .right("viewer.edge.0")
        .look() // 5
        .run(&engine);
    let count = |nth| looks.named(nth, "c").points.len();
    assert_eq!([0, 1, 2, 3, 4].map(count), [5, 4, 5, 4, 3]);
    assert!(near(looks.named(0, "c").points[2].at, [0.9, 0.7]));
    assert!(!looks.shows(5, "viewer.menu.point.add"), "a quad has four corners at most");
    assert!(looks.shows(5, "viewer.menu.hide"));
}

#[test]
fn the_block_changes_the_selected_surface() {
    let (_dir, engine) = engine("ui-surfaces-block", SCENE);
    let looks = Script::new()
        .pick(1)
        .typed("viewer.name", "window")
        .typed("viewer.soft", "27")
        .click("viewer.picture")
        .look() // 0
        .click("viewer.picture.3")
        .look() // 1
        .typed("viewer.name", "a")
        .look() // 2: taken
        // Left by a click on another surface: the name goes to the one it was typed for.
        .click("viewer.name")
        .call("ui.key", json!({"key": "A", "ctrl": true}))
        .call("ui.type", json!({"text": "pane"}))
        .click("viewer.surface.c")
        .look() // 3
        .undo()
        .look() // 4
        .run(&engine);
    assert_eq!(looks.label(0, "viewer.picture.1"), "in1 green");
    assert_eq!(looks.label(0, "viewer.picture.3"), "in3 (free)");
    let b = looks.named(1, "window");
    assert_eq!(b.input, 3);
    assert!((b.soft - 0.1).abs() < 1e-6, "27 of 270 pixels");
    assert_eq!(looks.names(2), ["a", "window", "c"], "a name that is taken changes nothing");
    assert_eq!(looks.names(3), ["a", "pane", "c"]);
    assert_eq!(looks.label(3, "viewer.pick"), "c");
    assert_eq!(looks.names(4), ["a", "window", "c"]);
}

#[test]
fn surfaces_hide_change_order_duplicate_and_go() {
    let (_dir, engine) = engine("ui-surfaces-acts", SCENE);
    let looks = Script::new()
        .click("viewer.surface.b")
        .key("H")
        .look() // 0
        .click("viewer.hide")
        .key("PageDown")
        .look() // 1
        .key("PageUp")
        .key("PageUp")
        .look() // 2
        .call("ui.key", json!({"key": "PageDown", "shift": true}))
        .look() // 3
        .click("viewer.forward")
        .call("ui.key", json!({"key": "D", "ctrl": true}))
        .look() // 4
        .click("viewer.surface.b_2")
        .key("Delete")
        .look() // 5
        .right("viewer.surface.c")
        .click("viewer.menu.delete")
        .look() // 6
        .undo()
        .look() // 7
        .run(&engine);
    assert!(looks.named(0, "b").off);
    assert_eq!(looks.label(0, "viewer.pick"), "b (hidden)");
    assert!(!looks.named(1, "b").off);
    assert_eq!(looks.names(1), ["b", "a", "c"]);
    assert_eq!(looks.names(2), ["a", "c", "b"]);
    assert_eq!(looks.names(3), ["b", "a", "c"]);
    assert_eq!(looks.names(4), ["a", "b", "b_2", "c"]);
    assert_eq!(looks.label(4, "viewer.pick"), "b_2", "the copy is selected");
    assert!(near(looks.named(4, "b_2").points[0].at, [0.22, 0.22]), "{}", looks.text(4));
    assert_eq!(looks.names(5), ["a", "b", "c"]);
    assert_eq!(
        (looks.names(6), looks.label(6, "viewer.pick")),
        (vec!["a".into(), "b".into()], "none".into())
    );
    assert_eq!(looks.names(7), ["a", "b", "c"]);
}

/// The icons, keys and menu words act on what one sees, one undo step each.
#[test]
fn the_picture_turns_and_mirrors() {
    let text = SCENE.replace("0.2,0.4\n", "0.2,0.4 turn 90\n");
    let (_dir, engine) = engine("ui-surfaces-turn", &text);
    let looks = Script::new()
        .pick(1)
        .look() // 0
        .click("viewer.turn")
        .look() // 1
        .click("viewer.mirror.left_right")
        .look() // 2
        .undo()
        .undo()
        .look() // 3
        .click("viewer.mirror.left_right")
        .look() // 4
        .undo()
        .click("viewer.mirror.top_bottom")
        .look() // 5
        .undo()
        .key("T")
        .key("T")
        .key("T")
        .look() // 6
        .call("ui.key", json!({"key": "M", "shift": true}))
        .look() // 7
        .key("M")
        .right("viewer.surface.b")
        .click("viewer.menu.turn")
        .look() // 8
        .run(&engine);
    let words = |nth| {
        let b = surfaces::line(&looks.named(nth, "b"));
        b.split_once("0.2,0.4").unwrap().1.trim().to_string()
    };
    assert_eq!(words(0), "turn 90");
    assert_eq!(looks.label(0, "viewer.turn.state"), "turned clockwise by 90\u{b0}");
    assert_eq!(words(1), "turn 180");
    assert_eq!(words(2), "mirror turn 180");
    assert_eq!(looks.text(3), text, "a step each");
    assert_eq!(words(4), "mirror turn 270", "left to right as it lies on the surface");
    assert_eq!(words(5), "mirror turn 90");
    assert_eq!((words(6).as_str(), words(7).as_str()), ("", "mirror turn 180"));
    assert_eq!(looks.label(6, "viewer.turn.state"), "as it is");
    let icon = |nth| rect_of(&looks.0, nth, "viewer.turn").left();
    let state = rect_of(&looks.0, 0, "viewer.turn.state").right();
    assert!(icon(0) - state < 8.0, "the icons stand beside the degrees");
    assert_eq!(icon(0), icon(6), "and stay there");
    assert_eq!(words(8), "turn 270");
}

#[test]
fn the_part_is_a_box_over_the_input() {
    let (_dir, engine) = engine("ui-surfaces-part", SCENE);
    let looks = Script::new()
        .pick(2)
        .key("P")
        .look() // 0
        .drag("viewer.part.0", "viewer.part.box")
        .look() // 1
        .drag("viewer.part.box", "viewer.part.0")
        .look() // 2
        .undo()
        .key("ArrowLeft")
        .look() // 3
        .right("viewer.part.box")
        .click("viewer.menu.whole_picture")
        .look() // 4
        .key("Escape")
        .look() // 5
        .run(&engine);
    assert!(!looks.shows(0, "viewer.surface.a") && looks.shows(0, "viewer.part.5"));
    let (tl, br) = (looks.center(0, "viewer.part.0"), looks.center(0, "viewer.part.2"));
    assert!(((br.x - tl.x) / (br.y - tl.y) - 2.0).abs() < 0.05, "in the input's own shape: {tl} {br}");
    let part = |nth| looks.named(nth, "a").part;
    let close = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
    assert!(close(part(1), [0.5, 0.5, 0.5, 0.5]), "{:?}", part(1));
    assert!(close(part(2), [0.25, 0.25, 0.5, 0.5]), "{:?}", part(2));
    assert!(close(part(3), [0.5 - 1.0 / 64.0, 0.5, 0.5, 0.5]), "a pixel of the input: {:?}", part(3));
    assert_eq!(looks.text(4), SCENE);
    assert!(looks.shows(5, "viewer.surface.a") && !looks.shows(5, "viewer.part.0"));
}

/// Nothing but one drag makes the first surface; the next ones take the pictures not shown yet.
#[test]
fn surfaces_are_drawn_from_nothing() {
    let (_dir, engine) = engine("ui-surfaces-empty", "");
    let at = |id: &str| json!({"id": id});
    let looks = Script::new()
        .look() // 0
        .call("ui.drag", json!({"from": at("viewer.tool.path"), "to": at("viewer.fit")}))
        .look() // 1: beside the picture nothing is drawn
        .call("ui.drag", json!({"from": {"x": 1100, "y": 400}, "to": at("viewer"), "steps": 5}))
        .look() // 2
        .click("viewer.tool.quad")
        .drag("viewer", "viewer.surface.surface_1")
        .look() // 3
        .click("viewer.tool.path")
        .click("viewer.surface.surface_1")
        .click("viewer.surface.surface_2")
        .click("viewer")
        .key("Backspace")
        .look() // 4
        .key("Enter")
        .click("viewer")
        .click("viewer.path.first")
        .look() // 5
        .undo()
        .look() // 6
        .run(&engine);
    assert_eq!(looks.text(1), "");
    let first = &looks.list(2)[0];
    assert_eq!((first.name.as_str(), first.input, first.points.len()), ("surface_1", 0, 4));
    assert!(near(first.points[2].at, [0.5, 0.5]), "{}", looks.text(2));
    assert!(looks.shows(2, "viewer.point.0"), "selected, ready for its corners");
    assert_eq!(looks.named(3, "surface_2").input, 1, "the next picture");
    assert!(looks.shows(4, "viewer.path.first"));
    let path = looks.named(5, "surface_3");
    assert_eq!((path.kind, path.points.len(), path.input), (surfaces::Kind::Path, 3, 2), "{}", looks.text(5));
    assert_eq!(looks.names(6).len(), 2);
}

#[test]
fn a_surface_is_found_when_covered_hidden_or_tiny() {
    let text = "under quad in0 0.1,0.1 0.5,0.1 0.5,0.5 0.1,0.5
over quad in1 0.1,0.1 0.5,0.1 0.5,0.5 0.1,0.5
tiny quad in2 0.7,0.7 0.75,0.7 0.75,0.79 0.7,0.79
dot quad in2 0.9,0.2 0.91,0.2 0.91,0.22 0.9,0.22
";
    let (_dir, engine) = engine("ui-surfaces-tiny", text);
    let looks = Script::new()
        .pick(3)
        .drag("viewer.surface.over", "viewer.surface.tiny")
        .look() // 0: the covered one moves
        .undo()
        .click("viewer.surface.over")
        .key("H")
        .click("viewer.surface.over")
        .look() // 1
        .click("viewer.surface.tiny")
        .drag("viewer.surface.tiny", "viewer.surface.over")
        .look() // 2
        .click("viewer.surface.dot")
        .look() // 3
        .drag("viewer.surface.dot", "viewer.surface.over")
        .look() // 4
        .run(&engine);
    assert_eq!(looks.names(0).len(), 4);
    assert!(near(looks.named(0, "over").points[0].at, [0.1, 0.1]), "{}", looks.text(0));
    assert!(looks.named(0, "under").points[0].at[0] > 0.5, "{}", looks.text(0));
    assert_eq!(looks.label(1, "viewer.pick"), "under", "visible before hidden");
    let tiny = looks.named(2, "tiny");
    assert!(near(tiny.points[0].at, [0.275, 0.255]), "moved, not reshaped: {}", looks.text(2));
    assert!(near(tiny.points[2].at, [0.325, 0.345]), "{}", looks.text(2));
    assert!(looks.shows(2, "viewer.point.0") && !looks.shows(2, "viewer.edge.0"));
    assert!(!looks.shows(3, "viewer.point.0"), "no handles on a speck");
    assert!(near(looks.named(4, "dot").points[0].at, [0.295, 0.29]), "{}", looks.text(4));
}

/// An error in the text leaves the last outlines and takes the editing away.
#[test]
fn a_broken_text_is_not_written_over() {
    let (_dir, engine) = engine("ui-surfaces-broken", SCENE);
    let broken = "a quad in0 0.1,0.1 0.5,0.1";
    let looks = Script::new()
        .click("viewer.surface.b")
        .call("node.set", json!({"path": "/m", "params": {"surfaces": broken}}))
        .look() // 0
        .drag("viewer.surface.b", "viewer.surface.c")
        .key("Delete")
        .key("H")
        .click("viewer.delete")
        .look() // 1
        .run(&engine);
    assert!(looks.shows(0, "viewer.surface.a"));
    assert!(!looks.shows(0, "viewer.point.0"));
    assert_eq!(looks.text(1), broken);
}

/// The node in a [`Live`] app.
fn live(engine: &Arc<Engine>) -> Live {
    Live::new(engine.clone(), "/m", "viewer.surface.b")
}

impl Live {
    fn text(&self) -> String {
        self.param("/m", "surfaces").as_str().unwrap().to_string()
    }

    fn surface(&self, name: &str) -> Surface {
        let list = surfaces::parse(&self.text()).unwrap();
        list.into_iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no {name} in {}", self.text()))
    }

    fn set_text(&mut self, text: &str) {
        let set = penumbra_graph::Op::Set {
            param: "/m.surfaces".parse().unwrap(),
            value: penumbra_core::Value::Text(text.into()),
        };
        let now = std::time::Instant::now();
        self.engine.session().edit(penumbra_project::Actor::User, &[set], None, "", now).unwrap();
        self.harness.step();
    }

    /// Takes hold of `b` and moves it a little way.
    fn hold(&mut self) {
        self.move_to(self.center("viewer.surface.b"));
        self.button(true);
        for _ in 0..4 {
            self.move_to(self.at + egui::vec2(5.0, 0.0));
        }
        assert_ne!(self.text(), SCENE, "the surface follows the pointer");
    }

    /// Where `p` of the projector's picture is on screen, by two surfaces of [`SCENE`].
    fn place(&self, p: [f32; 2]) -> egui::Pos2 {
        let (a, c) = (self.center("viewer.surface.a"), self.center("viewer.surface.c"));
        let size = (c - a) / egui::vec2(0.45, 0.4);
        a + egui::vec2(p[0] - 0.3, p[1] - 0.3) * size
    }
}

/// Someone else changes the text while a surface is being dragged: the drag ends, and their
/// change stays.
#[test]
fn an_edit_from_elsewhere_ends_a_drag() {
    let (_dir, engine) = engine("ui-surfaces-interrupted", SCENE);
    let mut live = live(&engine);
    live.hold();
    // Another surface's line, so the dragged one's own is as the drag left it.
    let theirs = live.text().replace("0.9,0.9", "0.95,0.95");
    live.set_text(&theirs);
    for _ in 0..4 {
        live.move_to(live.at + egui::vec2(5.0, 5.0));
    }
    live.button(false);
    assert_eq!(live.text(), theirs);
    drop(live);
    engine.shutdown();
}

#[test]
fn escape_takes_a_drag_back() {
    let (_dir, engine) = engine("ui-surfaces-escape", SCENE);
    let mut live = live(&engine);
    live.hold();
    live.key(egui::Key::Escape);
    live.move_to(live.at + egui::vec2(5.0, 5.0));
    live.button(false);
    assert_eq!(live.text(), SCENE);
    drop(live);
    engine.shutdown();
}

/// Claude takes the turn while a surface is held: the drag is over, and the next one on empty ground
/// moves nothing.
#[test]
fn a_drag_ends_when_the_editing_rights_go() {
    let (_dir, engine) = engine("ui-surfaces-rights", SCENE);
    let mut live = live(&engine);
    live.hold();
    live.claim();
    live.button(false);
    live.release_claim();
    let left = live.text();
    live.drag(live.place([0.05, 0.95]), live.place([0.3, 0.8]));
    assert_eq!(live.text(), left);
    // A point of a path that still followed the button.
    live.click("viewer.tool.path");
    live.move_to(live.place([0.6, 0.2]));
    live.button(true);
    live.move_to(live.place([0.65, 0.2]));
    live.claim();
    live.button(false);
    live.release_claim();
    let first = live.center("viewer.path.first");
    live.drag(live.place([0.8, 0.2]), live.place([0.85, 0.2]));
    assert_eq!(live.center("viewer.path.first"), first, "the next point is a new one");
    drop(live);
    engine.shutdown();
}

/// A double click counts once: right after a click elsewhere, where egui calls it the third click, and
/// with a third click behind it.
#[test]
fn a_double_click_on_an_edge_adds_one_point() {
    let (_dir, engine) = engine("ui-surfaces-double", SCENE);
    let mut live = live(&engine);
    let points = |live: &Live| -> Vec<usize> {
        surfaces::parse(&live.text()).unwrap().iter().map(|s| s.points.len()).collect()
    };
    let clicks = |live: &mut Live, n: usize| {
        for _ in 0..n {
            live.button(true);
            live.button(false);
        }
        live.rest();
    };
    live.click("viewer.surface.c");
    let edge = live.center("viewer.edge.1");
    for (elsewhere, n) in [(true, 2), (false, 3)] {
        if elsewhere {
            live.click_at(live.place([0.7, 0.8]));
        }
        live.move_to(edge);
        clicks(&mut live, n);
        assert_eq!(points(&live), [4, 4, 5], "{n} clicks");
        live.key(egui::Key::Delete);
        live.rest();
        assert_eq!(points(&live), [4, 4, 4], "the new point goes, not the surface");
        for _ in 0..30 {
            live.rest();
        }
    }
    drop(live);
    engine.shutdown();
}

/// With nothing selected Escape is not the editor's, also with the pointer over the picture.
#[test]
fn escape_with_nothing_to_take_back_closes_about() {
    let (_dir, engine) = engine("ui-surfaces-escape-about", SCENE);
    let mut live = live(&engine);
    live.click("button.project");
    live.click("project.about");
    live.rest();
    assert!(live.shows("about"));
    live.move_to(live.place([0.05, 0.95]));
    live.key(egui::Key::Escape);
    live.rest();
    assert!(!live.shows("about"));
    drop(live);
    engine.shutdown();
}

#[test]
fn escape_in_a_field_leaves_the_selection() {
    let (_dir, engine) = engine("ui-surfaces-escape-field", SCENE);
    let mut live = live(&engine);
    live.click("viewer.surface.b");
    live.type_into("viewer.soft", "27");
    live.key(egui::Key::Escape);
    live.rest();
    assert_eq!(live.text(), SCENE, "a number is taken back");
    assert!(live.shows("viewer.point.0"), "the surface stays selected");
    // With a corner selected Escape would have let go of that, and the number would have been taken.
    live.click("viewer.point.0");
    live.type_into("viewer.soft", "27");
    live.key(egui::Key::Escape);
    live.rest();
    assert_eq!(live.text(), SCENE);
    live.type_into("viewer.name", "window");
    live.key(egui::Key::Escape);
    live.rest();
    assert_eq!(live.text(), SCENE.replace("b quad", "window quad"), "as a name in the parameters");
    assert!(live.shows("viewer.point.0"));
    // An open list takes Escape too.
    live.click("viewer.pick");
    assert!(live.shows("viewer.pick.0"));
    live.key(egui::Key::Escape);
    live.rest();
    assert!(!live.shows("viewer.pick.0") && live.shows("viewer.point.0"), "only the list closes");
    for _ in 0..2 {
        live.key(egui::Key::Escape);
        live.rest();
    }
    assert!(!live.shows("viewer.point.0"), "the next ones are the corner's and the surface's");
    drop(live);
    engine.shutdown();
}

/// In a slow frame the press that ends typing and the click that selects arrive together.
#[test]
fn what_was_typed_goes_to_the_surface_it_was_typed_for() {
    let (_dir, engine) = engine("ui-surfaces-slow", SCENE);
    let mut live = live(&engine);
    live.click("viewer.surface.b");
    live.type_into("viewer.soft", "27");
    live.slow_click("viewer.surface.c");
    live.rest();
    assert!((live.surface("b").soft - 0.1).abs() < 1e-6, "{}", live.text());
    assert_eq!(live.surface("c").soft, 0.0);
    live.click("viewer.surface.b");
    live.type_into("viewer.name", "window");
    live.slow_click("viewer.surface.c");
    live.rest();
    assert_eq!((live.surface("window").input, live.surface("c").input), (1, 2), "{}", live.text());
    drop(live);
    engine.shutdown();
}

#[test]
fn keys_act_on_what_is_shown() {
    let (_dir, engine) = engine("ui-surfaces-keys", SCENE);
    let mut live = live(&engine);
    // The quad tool shows no points, so the whole surface moves.
    live.click("viewer.surface.c");
    live.click("viewer.point.2");
    live.click("viewer.tool.quad");
    live.move_to(live.place([0.5, 0.1]));
    live.key(egui::Key::ArrowRight);
    live.rest();
    let moved: Vec<f64> = live.surface("c").points.iter().map(|p| p.at[0]).collect();
    for (x, was) in moved.iter().zip([0.6, 0.9, 0.9, 0.6]) {
        assert!((x - was - 1.0 / 480.0).abs() < 1e-4, "{moved:?}");
    }
    live.key(egui::Key::Escape);
    // Over the block a further Backspace after a name is not the surface's.
    live.click("viewer.surface.b");
    live.type_into("viewer.name", "window");
    live.key(egui::Key::Enter);
    live.rest();
    for key in [egui::Key::Backspace, egui::Key::Delete] {
        live.key(key);
        live.rest();
    }
    assert_eq!(live.surface("window").points.len(), 4);
    // Nor of a path being drawn.
    live.click("viewer.tool.path");
    live.click_at(live.place([0.5, 0.1]));
    live.move_to(live.center("viewer.name"));
    live.key(egui::Key::Backspace);
    assert!(live.shows("viewer.path.first"));
    drop(live);
    engine.shutdown();
}

/// One press turns, mirrors, hides or copies once, however long the key is held.
#[test]
fn a_held_key_acts_once() {
    let (_dir, engine) = engine("ui-surfaces-held", SCENE);
    let mut live = live(&engine);
    live.click("viewer.surface.b");
    live.hold_key(egui::Key::T, egui::Modifiers::NONE);
    assert_eq!(live.surface("b").turn.degrees(), 90);
    live.hold_key(egui::Key::M, egui::Modifiers::NONE);
    assert!(live.surface("b").turn.is_mirrored());
    live.hold_key(egui::Key::M, egui::Modifiers::SHIFT);
    assert!(!live.surface("b").turn.is_mirrored());
    live.hold_key(egui::Key::H, egui::Modifiers::NONE);
    assert!(live.surface("b").off);
    live.hold_key(egui::Key::D, egui::Modifiers::COMMAND);
    assert_eq!(surfaces::parse(&live.text()).unwrap().len(), 4);
    live.hold_key(egui::Key::ArrowRight, egui::Modifiers::NONE);
    let at = live.surface("b_2").points[0].at[0];
    assert!((at - 0.22 - 4.0 / 480.0).abs() < 1e-4, "the arrows do repeat: {at}");
    drop(live);
    engine.shutdown();
}

#[test]
fn part_mode_is_left_while_claude_edits() {
    let (_dir, engine) = engine("ui-surfaces-part-rights", SCENE);
    let mut live = live(&engine);
    for key in [egui::Key::Escape, egui::Key::P] {
        live.click("viewer.surface.b");
        live.key(egui::Key::P);
        live.rest();
        assert!(live.shows("viewer.part.box"));
        live.claim();
        live.key(key);
        live.rest();
        assert!(!live.shows("viewer.part.box"), "{key:?}");
        live.key(egui::Key::Delete);
        live.key(egui::Key::T);
        live.release_claim();
    }
    assert_eq!(live.text(), SCENE, "nothing else works then");
    drop(live);
    engine.shutdown();
}

/// Delete takes the selected corner, then the next ones, and the surface with the last three. Each
/// press is one undo step, and a held key is one press.
#[test]
fn delete_takes_a_corner_and_the_last_three_take_the_surface() {
    let text = "b quad in1 0.2,0.2 0.4,0.2 0.4,0.4~0,0.05~0,0.05 0.2,0.4 mirror soft 0.01\n";
    let (_dir, engine) = engine("ui-surfaces-delete", text);
    let mut live = live(&engine);
    live.click("viewer.surface.b");
    live.click("viewer.point.0");
    live.hold_key(egui::Key::Delete, egui::Modifiers::NONE);
    let b = live.surface("b");
    assert_eq!((b.kind, b.points.len()), (surfaces::Kind::Path, 3), "{}", live.text());
    assert_eq!(surfaces::line(&b), "b path in1 0.4,0.2 0.4,0.4~0,0.05~0,0.05 0.2,0.4 mirror soft 0.01");
    live.undo();
    assert_eq!(live.text(), text, "one step");
    live.redo();
    // The pointer is where the corner was: still over the picture.
    live.click("viewer.point.1");
    live.key(egui::Key::Delete);
    live.rest();
    assert_eq!(live.text(), "", "three points and one less are no shape");
    live.key(egui::Key::Delete);
    live.rest();
    live.undo();
    assert_eq!(live.surface("b").points.len(), 3);
    drop(live);
    engine.shutdown();
}

/// Repeated Delete eats a path point by point, each time the next one of the outline.
#[test]
fn delete_goes_on_along_the_outline() {
    let points = [[0.1, 0.1], [0.5, 0.1], [0.9, 0.1], [0.9, 0.5], [0.9, 0.9], [0.1, 0.9]];
    let text = format!("{}\n", surfaces::line(&Surface::path("b", 1, &points)));
    let (_dir, engine) = engine("ui-surfaces-delete-path", &text);
    let mut live = live(&engine);
    live.click("viewer.surface.b");
    live.click("viewer.point.4");
    let mut left = points.to_vec();
    for gone in [4, 4, 0] {
        live.key(egui::Key::Delete);
        live.rest();
        left.remove(gone);
        let now: Vec<[f64; 2]> = live.surface("b").points.iter().map(|p| p.at).collect();
        assert_eq!(now, left);
    }
    live.key(egui::Key::Delete);
    live.rest();
    assert_eq!(live.text(), "");
    for count in [3, 4, 5, 6] {
        live.undo();
        assert_eq!(live.surface("b").points.len(), count);
    }
    drop(live);
    engine.shutdown();
}

/// On an edge Delete straightens a bend; a straight edge has nothing to take, so the surface goes, as
/// it does by the icon whatever is selected.
#[test]
fn delete_on_an_edge_and_by_the_icon() {
    let text = SCENE.replace("0.2,0.2 0.4,0.2 ", "0.2,0.2~0,0.05~0,0.05 0.4,0.2 ");
    let (_dir, engine) = engine("ui-surfaces-delete-edge", &text);
    let mut live = live(&engine);
    live.click("viewer.surface.b");
    live.click("viewer.edge.0");
    live.key(egui::Key::Delete);
    live.rest();
    assert_eq!(live.text(), SCENE);
    live.click("viewer.edge.2");
    live.key(egui::Key::Delete);
    live.rest();
    assert!(!live.text().contains("b quad"), "{}", live.text());
    live.undo();
    live.click("viewer.surface.b");
    live.click("viewer.point.0");
    live.click("viewer.delete");
    live.rest();
    assert!(!live.text().contains("b "), "{}", live.text());
    drop(live);
    engine.shutdown();
}
