//! The viewer's editors moved by single mouse and key events, frame by frame: what a script of
//! control requests cannot say (a slow frame, a held key, a claim in the middle of a drag).

use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, vec2};
use penumbra_core::Value;
use penumbra_core::scratch::ScratchDir;
use penumbra_engine::Engine;
use serde_json::{Value as Json, json};

use crate::tests::{framed_engine, rect_of};

/// The app on an engine with the viewer on one node.
pub(crate) struct Live {
    pub harness: egui_kittest::Harness<'static, crate::app::PenumbraApp>,
    pub engine: Arc<Engine>,
    pub at: Pos2,
    _guard: MutexGuard<'static, ()>,
}

impl Live {
    /// Selects `node` and runs until the viewer shows `id`.
    pub fn new(engine: Arc<Engine>, node: &str, id: &str) -> Self {
        let (guard, harness) = crate::headless::software_app(engine.clone());
        let mut live = Self { harness, engine, at: Pos2::ZERO, _guard: guard };
        for _ in 0..400 {
            live.harness.step();
            if live.shows(id) {
                break;
            }
            // The node has to be the selection: a click on it in the network.
            if let Some(node) = live.harness.state().element(&format!("node.{node}")).map(|r| r.center()) {
                live.click_at(node);
            }
        }
        live.rest();
        live
    }

    /// All of `events` in one frame.
    pub fn frame(&mut self, events: Vec<Event>) {
        self.harness.input_mut().events.extend(events);
        self.harness.step();
    }

    /// Two frames without input: an edit is in the network and drawn.
    pub fn rest(&mut self) {
        self.harness.step();
        self.harness.step();
    }

    pub fn move_to(&mut self, at: Pos2) {
        self.at = at;
        self.frame(vec![Event::PointerMoved(at)]);
    }

    fn press(&self, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton { pos: self.at, button, pressed, modifiers: Modifiers::NONE }
    }

    pub fn button(&mut self, pressed: bool) {
        self.frame(vec![self.press(PointerButton::Primary, pressed)]);
    }

    pub fn click_at(&mut self, at: Pos2) {
        self.move_to(at);
        self.button(true);
        self.button(false);
        self.rest();
    }

    pub fn click(&mut self, id: &str) {
        self.click_at(self.center(id));
        // Two clicks in a row are not a double click.
        for _ in 0..30 {
            self.harness.step();
        }
    }

    /// Everything of a click on `id` in one frame.
    pub fn slow_click(&mut self, id: &str) {
        self.at = self.center(id);
        let button = PointerButton::Primary;
        self.frame(vec![Event::PointerMoved(self.at), self.press(button, true), self.press(button, false)]);
    }

    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        self.move_to(from);
        self.button(true);
        for k in 1..=4 {
            self.move_to(from + (to - from) * (k as f32 / 4.0));
        }
        self.button(false);
        self.rest();
    }

    fn key_event(key: Key, modifiers: Modifiers, pressed: bool) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
    }

    pub fn key(&mut self, key: Key) {
        self.frame(vec![Self::key_event(key, Modifiers::NONE, true)]);
        self.frame(vec![Self::key_event(key, Modifiers::NONE, false)]);
    }

    /// Holds `key` for the press and three repeats, as the system sends them.
    pub fn hold_key(&mut self, key: Key, modifiers: Modifiers) {
        for _ in 0..4 {
            self.frame(vec![Self::key_event(key, modifiers, true)]);
            self.rest();
        }
        self.frame(vec![Self::key_event(key, modifiers, false)]);
        self.rest();
    }

    /// Puts `text` into the field `id`, in place of what stands there; the field keeps the focus.
    pub fn type_into(&mut self, id: &str, text: &str) {
        self.click(id);
        self.frame(vec![Self::key_event(Key::A, Modifiers::COMMAND, true)]);
        self.frame(vec![Self::key_event(Key::A, Modifiers::COMMAND, false)]);
        self.frame(vec![Event::Text(text.into())]);
    }

    pub fn undo(&mut self) {
        self.engine.session().undo(penumbra_project::Actor::User, Instant::now()).unwrap();
        self.rest();
    }

    pub fn redo(&mut self) {
        self.engine.session().redo(penumbra_project::Actor::User, Instant::now()).unwrap();
        self.rest();
    }

    /// Claude takes the turn, as if the user had paused.
    pub fn claim(&mut self) {
        self.engine.session().begin(None, "test", Instant::now() + Duration::from_secs(10)).unwrap();
        self.rest();
    }

    pub fn release_claim(&mut self) {
        assert!(self.engine.session().end(Instant::now() + Duration::from_secs(10)));
        self.rest();
    }

    /// Whether `id` was drawn in the last frame.
    pub fn shows(&self, id: &str) -> bool {
        self.harness.state().drawn(id).is_some()
    }

    pub fn rect(&self, id: &str) -> Rect {
        self.harness.state().drawn(id).unwrap_or_else(|| panic!("no {id}"))
    }

    pub fn center(&self, id: &str) -> Pos2 {
        self.rect(id).center()
    }

    pub fn param(&self, node: &str, name: &str) -> Value {
        let (session, net) = (self.engine.session(), self.engine.session().doc().snapshot());
        let node = net.node(net.resolve(&node.parse().unwrap()).unwrap()).unwrap();
        let desc = session.types().desc(&node.kind).unwrap();
        node.param(desc, name).unwrap().clone()
    }
}

