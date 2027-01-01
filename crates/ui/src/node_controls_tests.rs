//! The controls on node bodies driven headless as a user would: a momentary button held, a
//! toggle clicked, a slider dragged, none of it selecting or moving the node.

use std::sync::Arc;

use penumbra_core::scratch::ScratchDir;
use penumbra_engine::Engine;
use penumbra_project::Session;
use serde_json::{Value as Json, json};

use crate::headless;

const PROJECT: &str = r#"(
    version: 1,
    nodes: {
        "/b": (kind: "chan.button", pos: [0, 0]),
        "/t": (kind: "chan.button", params: {"mode": "toggle", "label": "lights"}, pos: [0, 90]),
        "/s": (kind: "chan.slider", pos: [0, 180]),
        "/k": (kind: "chan.constant", params: {"value0": 0.25}, pos: [-300, 270]),
        "/bound": (kind: "chan.slider", binds: {"value": "/k"}, pos: [0, 270]),
        "/right": (kind: "chan.constant", pos: [400, 180]),
        "/left": (kind: "chan.constant", pos: [-300, 180]),
    },
)"#;

fn reply<'a>(replies: &'a [(String, Json)], method: &str, nth: usize) -> &'a Json {
    let (_, r) =
        replies.iter().filter(|(m, _)| m == method).nth(nth).unwrap_or_else(|| panic!("no {method} #{nth}"));
    assert_eq!(r["ok"], true, "{method}: {r}");
    &r["result"]
}

fn param(info: &Json, name: &str) -> Json {
    info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["value"].clone()
}