fn corner(live: &Live, name: &str) -> [f64; 2] {
    let v = live.param("/m", name);
    let [x, y] = v.components().unwrap() else { panic!("{v:?}") };
    [*x, *y]
}

fn shape_bounds(live: &Live, i: usize) -> [f64; 4] {
    let text = live.param("/s", "shapes");
    penumbra_ops::shapes::parse(text.as_str().unwrap()).unwrap()[i].geom.bounds()
}

#[test]
fn a_drag_on_the_mapper_ends_when_the_editing_rights_go() {
    let (_dir, engine) = framed_engine("ui-viewer-mapper-rights");
    let mut live = Live::new(engine.clone(), "/m", "viewer.corner.0");
    live.move_to(live.center("viewer.corner.0"));
    live.button(true);
    for _ in 0..3 {
        live.move_to(live.at + vec2(6.0, 6.0));
    }
    assert!(corner(&live, "corner_tl")[0] > 0.01);
    live.claim();
    live.button(false);
    live.release_claim();
    let left = corner(&live, "corner_tl");
    let middle = live.center("viewer");
    live.drag(middle, middle + vec2(40.0, 10.0));
    assert_eq!(corner(&live, "corner_tl"), left, "a drag on empty ground moves nothing");
    drop(live);
    engine.shutdown();
}

#[test]
fn a_drag_on_a_shape_ends_when_the_editing_rights_go() {
    let (_dir, engine) = framed_engine("ui-viewer-shapes-rights");
    let mut live = Live::new(engine.clone(), "/s", "viewer.shape.0");
    live.move_to(live.center("viewer.shape.0"));
    live.button(true);
    for _ in 0..3 {
        live.move_to(live.at + vec2(6.0, 0.0));
    }
    assert!(shape_bounds(&live, 0)[0] > 0.11);
    live.claim();
    live.button(false);
    live.release_claim();
    let left = shape_bounds(&live, 0);
    // Between the shape and the picture's lower edge nothing lies.
    let empty = live.center("viewer.shape.0") + vec2(0.0, 90.0);
    live.drag(empty, empty + vec2(30.0, 10.0));
    assert_eq!(shape_bounds(&live, 0), left);
    drop(live);
    engine.shutdown();
}

/// Typed for one handle or shape, left by a click on another: in frames of their own and in one
/// slow frame.
#[test]
fn a_typed_number_goes_to_the_handle_or_shape_it_was_typed_for() {
    let (_dir, engine) = framed_engine("ui-viewer-mapper-typed");
    let mut live = Live::new(engine.clone(), "/m", "viewer.corner.0");
    live.click("viewer.corner.0");
    live.type_into("viewer.x", "48");
    live.slow_click("viewer.corner.1");
    live.rest();
    assert_eq!((corner(&live, "corner_tl")[0], corner(&live, "corner_tr")[0]), (0.1, 0.0), "a slow frame");
    live.click("viewer.corner.2");
    live.type_into("viewer.y", "-27");
    live.click("viewer.corner.3");
    assert_eq!((corner(&live, "corner_br")[1], corner(&live, "corner_bl")[1]), (-0.1, 0.0));
    drop(live);
    engine.shutdown();

    let (_dir, engine) = framed_engine("ui-viewer-shapes-typed");
    let mut live = Live::new(engine.clone(), "/s", "viewer.shape.0");
    // Both are 0.2 wide. The middle of the triangle's box lies on its edge: a point inside it.
    let other = |live: &Live| live.center("viewer.shape.1") + vec2(10.0, -10.0);
    live.click("viewer.shape.0");
    live.type_into("viewer.size.w", "32");
    live.at = other(&live);
    let button = PointerButton::Primary;
    let events = vec![Event::PointerMoved(live.at), live.press(button, true), live.press(button, false)];
    live.frame(events);
    live.rest();
    let widths = |live: &Live| [0, 1].map(|i| (shape_bounds(live, i)[2] * 100.0).round() / 100.0);
    assert_eq!(widths(&live), [0.1, 0.2], "a slow frame");
    live.type_into("viewer.size.w", "96");
    live.click("viewer.shape.0");
    assert_eq!(widths(&live), [0.1, 0.3]);
    drop(live);
    engine.shutdown();
}

/// A right click beside all shapes offers nothing for the one selected elsewhere.
#[test]
fn the_shapes_menu_is_about_what_lies_under_it() {
    let (_dir, engine) = framed_engine("ui-viewer-shapes-menu");
    let mut live = Live::new(engine.clone(), "/s", "viewer.shape.0");
    let right = |live: &mut Live, at: Pos2| {
        live.move_to(at);
        for pressed in [true, false] {
            live.frame(vec![live.press(PointerButton::Secondary, pressed)]);
        }
        live.rest();
    };
    live.click("viewer.shape.0");
    let middle = live.center("viewer.shape.0");
    right(&mut live, middle);
    assert!(live.shows("viewer.menu.delete") && live.shows("viewer.menu.explode"));
    live.key(Key::Escape);
    // A handle of the selected one is the selected one.
    let handle = live.center("viewer.handle.2") + vec2(3.0, 3.0);
    right(&mut live, handle);
    assert!(live.shows("viewer.menu.delete"));
    live.key(Key::Escape);
    let empty = middle + vec2(0.0, 90.0);
    right(&mut live, empty);
    assert!(live.shows("viewer.menu.fit"));
    assert!(!live.shows("viewer.menu.delete") && !live.shows("viewer.menu.explode"));
    drop(live);
    engine.shutdown();
}