#[test]
fn press_toggle_and_drag_on_node_bodies() {
    let dir = ScratchDir::unborn("ui-controls");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let drag = |from: &str, to: &str| json!({"method": "ui.drag", "params": {"from": {"id": from}, "to": {"id": to}, "steps": 6}});
    let info = |path: &str| json!({"method": "node.info", "params": {"path": path}});
    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.elements", "params": {"prefix": "control."}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        // Held for a few frames, then let go.
        drag("control./b", "control./b"),
        info("/b"),
        json!({"method": "ui.click", "params": {"id": "control./t"}}),
        info("/t"),
        // Past the right end: max; past the left end: min.
        drag("control./s", "node./right"),
        info("/s"),
        drag("control./s", "node./left"),
        info("/s"),
        // A bound slider does not move.
        drag("control./bound", "node./right"),
        info("/bound"),
        json!({"method": "ui.state", "params": {"positions": true}}),
        // The rest of the node behaves as before: its centre selects it.
        json!({"method": "ui.click", "params": {"id": "node./s"}}),
        json!({"method": "ui.state", "params": {}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(400).collect::<String>());
    }
    let ids: Vec<&str> = reply(&replies, "ui.elements", 0)["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 4, "{ids:?}");

    let b = reply(&replies, "node.info", 0);
    assert_eq!(b["button"], json!({"mode": "momentary", "held": false, "presses": 1}), "{b}");
    assert_eq!(param(reply(&replies, "node.info", 1), "value"), json!(true), "the click switched it on");
    assert_eq!(param(reply(&replies, "node.info", 2), "value"), json!(1.0));
    assert_eq!(param(reply(&replies, "node.info", 3), "value"), json!(0.0));
    assert_eq!(param(reply(&replies, "node.info", 4), "value"), json!(0.0), "bound: not dragged");

    let (before, after) = (reply(&replies, "ui.state", 0), reply(&replies, "ui.state", 1));
    assert_eq!(before["positions"], after["positions"], "no node moved");
    assert_eq!(after["selection"], json!([]), "nothing got selected");
    assert_eq!(reply(&replies, "ui.state", 2)["selection"], json!(["/s"]));

    let history = engine.session().doc().with_history(|h| h.entries().len());
    assert_eq!(history, 3, "the toggle and one entry per slider drag; no press, no bound drag");
    engine.shutdown();
}

#[test]
fn a_shift_drag_on_a_slider_is_fine_and_starts_without_a_jump() {
    let dir = ScratchDir::unborn("ui-controls-fine");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
        version: 1,
        nodes: {
            "/s": (kind: "chan.slider", params: {"value": 0.2}, pos: [0, 0]),
            "/f": (kind: "chan.slider", params: {"value": 0.2}, pos: [0, 90]),
            "/right": (kind: "chan.constant", pos: [400, 0]),
            "/right_f": (kind: "chan.constant", pos: [400, 90]),
        },
    )"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let drag = |from: &str, to: &str, shift: bool| json!({"method": "ui.drag", "params": {"from": {"id": from}, "to": {"id": to}, "steps": 6, "shift": shift}});
    let info = |path: &str| json!({"method": "node.info", "params": {"path": path}});
    let script = [
        json!({"wait": 1.0}),
        // Pressed with Shift on the control's middle: the slider stays at 0.2.
        drag("control./s", "control./s", true),
        info("/s"),
        // With Shift to far right: a tenth of the way. Without: max.
        drag("control./f", "node./right_f", true),
        info("/f"),
        drag("control./s", "node./right", false),
        info("/s"),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    assert_eq!(param(reply(&replies, "node.info", 0), "value"), json!(0.2), "no jump on a Shift press");
    let fine = param(reply(&replies, "node.info", 1), "value").as_f64().unwrap();
    assert!(fine > 0.25 && fine < 0.7, "a tenth of the way: {fine}");
    assert_eq!(param(reply(&replies, "node.info", 2), "value"), json!(1.0), "a plain drag still reaches max");
    let history = engine.session().doc().with_history(|h| h.entries().len());
    assert_eq!(history, 2, "one entry per drag that changed the value");
    engine.shutdown();
}

#[test]
fn a_dropdown_on_its_node_picks_an_entry_from_its_menu() {
    let dir = ScratchDir::unborn("ui-controls-dropdown");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
        version: 1,
        nodes: {
            "/d": (kind: "chan.dropdown", params: {"entries": "coral\nmaze\nworms"}, pos: [0, 0]),
            "/m": (kind: "chan.math", binds: {"op": "d"}, pos: [300, 0]),
        },
    )"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let call = |method: &str, params: Json| json!({"method": method, "params": params});
    let script = [
        json!({"wait": 1.0}),
        call("ui.click", json!({"id": "control./d"})),
        call("ui.elements", json!({"prefix": "control./d.entry."})),
        call("ui.click", json!({"id": "control./d.entry.2"})),
        call("node.info", json!({"path": "/d"})),
        call("ui.elements", json!({"prefix": "control./d.entry."})),
        call("ui.state", json!({})),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    let ids = |r: &Json| -> Vec<String> {
        r["elements"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect()
    };
    let open = ids(reply(&replies, "ui.elements", 0));
    assert_eq!(open, ["control./d.entry.0", "control./d.entry.1", "control./d.entry.2"], "the menu is open");
    let d = reply(&replies, "node.info", 0);
    assert_eq!(param(d, "value"), json!("worms"), "{d}");
    assert_eq!(d["dropdown"]["place"], 2, "{d}");
    assert!(ids(reply(&replies, "ui.elements", 1)).is_empty(), "the pick closed the menu");
    assert_eq!(reply(&replies, "ui.state", 0)["selection"], json!([]), "nothing got selected");
    let history = engine.session().doc().with_history(|h| h.entries().len());
    assert_eq!(history, 1, "one pick, one entry");
    engine.shutdown();
}

#[test]
fn clicks_on_a_tap_tempo_set_its_tempo() {
    let dir = ScratchDir::unborn("ui-controls-tempo");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
        version: 1,
        nodes: {
            "/t": (kind: "chan.tap_tempo", params: {"bpm": 90.0}, pos: [0, 0]),
            "/right": (kind: "chan.constant", pos: [400, 0]),
        },
    )"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let call = |method: &str, params: Json| json!({"method": method, "params": params});
    let mut script = vec![
        json!({"wait": 1.0}),
        call("ui.state", json!({"positions": true})),
        call("cook.stepping", json!({"on": true})),
        call("cook.step", json!({})),
    ];
    for _ in 0..4 {
        script.push(call("ui.click", json!({"id": "control./t.tap"})));
        script.push(call("cook.step", json!({"frames": 30})));
    }
    script.extend([
        call("chan.read", json!({"path": "/t"})),
        call("ui.click", json!({"id": "control./t.downbeat"})),
        // Pressed and dragged off: still one press, and the node stays.
        call("ui.drag", json!({"from": {"id": "control./t.tap"}, "to": {"id": "node./right"}, "steps": 6})),
        call("node.info", json!({"path": "/t"})),
        call("ui.state", json!({"positions": true})),
    ]);
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    let read = reply(&replies, "chan.read", 0);
    let bpm = read["channels"].as_array().unwrap().iter().find(|c| c["name"] == "bpm").unwrap();
    assert!((bpm["value"].as_f64().unwrap() - 120.0).abs() < 1e-6, "{read}");
    let want = json!({"tap": {"held": false, "presses": 5}, "downbeat": {"held": false, "presses": 1}});
    assert_eq!(reply(&replies, "node.info", 0)["button"], want);
    let (before, after) = (reply(&replies, "ui.state", 0), reply(&replies, "ui.state", 1));
    assert_eq!(before["positions"], after["positions"], "the node did not move");
    assert_eq!(after["selection"], json!([]), "nothing got selected");
    assert_eq!(engine.session().doc().with_history(|h| h.entries().len()), 0);
    engine.shutdown();
}