/// Headless the viewer's window lies inside the main one and shares its keys, so what this shows is
/// that one press is one step; that a window of its own gets its keys needs a real one.
#[test]
fn undo_in_the_viewers_window_is_one_step() {
    let (_dir, engine) = framed_engine("ui-viewer-window-undo");
    let mut live = Live::new(engine.clone(), "/m", "viewer.corner.0");
    live.click("viewer.window");
    live.rest();
    // The last one drawn: the window comes after the viewer.
    for _ in 0..2 {
        let at = live.center("viewer.corner.0");
        live.drag(at, at + vec2(20.0, 10.0));
    }
    let twice = corner(&live, "corner_tl");
    assert!(twice[0] > 0.02, "{twice:?}");
    live.undo_key(Modifiers::COMMAND);
    let once = corner(&live, "corner_tl");
    assert!(once[0] > 0.01 && once[0] < twice[0], "one step back: {once:?} of {twice:?}");
    live.undo_key(Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(corner(&live, "corner_tl"), twice);
    drop(live);
    engine.shutdown();
}

impl Live {
    fn undo_key(&mut self, modifiers: Modifiers) {
        self.frame(vec![Self::key_event(Key::Z, modifiers, true)]);
        self.frame(vec![Self::key_event(Key::Z, modifiers, false)]);
        self.rest();
    }
}

/// The elements with `node` in the viewer and `click` clicked, in a window of `size`, the viewer's top
/// edge pulled down by `lower` points.
fn laid_out(
    (name, node, click): (&str, &str, &str),
    size: [f32; 2],
    lower: Option<f32>,
) -> Vec<(String, Json)> {
    let run = |name: &str, script: &[Json]| {
        let (_dir, engine): (ScratchDir, Arc<Engine>) = if click.starts_with("viewer.surface") {
            crate::surfaces::tests::engine(name, crate::surfaces::tests::SCENE)
        } else {
            framed_engine(name)
        };
        let script: Vec<String> = script.iter().map(Json::to_string).collect();
        let options = crate::headless::Options { size, pixels_per_point: 1.0, software: true };
        let replies = crate::headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
        engine.shutdown();
        replies
    };
    let mut script = vec![
        json!({"method": "ui.select", "params": {"paths": [node]}}),
        json!({"wait_for": click}),
        json!({"method": "ui.click", "params": {"id": click}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.elements", "params": {"prefix": "viewer"}}),
    ];
    if let Some(lower) = lower {
        // The edge's place is only known once the viewer is up.
        let first = run(&format!("{name}-first"), &script);
        let edge = rect_of(&first, 0, "viewer.edge").center();
        let drag =
            json!({"from": {"x": edge.x, "y": edge.y}, "to": {"x": edge.x, "y": edge.y + lower}, "steps": 5});
        script.insert(4, json!({"method": "ui.drag", "params": drag}));
        script.insert(5, json!({"wait": 0.3}));
    }
    run(name, &script)
}

fn apart(rects: &[(&str, Rect)]) {
    for (i, (a, ra)) in rects.iter().enumerate() {
        for (b, rb) in &rects[i + 1..] {
            let common = ra.intersect(*rb).size().max(Vec2::ZERO);
            assert!(common.x * common.y < 0.5, "{a} {ra} lies on {b} {rb}");
        }
    }
}

/// However low the viewer is, every tool is there, beside the picture and above the row.
#[test]
fn the_strip_shows_every_tool_in_a_low_viewer() {
    let shapes = ["viewer.tool.select", "viewer.tool.rect", "viewer.tool.ellipse", "viewer.tool.poly"];
    let surfaces = ["viewer.tool.select", "viewer.tool.quad", "viewer.tool.path", "viewer.grid"];
    for (name, node, click, tools) in [
        ("ui-viewer-low-shapes", "/s", "viewer.shape.0", shapes),
        ("ui-viewer-low-surfaces", "/m", "viewer.surface.a", surfaces),
    ] {
        let replies = laid_out((name, node, click), [1400.0, 900.0], Some(150.0));
        let canvas = rect_of(&replies, 0, "viewer");
        assert!(canvas.height() < 70.0, "{canvas} is low");
        let mut all = vec![("viewer", canvas)];
        all.extend(tools.map(|id| (id, rect_of(&replies, 0, id))));
        for (id, r) in &all {
            assert!(r.top() >= canvas.top() && r.bottom() <= canvas.bottom() + 0.5, "{id} {r} in {canvas}");
        }
        apart(&all);
    }
}

/// In the narrowest column the block's dropdown, icons and fields lie beside each other.
#[test]
fn the_block_fits_the_narrowest_column() {
    let size = [crate::layout::COLUMN_MIN / 0.3, 900.0];
    let first = ["viewer.pick", "viewer.hide", "viewer.forward", "viewer.backward", "viewer.duplicate"];
    let turns = ["viewer.turn", "viewer.mirror.left_right", "viewer.mirror.top_bottom"];
    let fields = ["viewer.delete", "viewer.name", "viewer.picture", "viewer.part", "viewer.soft"];
    let surface = [&first[..], &turns, &fields].concat();
    let shape =
        ["viewer.pick", "viewer.explode", "viewer.delete", "viewer.tag", "viewer.size.w", "viewer.size.h"];
    let more = ["viewer.repeat.cols", "viewer.repeat.rows", "viewer.every.x", "viewer.every.y"];
    let shape = [&shape[..], &more].concat();
    let mapper = ["viewer.reset", "viewer.mesh", "viewer.pick", "viewer.x", "viewer.y"];
    for (what, ids) in [
        (("ui-viewer-narrow", "/m", "viewer.surface.a"), &surface[..]),
        (("ui-viewer-narrow-shapes", "/s", "viewer.shape.0"), &shape),
        (("ui-viewer-narrow-mapper", "/m", "viewer.corner.0"), &mapper),
    ] {
        let replies = laid_out(what, size, None);
        let all: Vec<(&str, Rect)> = ids.iter().map(|id| (*id, rect_of(&replies, 0, id))).collect();
        let canvas = rect_of(&replies, 0, "viewer");
        assert!(canvas.width() < 240.0, "{canvas} is narrow");
        for (id, r) in &all {
            assert!(r.right() <= canvas.right() + 0.5 && r.width() >= 18.0, "{id} {r} in {canvas}");
        }
        apart(&all);
        assert!(rect_of(&replies, 0, "viewer.pick").width() > 49.5);
    }
}

/// A scanned region has the most icons: six beside its dropdown.
#[test]
fn six_icons_leave_room_for_the_dropdown() {
    use crate::frame::{Act, Block, pick};
    let acts: Vec<Act<'static, ()>> =
        ["a", "b", "c", "d", "e", "f"].map(|id| Act::new((), id, crate::icons::Icon::Undo, id, "")).to_vec();
    for width in [227.0, 260.0, 300.0, 400.0] {
        let mut auto = crate::automation::Registry::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(width, 88.0));
        let raw = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
        let draw = |ui: &mut egui::Ui| {
            let block = Block::new(ui, rect, "Region", acts.len());
            block.actions(ui, &acts, &mut auto);
            let name = ["a region with a long name".to_string()];
            block.head(ui, |ui| pick(ui, "pick", ui.available_width(), Some(0), "", &name, "", &mut auto));
        };
        egui::Context::default().run_ui(raw, draw).textures_delta.clear();
        let all: Vec<(&str, Rect)> = ["pick", "a", "b", "c", "d", "e", "f"]
            .map(|id| (id, auto.drawn(&format!("viewer.{id}")).unwrap().rect()))
            .to_vec();
        apart(&all);
        assert!(all[0].1.width() > 45.0, "{width}: {}", all[0].1);
        assert!(all[6].1.right() <= width, "{width}: {}", all[6].1);
    }
}
