//! The whole UI driven headless on WARP, the way Claude drives it over the control channel:
//! add a node with the keyboard, wire it with the mouse, drag a parameter, undo, screenshot.

use std::sync::Arc;

use penumbra_core::scratch::ScratchDir;
use penumbra_engine::Engine;
use penumbra_project::Session;
use serde_json::{Value as Json, json};

use crate::headless;

const PROJECT: &str = r#"(
    version: 1,
    nodes: {
        "/noise1": (kind: "tex.noise", params: {"width": 160, "height": 90}),
        "/level1": (kind: "tex.level", inputs: {"in": "/noise1"}),
        "/c": (kind: "chan.constant", params: {"value0": 0.5}),
    },
)"#;

pub(crate) fn reply<'a>(replies: &'a [(String, Json)], method: &str, nth: usize) -> &'a Json {
    let (_, r) =
        replies.iter().filter(|(m, _)| m == method).nth(nth).unwrap_or_else(|| panic!("no {method} #{nth}"));
    assert_eq!(r["ok"], true, "{method}: {r}");
    &r["result"]
}

#[test]
fn build_wire_tweak_and_undo_through_the_ui() {
    let dir = ScratchDir::unborn("ui");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let shot = dir.path().join("shot.png");

    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.click", "params": {"id": "node./level1"}}),
        json!({"method": "ui.key", "params": {"key": "Tab"}}),
        json!({"method": "ui.type", "params": {"text": "composite"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"method": "ui.drag", "params": {"from": {"id": "port.out./noise1.0"}, "to": {"id": "port.in./composite1.1"}}}),
        json!({"method": "ui.click", "params": {"id": "node./level1"}}),
        json!({"method": "ui.elements", "params": {"prefix": "param./level1.opacity"}}),
        json!({"method": "ui.drag", "params": {"from": {"id": "param./level1.opacity.1"}, "to": {"id": "param./level1.opacity.0"}}}),
        json!({"method": "node.info", "params": {"path": "/level1"}}),
        json!({"method": "ui.click", "params": {"id": "button.undo"}}),
        json!({"method": "node.info", "params": {"path": "/level1"}}),
        json!({"method": "node.info", "params": {"path": "/composite1"}}),
        // The add dialog by double-click on empty canvas; typing marks the family with a
        // match but stays on the tab, Tab moves on to it.
        json!({"method": "ui.click", "params": {"x": 15, "y": 60, "double": true}}),
        json!({"method": "ui.type", "params": {"text": "lfo"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"method": "ui.elements", "params": {"prefix": "add.tab."}}),
        json!({"method": "ui.key", "params": {"key": "Tab"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"method": "node.info", "params": {"path": "/lfo1"}}),
        // The editor's options by right-click on empty canvas, and a collapsed section.
        json!({"method": "ui.click", "params": {"x": 15, "y": 600, "button": "right"}}),
        json!({"method": "ui.click", "params": {"id": "options.chan_bars"}}),
        json!({"method": "ui.click", "params": {"x": 15, "y": 600, "button": "right"}}),
        json!({"method": "ui.click", "params": {"id": "thumbnails.never"}}),
        json!({"method": "ui.options", "params": {}}),
        json!({"method": "cook.status", "params": {}}),
        json!({"method": "ui.click", "params": {"id": "section.changes"}}),
        json!({"wait": 0.2}),
        json!({"method": "ui.elements", "params": {"prefix": "history."}}),
        json!({"method": "ui.elements", "params": {"prefix": "button.undo"}}),
        json!({"wait": 0.5}),
        json!({"method": "ui.screenshot", "params": {"file": shot.display().to_string()}}),
        json!({"method": "ui.state", "params": {}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }

    // The new node sits after the selected one, fed by it, and the drag wired its second input.
    let info = reply(&replies, "node.info", 2);
    assert_eq!(info["inputs"][0]["from"], "/level1", "auto-connected from the selection");
    assert_eq!(info["inputs"][1]["from"], "/noise1", "wired by dragging");
    let opacity = |i: &Json| {
        i["params"].as_array().unwrap().iter().find(|p| p["name"] == "opacity").unwrap()["value"].clone()
    };
    assert_ne!(opacity(reply(&replies, "node.info", 0)), json!(1.0), "the slider drag changed the opacity");
    // One drag is one undo step.
    assert_eq!(opacity(reply(&replies, "node.info", 1)), json!(1.0));

    let tabs: Vec<&str> = reply(&replies, "ui.elements", 1)["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        tabs,
        [
            "tex",
            "chan (match)",
            "audio",
            "table",
            "pts",
            "render",
            "out",
            "system",
            "mapping",
            "simulate",
            "library"
        ],
        "Enter without a match in tex did nothing"
    );
    assert_eq!(reply(&replies, "node.info", 3)["kind"], "chan.lfo", "typed into the dialog, Enter");
    assert_eq!(reply(&replies, "cook.status", 0)["thumbnails"]["mode"], "never");
    assert_eq!(reply(&replies, "ui.options", 0)["chan_bars"], false, "switched off in the menu");
    assert_eq!(reply(&replies, "ui.elements", 2)["elements"], json!([]), "changes collapsed");
    assert_eq!(reply(&replies, "ui.elements", 3)["elements"].as_array().unwrap().len(), 1, "undo stays");

    let state = reply(&replies, "ui.state", 0);
    assert_eq!(state["selection"], json!(["/lfo1"]));
    let png = std::fs::metadata(&shot).unwrap();
    assert!(png.len() > 10_000, "a screenshot of the whole window");

    let history = engine
        .session()
        .doc()
        .with_history(|h| h.entries().iter().map(|e| e.label.clone()).collect::<Vec<_>>());
    assert_eq!(history.len(), 4, "create, connect, create (the undone set is gone): {history:?}");
    assert_eq!(history[3], "thumbnails", "a project setting, through the history");
    // Both new nodes have their place in the document: /lfo1 where the dialog opened, as part
    // of its creation; /composite1, placed right of its input by the editor, outside the
    // history.
    let net = engine.session().doc().snapshot();
    for path in ["/composite1", "/lfo1"] {
        let id = net.resolve(&path.parse().unwrap()).unwrap();
        assert!(net.node(id).unwrap().pos.is_some(), "{path} has a place");
    }
    engine.shutdown();
    let layout = std::fs::read_to_string(dir.path().join(crate::layout::FILE_NAME)).unwrap();
    assert!(!layout.contains("/composite1"), "positions are not view state: {layout}");
    let project = std::fs::read_to_string(dir.path().join(penumbra_project::FILE_NAME)).unwrap();
    let line = |p: &str| project.lines().find(|l| l.contains(&format!("\"{p}\""))).unwrap_or("").to_string();
    assert!(line("/composite1").contains("pos: ["), "{project}");
    assert!(line("/lfo1").contains("pos: ["), "{project}");
}

/// The add dialog takes a TouchDesigner name with its family word, Tab passes over tabs
/// without a match, and a click on a switch's row flips it.
#[test]
fn a_family_word_tab_past_empty_families_and_a_switch_clicked() {
    let dir = ScratchDir::unborn("ui_add");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();

    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.click", "params": {"id": "node./c"}}),
        json!({"method": "ui.key", "params": {"key": "Tab"}}),
        json!({"method": "ui.type", "params": {"text": "Noise TOP"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"method": "node.info", "params": {"path": "/noise2"}}),
        json!({"method": "ui.key", "params": {"key": "Tab"}}),
        json!({"method": "ui.type", "params": {"text": "projector"}}),
        json!({"method": "ui.elements", "params": {"prefix": "add.tab."}}),
        // From tex, Tab passes over chan, audio and table: `render` holds light.projector,
        // `out` out.projector.
        json!({"method": "ui.key", "params": {"key": "Tab"}}),
        json!({"method": "ui.elements", "params": {"prefix": "add.heading."}}),
        json!({"method": "ui.key", "params": {"key": "Tab"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"method": "node.info", "params": {"path": "/projector1"}}),
        json!({"wait": 0.2}),
        json!({"method": "ui.click", "params": {"id": "param./projector1.borderless"}}),
        json!({"method": "node.info", "params": {"path": "/projector1"}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    assert_eq!(reply(&replies, "node.info", 0)["kind"], "tex.noise", "`Noise TOP` found tex.noise");
    let labels = |n: usize| -> Vec<String> {
        reply(&replies, "ui.elements", n)["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["label"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    assert_eq!(
        labels(0),
        [
            "tex",
            "chan",
            "audio",
            "table",
            "pts",
            "render (match)",
            "out (match)",
            "system",
            "mapping (match)",
            "simulate",
            "library"
        ]
    );
    assert!(labels(1).contains(&"lights".to_string()), "the first Tab: render, {:?}", labels(1));
    assert_eq!(reply(&replies, "node.info", 1)["kind"], "out.projector", "the second Tab: out");
    let borderless = |i: &Json| {
        i["params"].as_array().unwrap().iter().find(|p| p["name"] == "borderless").unwrap()["value"].clone()
    };
    assert_eq!(borderless(reply(&replies, "node.info", 1)), json!(false));
    assert_eq!(borderless(reply(&replies, "node.info", 2)), json!(true), "the click hit the box");
    engine.shutdown();
}

#[test]
fn reset_stateful_nodes_with_the_key_and_the_button() {
    let dir = ScratchDir::unborn("ui-reset");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
        version: 1,
        nodes: {
            "/seed": (kind: "tex.noise", params: {"width": 64, "height": 36}),
            "/loop": (kind: "tex.feedback", inputs: {"initial": "seed", "previous": "keep"}),
            "/keep": (kind: "tex.level", inputs: {"in": "loop"}),
            "/smooth": (kind: "chan.filter"),
        },
    )"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"wait": 0.5}),
        // Nothing selected: R resets every stateful node of the level.
        json!({"method": "ui.click", "params": {"id": "node./keep"}}),
        json!({"method": "ui.select", "params": {"paths": []}}),
        json!({"method": "ui.key", "params": {"key": "R"}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.state", "params": {}}),
        // A selection: only it.
        json!({"method": "ui.select", "params": {"paths": ["/keep"]}}),
        json!({"method": "ui.key", "params": {"key": "R"}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.state", "params": {}}),
        // The button sits in the params of stateful nodes only.
        json!({"method": "ui.elements", "params": {"prefix": "param.reset"}}),
        json!({"method": "ui.select", "params": {"paths": ["/loop"]}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.click", "params": {"id": "param.reset"}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.state", "params": {}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    assert_eq!(reply(&replies, "ui.state", 0)["message"], "reset /loop, /smooth");
    assert_eq!(reply(&replies, "ui.state", 1)["message"], "nothing to reset; no state: /keep");
    assert_eq!(reply(&replies, "ui.elements", 0)["elements"], json!([]), "/keep has no reset button");
    assert_eq!(reply(&replies, "ui.state", 2)["message"], "reset /loop");
    engine.shutdown();
}

#[test]
fn delete_a_wire_and_replace_a_node_by_right_click() {
    let dir = ScratchDir::unborn("ui-wire");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
        version: 1,
        nodes: {
            "/noise1": (kind: "tex.noise", params: {"width": 160, "height": 90}),
            "/level1": (kind: "tex.level", params: {"gamma": 2.0}, inputs: {"in": "/noise1"}),
            "/out": (kind: "tex.null", inputs: {"in": "/level1"}),
        },
    )"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"wait": 0.5}),
        json!({"method": "node.place", "params": {"nodes": {"/noise1": [0, 0], "/level1": [300, 0], "/out": [600, 0]}}}),
        json!({"method": "ui.frame", "params": {}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.click", "params": {"id": "wire./out.0", "button": "right"}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.click", "params": {"id": "wire.delete"}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.click", "params": {"id": "node./level1", "button": "right"}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.click", "params": {"id": "menu.replace"}}),
        json!({"wait": 0.1}),
        json!({"method": "ui.type", "params": {"text": "blur"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"wait": 0.2}),
        json!({"method": "ui.state", "params": {"positions": true}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    let net = engine.session().doc().snapshot();
    let out = net.node(net.resolve(&"/out".parse().unwrap()).unwrap()).unwrap();
    assert_eq!(out.inputs, vec![None], "the wire into /out is gone");
    let level = net.node(net.resolve(&"/level1".parse().unwrap()).unwrap()).unwrap();
    assert_eq!(level.kind, "tex.blur");
    assert!(level.inputs[0].is_some(), "the wire from /noise1 is kept");
    let state = reply(&replies, "ui.state", 0);
    assert_eq!(state["selection"], json!(["/level1"]));
    assert!(state["message"].as_str().unwrap().contains("not kept: param gamma"), "{state}");
    let history = engine
        .session()
        .doc()
        .with_history(|h| h.entries().iter().map(|e| e.label.clone()).collect::<Vec<_>>());
    assert_eq!(history, ["move 3 nodes", "disconnect /out:0", "replace /level1 with tex.blur"]);
    assert_eq!(state["positions"]["/level1"], json!([300.0, 0.0]), "the new node took the old one's place");
    engine.shutdown();
}

/// On Windows egui hands Shift+Delete over as a cut event without the key.
#[test]
fn shift_delete_as_a_cut_event_is_no_cut() {
    for (modifiers, disconnects) in [(egui::Modifiers::SHIFT, true), (egui::Modifiers::COMMAND, false)] {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            events: vec![egui::Event::ModifiersChanged(modifiers), egui::Event::Cut],
            ..Default::default()
        };
        ctx.begin_pass(raw);
        assert_eq!(ctx.input_mut(crate::editor::disconnect_pressed), disconnects);
        assert_eq!(ctx.input(|i| i.events.contains(&egui::Event::Cut)), !disconnects);
        ctx.end_pass().textures_delta.clear();
    }
}

/// Delete bridges the gap, Shift+Delete and the menu's second entry leave it open.
#[test]
fn delete_heals_the_wires_and_shift_delete_does_not() {
    let dir = ScratchDir::unborn("ui-delete-heal");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
        version: 1,
        nodes: {
            "/noise1": (kind: "tex.noise", params: {"width": 160, "height": 90}, pos: (0, 0)),
            "/level1": (kind: "tex.level", inputs: {"in": "/noise1"}, pos: (300, 0)),
            "/out": (kind: "tex.null", inputs: {"in": "/level1"}, pos: (600, 0)),
        },
    )"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let info = json!({"method": "node.info", "params": {"path": "/out"}});
    let undo = json!({"method": "ui.key", "params": {"key": "Z", "ctrl": true}});
    let wait = json!({"wait": 0.2});
    let click =
        |id: &str, button: &str| json!({"method": "ui.click", "params": {"id": id, "button": button}});
    let key = |shift: bool| json!({"method": "ui.key", "params": {"key": "Delete", "shift": shift}});
    let mut script = vec![json!({"wait": 0.5}), json!({"method": "ui.frame", "params": {}}), wait.clone()];
    for shift in [false, true] {
        script.extend([click("node./level1", "left"), wait.clone(), key(shift), wait.clone()]);
        script.extend([info.clone(), undo.clone(), wait.clone()]);
    }
    for entry in ["menu.delete", "menu.delete_disconnect"] {
        script.extend([click("node./level1", "right"), wait.clone(), click(entry, "left"), wait.clone()]);
        script.extend([info.clone(), undo.clone(), wait.clone()]);
    }
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (at, source) in [json!("/noise1"), Json::Null, json!("/noise1"), Json::Null].iter().enumerate() {
        assert_eq!(&reply(&replies, "node.info", at)["inputs"][0]["from"], source, "{at}");
    }
    engine.shutdown();
}

#[test]
fn bind_and_unbind_through_the_param_panel() {
    let dir = ScratchDir::unborn("ui-bind");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.click", "params": {"id": "node./level1"}}),
        json!({"method": "ui.click", "params": {"id": "param./level1.brightness.bind"}}),
        json!({"method": "ui.click", "params": {"id": "bind.0"}}),
        json!({"wait": 0.2}),
        json!({"method": "node.info", "params": {"path": "/level1"}}),
        json!({"method": "ui.click", "params": {"id": "param./level1.brightness.bind"}}),
        json!({"method": "ui.click", "params": {"id": "bind.unbind.brightness"}}),
        json!({"method": "node.info", "params": {"path": "/level1"}}),
        // Dragging the constant's output wire onto a param binds it.
        json!({"method": "ui.drag", "params": {"from": {"id": "port.out./c.0"}, "to": {"id": "param./level1.gamma"}}}),
        json!({"wait": 0.2}),
        json!({"method": "node.info", "params": {"path": "/level1"}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    let bound = reply(&replies, "node.info", 0);
    assert_eq!(bound["binds"], json!([{"param": "brightness", "from": "/c"}]));
    assert_eq!(bound["status"]["bound"], json!({"brightness": 0.5}));
    assert_eq!(reply(&replies, "node.info", 1)["binds"], json!([]));
    assert_eq!(reply(&replies, "node.info", 2)["binds"], json!([{"param": "gamma", "from": "/c"}]));
    engine.shutdown();
}

#[test]
fn moving_nodes_is_undone_in_turn_with_edits() {
    let dir = ScratchDir::unborn("ui-move");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        json!({"method": "ui.drag", "params": {"from": {"id": "node./c"}, "to": {"x": 600, "y": 600}}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        // An edit after the move: the first undo takes the delete back (the node returns
        // where it was moved to), the second the move.
        json!({"method": "ui.click", "params": {"id": "node./c"}}),
        json!({"method": "ui.key", "params": {"key": "Delete"}}),
        json!({"method": "node.list", "params": {}}),
        json!({"method": "ui.key", "params": {"key": "Z", "ctrl": true}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        json!({"method": "ui.key", "params": {"key": "Z", "ctrl": true}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        json!({"method": "ui.key", "params": {"key": "Z", "ctrl": true, "shift": true}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    let pos = |n: usize| reply(&replies, "ui.state", n)["positions"]["/c"].clone();
    let (start, moved) = (pos(0), pos(1));
    assert_ne!(start, moved, "the drag moved the node");
    assert!(!reply(&replies, "node.list", 0).to_string().contains("\"/c\""), "deleted");
    assert_eq!(pos(2), moved, "the first undo brought the node back where it was");
    assert_eq!(pos(3), start, "the second undo moved the node back");
    assert_eq!(pos(4), moved, "redo moved it again");
    let history = engine
        .session()
        .doc()
        .with_history(|h| h.entries().iter().map(|e| e.label.clone()).collect::<Vec<_>>());
    assert_eq!(history, ["move /c", "delete /c"], "the whole drag is one entry");
    engine.shutdown();
}

#[test]
fn map_by_dragging_handles_zoom_and_open_the_window() {
    let dir = ScratchDir::unborn("ui-map");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(
        r#"(
            version: 1,
            nodes: {
                "/noise1": (kind: "tex.noise", params: {"width": 160, "height": 90}),
                "/m": (kind: "tex.mapper", params: {"fit": "stretch", "width": 480, "height": 270}, inputs: {"in": "/noise1"}),
                "/p": (kind: "out.projector", inputs: {"in": "/m"}),
            },
        )"#,
        &types,
    )
    .unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"method": "ui.select", "params": {"paths": ["/m"]}}),
        json!({"wait_for": "viewer.mesh"}),
        // A 3 x 3 mesh, its centre dragged onto the top right corner, the top left corner
        // dragged onto the middle of the left edge, then the mesh point nudged one projector
        // pixel right with the arrow key.
        json!({"method": "ui.click", "params": {"id": "viewer.mesh"}}),
        json!({"wait_for": "viewer.mesh.1"}),
        json!({"method": "ui.click", "params": {"id": "viewer.mesh.1"}}),
        json!({"wait_for": "viewer.mesh.1.1"}),
        json!({"method": "ui.drag", "params": {"from": {"id": "viewer.mesh.1.1"}, "to": {"id": "viewer.corner.1"}, "steps": 4}}),
        json!({"wait": 0.5}),
        json!({"method": "ui.drag", "params": {"from": {"id": "viewer.corner.0"}, "to": {"id": "viewer.mesh.0.1"}, "steps": 4}}),
        json!({"wait": 0.5}),
        json!({"method": "ui.click", "params": {"id": "viewer.mesh.1.1"}}),
        json!({"wait": 0.2}),
        json!({"method": "node.info", "params": {"path": "/m"}}),
        json!({"method": "ui.key", "params": {"key": "ArrowRight"}}),
        json!({"wait": 0.2}),
        json!({"method": "node.info", "params": {"path": "/m"}}),
        // Zooming out with the wheel brings the corners closer together.
        json!({"method": "ui.elements", "params": {"prefix": "viewer.corner."}}),
        json!({"method": "ui.scroll", "params": {"id": "viewer", "dy": -300}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.elements", "params": {"prefix": "viewer.corner."}}),
        // The window: the button goes away while it is open; here (headless) it is embedded.
        json!({"method": "ui.click", "params": {"id": "viewer.window"}}),
        json!({"wait": 0.5}),
        json!({"method": "ui.elements", "params": {"prefix": "viewer.window"}}),
        json!({"method": "ui.screenshot", "params": {}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    let param = |nth: usize, name: &str| {
        let info = reply(&replies, "node.info", nth);
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["value"].clone()
    };
    let mesh = |nth: usize| {
        penumbra_ops::mapping::Mesh::parse(param(nth, "warp").as_str().unwrap()).unwrap().unwrap()
    };
    let corner = param(1, "corner_tl");
    // Dragged half way down the left edge.
    assert!(
        corner[0].as_f64().unwrap().abs() < 0.02 && (corner[1].as_f64().unwrap() - 0.5).abs() < 0.05,
        "{corner}"
    );
    let (before, after) = (mesh(0), mesh(1));
    assert_eq!((after.cols(), after.rows()), (3, 3));
    let [dx, dy] = before.get(1, 1);
    assert!(dx > 0.2 && dy < -0.2, "{dx} {dy}");
    // The nudge is one pixel of the mapper's 480 wide picture.
    assert!((after.get(1, 1)[0] - dx - 1.0 / 480.0).abs() < 2e-5, "{:?}", after.get(1, 1));
    assert_eq!(reply(&replies, "node.info", 1)["status"]["error"], Json::Null);
    let width = |nth: usize| {
        let e = &reply(&replies, "ui.elements", nth)["elements"];
        let x = |i: usize| {
            e.as_array().unwrap().iter().find(|el| el["id"] == format!("viewer.corner.{i}")).unwrap()["rect"]
                [0]
            .as_f64()
            .unwrap()
        };
        x(1) - x(3)
    };
    let (before, after) = (width(0), width(1));
    assert!(after < before * 0.9, "zoom out: {before} -> {after}");
    assert_eq!(reply(&replies, "ui.elements", 2)["elements"], json!([]), "window open");
    engine.shutdown();
}

#[test]
fn draw_move_repeat_and_delete_shapes_in_the_viewer() {
    let dir = ScratchDir::unborn("ui-shapes");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(
        r#"(
            version: 1,
            nodes: {
                "/s": (kind: "tex.shapes", params: {"width": 320, "height": 180, "shapes": "window rect 0.1,0.1 0.1,0.1
# keep me
"}),
            },
        )"#,
        &types,
    )
    .unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"method": "ui.select", "params": {"paths": ["/s"]}}),
        json!({"wait_for": "viewer.shape.0"}),
        // Select the window and drag it by its middle onto its own bottom right corner.
        json!({"method": "ui.click", "params": {"id": "viewer.shape.0"}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.drag", "params": {"from": {"id": "viewer.shape.0"}, "to": {"id": "viewer.handle.2"}, "steps": 4}}),
        json!({"wait": 0.5}),
        json!({"method": "node.info", "params": {"path": "/s"}}),
        // The rect tool: a box from the window's top left to its bottom right corner.
        json!({"method": "ui.click", "params": {"id": "viewer.tool.rect"}}),
        json!({"method": "ui.drag", "params": {"from": {"id": "viewer.handle.0"}, "to": {"id": "viewer.handle.2"}, "steps": 4}}),
        json!({"wait": 0.5}),
        json!({"method": "node.info", "params": {"path": "/s"}}),
        // Three columns of it, then the spacing diamond dragged onto the original's top right.
        json!({"method": "ui.click", "params": {"id": "viewer.repeat.cols"}}),
        json!({"method": "ui.key", "params": {"key": "Backspace"}}),
        json!({"method": "ui.type", "params": {"text": "3"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"wait": 0.5}),
        json!({"method": "node.info", "params": {"path": "/s"}}),
        json!({"method": "ui.drag", "params": {"from": {"id": "viewer.spacing"}, "to": {"id": "viewer.shape.0"}, "steps": 4}}),
        json!({"wait": 0.5}),
        json!({"method": "node.info", "params": {"path": "/s"}}),
        json!({"method": "ui.screenshot", "params": {"file": dir.path().join("shapes.png").to_string_lossy()}}),
        // Delete the first window with the key, the pointer over the picture.
        json!({"method": "ui.click", "params": {"id": "viewer.shape.0"}}),
        json!({"method": "ui.key", "params": {"key": "Delete"}}),
        json!({"wait": 0.5}),
        json!({"method": "node.info", "params": {"path": "/s"}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(
        engine.clone(),
        &script.join(
            "
",
        ),
        &options,
    )
    .unwrap();
    let text = |nth: usize| {
        let info = reply(&replies, "node.info", nth);
        let p = info["params"].as_array().unwrap().iter().find(|p| p["name"] == "shapes").unwrap();
        p["value"].as_str().unwrap().to_string()
    };
    let shapes = |nth: usize| penumbra_ops::shapes::parse(&text(nth)).unwrap();
    let bounds = |nth: usize, i: usize| shapes(nth)[i].geom.bounds();
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01);
    assert!(near(bounds(0, 0), [0.15, 0.15, 0.1, 0.1]), "moved by half its size: {:?}", bounds(0, 0));
    assert!(text(0).contains("# keep me"), "{}", text(0));
    assert_eq!(shapes(1).len(), 2);
    assert!(near(bounds(1, 1), bounds(1, 0)), "drawn over the first: {:?}", bounds(1, 1));
    assert_eq!(shapes(1)[1].tag, "window", "a new shape takes the tag of the last selected");
    let repeat = |nth: usize| shapes(nth)[1].repeat.unwrap();
    assert_eq!((repeat(2).cols, repeat(2).rows), (3, 1));
    // The last copy's centre now lies on the first's centre: no spacing left.
    assert!(repeat(3).step[0].abs() < 0.01, "{:?}", repeat(3));
    assert_eq!(shapes(4).len(), 1);
    assert!(text(4).contains("# keep me"));
    engine.shutdown();
}

/// The name field follows the node's name while it does not have the focus: after an undo of a
/// rename, focusing the field and leaving it renames nothing.
#[test]
fn the_name_field_follows_an_undone_rename() {
    let dir = ScratchDir::unborn("ui-rename");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"method": "ui.select", "params": {"paths": ["/level1"]}}),
        json!({"wait_for": "param.name"}),
        json!({"method": "ui.click", "params": {"id": "param.name"}}),
        json!({"method": "ui.key", "params": {"key": "A", "ctrl": true}}),
        json!({"method": "ui.type", "params": {"text": "renamed"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"wait": 0.3}),
        json!({"method": "node.info", "params": {"path": "/renamed"}}),
        json!({"method": "ui.click", "params": {"id": "button.undo"}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.click", "params": {"id": "param.name"}}),
        json!({"wait": 0.2}),
        json!({"method": "ui.key", "params": {"key": "Escape"}}),
        json!({"wait": 0.3}),
        json!({"method": "node.info", "params": {"path": "/level1"}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(
        engine.clone(),
        &script.join(
            "
",
        ),
        &options,
    )
    .unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    reply(&replies, "node.info", 0);
    reply(&replies, "node.info", 1);
    engine.shutdown();
}

/// The trace button cooks the source, reads it back and traces it off the UI thread; the
/// shapes arrive as one edit, and the status bar says what was traced.
#[test]
fn the_trace_button_writes_the_outlines() {
    let dir = ScratchDir::unborn("ui-trace");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse("(version: 1, nodes: {})", &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let create = |path: &str, kind: &str, params: Json| json!({"method": "node.create", "params": {"path": path, "kind": kind, "params": params}});
    let script = [
        create("/mask", "tex.constant", json!({"color": [1, 1, 1, 1], "width": 64, "height": 36})),
        create("/s", "tex.shapes", json!({"width": 64, "height": 36})),
        json!({"method": "ui.select", "params": {"paths": ["/s"]}}),
        json!({"wait_for": "param.trace_from"}),
        json!({"method": "ui.click", "params": {"id": "param.trace_from"}}),
        json!({"method": "ui.type", "params": {"text": "mask"}}),
        json!({"method": "ui.key", "params": {"key": "Enter"}}),
        json!({"method": "ui.click", "params": {"id": "param.trace"}}),
        json!({"wait": 3.0}),
        json!({"method": "node.info", "params": {"path": "/s"}}),
        json!({"method": "history.list", "params": {"limit": 10}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(
        engine.clone(),
        &script.join(
            "
",
        ),
        &options,
    )
    .unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(400).collect::<String>());
    }
    let info = reply(&replies, "node.info", 0);
    let shapes = info["params"].as_array().unwrap().iter().find(|p| p["name"] == "shapes").unwrap();
    let text = shapes["value"].as_str().unwrap();
    let traced = penumbra_ops::shapes::parse(text).unwrap();
    assert_eq!(traced.len(), 1, "the whole picture is one outline: {text}");
    assert_eq!(traced[0].tag, "trace");
    let history = reply(&replies, "history.list", 0).to_string();
    assert!(history.contains("trace /mask"), "{history}");
    engine.shutdown();
}

#[test]
fn any_node_opens_in_the_viewer_window() {
    let dir = ScratchDir::unborn("ui-window");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"method": "ui.select", "params": {"paths": ["/noise1"]}}),
        json!({"wait": 1.0}),
        json!({"method": "ui.click", "params": {"id": "viewer.window"}}),
        json!({"wait": 0.5}),
        // The window stays on the noise while the selection moves on.
        json!({"method": "ui.select", "params": {"paths": ["/c"]}}),
        json!({"wait": 0.5}),
        json!({"method": "ui.elements", "params": {"prefix": "viewer.window"}}),
        json!({"method": "cook.status", "params": {}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1400.0, 900.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    assert_eq!(reply(&replies, "ui.elements", 0)["elements"], json!([]), "the button hides while it is open");
    engine.shutdown();
}

/// The aspect (width over height) of the picture inside the viewer's picture area, from the
/// `nth` `ui.elements` reply listing it.
fn viewer_aspect(replies: &[(String, Json)], nth: usize) -> f32 {
    let elements = reply(replies, "ui.elements", nth)["elements"].as_array().unwrap();
    let viewer = elements.iter().find(|e| e["id"] == "viewer").expect("the viewer is on screen");
    let [w, h] = [2, 3].map(|i| viewer["rect"][i].as_f64().unwrap() as f32 - 2.0 * crate::viewer::INSET);
    w / h
}

#[test]
fn the_viewer_follows_the_column_until_its_edge_is_dragged() {
    let dir = ScratchDir::unborn("ui-viewer");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let elements = json!({"method": "ui.elements", "params": {"prefix": "viewer"}});
    let script = [
        json!({"method": "ui.select", "params": {"paths": ["/noise1"]}}),
        // Opened small, then maximized: the viewer grows with the column.
        json!({"resize": [1800.0, 1100.0]}),
        json!({"wait": 0.3}),
        elements.clone(),
        // A drag of the edge sticks, through a resize too.
        json!({"method": "ui.drag", "params": {"from": {"id": "viewer.edge"}, "to": {"x": 1600, "y": 300}}}),
        json!({"wait": 0.3}),
        json!({"resize": [1500.0, 950.0]}),
        json!({"wait": 0.3}),
        elements.clone(),
        json!({"method": "ui.options", "params": {}}),
        // A double-click on the edge goes back to 16:9.
        json!({"method": "ui.click", "params": {"id": "viewer.edge", "double": true}}),
        json!({"wait": 0.3}),
        elements.clone(),
        json!({"method": "ui.options", "params": {}}),
        // So does the command, and a tiny window keeps the parameters in sight.
        json!({"method": "ui.options", "params": {"viewer_aspect": 4.0}}),
        json!({"method": "ui.options", "params": {"viewer_aspect": "auto"}}),
        json!({"resize": [1500.0, 400.0]}),
        json!({"wait": 0.3}),
        elements,
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [900.0, 600.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(
        engine.clone(),
        &script.join(
            "
",
        ),
        &options,
    )
    .unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(400).collect::<String>());
    }
    let wide = viewer_aspect(&replies, 0);
    assert!((wide - 16.0 / 9.0).abs() < 0.02, "16:9 after maximizing: {wide}");
    let dragged = viewer_aspect(&replies, 1);
    let kept =
        reply(&replies, "ui.options", 0)["viewer_aspect"].as_f64().expect("a number after the drag") as f32;
    assert!(kept < 1.5, "the drag made it taller: {kept}");
    assert!((dragged - kept).abs() < 0.02, "the dragged aspect holds at another size: {dragged} vs {kept}");
    let reset = viewer_aspect(&replies, 2);
    assert_eq!(reply(&replies, "ui.options", 1)["viewer_aspect"], "auto");
    assert!((reset - 16.0 / 9.0).abs() < 0.02, "16:9 after the double-click: {reset}");
    assert_eq!(reply(&replies, "ui.options", 2)["viewer_aspect"], json!(4.0));
    assert_eq!(reply(&replies, "ui.options", 3)["viewer_aspect"], "auto");
    let low = viewer_aspect(&replies, 3);
    assert!(low > 2.0, "in a low window the viewer is flatter, the parameters keep room: {low}");
    engine.shutdown();
    let layout = std::fs::read_to_string(dir.path().join(crate::layout::FILE_NAME)).unwrap();
    assert!(!layout.contains("viewer_aspect: Some"), "back to automatic: {layout}");
}

/// egui takes a press up to its interact radius beside the resize strip as a grab of the edge.
/// A drag from there resizes the viewer like one from the line itself, and the height has to
/// stay after the release. When the press arrives in the same frame as the first moves (a slow
/// frame), the pointer egui sees is already that far off the line.
#[test]
fn a_drag_grabbed_beside_the_viewer_edge_keeps_its_height() {
    // One headless run per engine: the first finds the edge, the second drags beside it in a
    // fresh project that lays out the same.
    let run = |name: &str, script: &[Json]| {
        let dir = ScratchDir::unborn(name);
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let content = penumbra_project::parse(PROJECT, &types).unwrap();
        let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
        let engine = Engine::start(session).unwrap();
        let options = headless::Options { size: [1400.0, 900.0], pixels_per_point: 1.0, software: true };
        let script: Vec<String> = script.iter().map(Json::to_string).collect();
        let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
        engine.shutdown();
        replies
    };
    let elements = json!({"method": "ui.elements", "params": {"prefix": "viewer"}});
    let first = run(
        "ui-viewer-edge",
        &[
            json!({"method": "ui.select", "params": {"paths": ["/noise1"]}}),
            json!({"wait": 0.3}),
            elements.clone(),
        ],
    );
    let edge = reply(&first, "ui.elements", 0)["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "viewer.edge")
        .expect("the viewer's edge is on screen")["rect"]
        .clone();
    let [x, y, w, h] = [0, 1, 2, 3].map(|i| edge[i].as_f64().unwrap());
    let (x, line) = (x + w / 2.0, y + h / 2.0);
    let second = run(
        "ui-viewer-grab",
        &[
            json!({"method": "ui.select", "params": {"paths": ["/noise1"]}}),
            json!({"wait": 0.3}),
            json!({"method": "ui.drag", "params": {"from": {"x": x, "y": line - 6.0}, "to": {"x": x, "y": line - 200.0}}}),
            json!({"wait": 0.3}),
            elements,
            json!({"method": "ui.options", "params": {}}),
        ],
    );
    let aspect = reply(&second, "ui.options", 0)["viewer_aspect"].clone();
    assert!(aspect.is_number(), "the dragged height is kept: {aspect}");
    let after = viewer_aspect(&second, 0);
    assert!(after < 1.5, "the viewer is taller after the drag: {after}");
}

#[test]
fn backward_wires_go_around_nodes() {
    use egui::{Rect, pos2};

    use crate::wires::{route_cost, wire_route};
    // A mapper below a projector, its output wired back up into the projector's input: the
    // case that used to swing below and cut through the mapper.
    let projector = Rect::from_min_max(pos2(170.0, 100.0), pos2(465.0, 195.0));
    let mapper = Rect::from_min_max(pos2(150.0, 290.0), pos2(452.0, 500.0));
    let nodes = [projector, mapper];
    let route = wire_route(pos2(452.0, 415.0), pos2(170.0, 167.0), mapper, projector, &nodes, 1.0);
    let clear = route_cost(&route, &[], 1.0);
    assert!(clear > 0.0);
    assert_eq!(route_cost(&route, &nodes, 1.0), clear, "the wire crosses no node");
    // Side by side there is no gap to snake through; it goes around.
    let right = mapper.translate(egui::vec2(400.0, 0.0));
    let left = Rect::from_min_max(pos2(150.0, 290.0), pos2(452.0, 400.0));
    let nodes = [left, right];
    let route = wire_route(pos2(right.max.x, 395.0), pos2(150.0, 330.0), right, left, &nodes, 1.0);
    assert_eq!(route_cost(&route, &nodes, 1.0), route_cost(&route, &[], 1.0));
}

#[test]
fn optimize_resolutions_from_the_helpers_window() {
    let dir = ScratchDir::unborn("ui-res");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
        version: 1,
        nodes: {
            "/noise1": (kind: "tex.noise", params: {"width": 160, "height": 90}),
            "/m": (kind: "tex.mapper", params: {"width": 320, "height": 180}, inputs: {"in": "/noise1"}),
            "/p": (kind: "out.projector", inputs: {"in": "/m"}),
        },
    )"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.click", "params": {"x": 30, "y": 820, "button": "right"}}),
        json!({"method": "ui.click", "params": {"id": "options.helpers"}}),
        json!({"wait_for": "helpers.res./noise1"}),
        json!({"method": "ui.elements", "params": {"prefix": "helpers.res."}}),
        json!({"method": "ui.click", "params": {"id": "helpers.overlay"}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.click", "params": {"id": "helpers.optimize"}}),
        json!({"wait": 0.5}),
        json!({"method": "node.info", "params": {"path": "/noise1"}}),
        json!({"method": "node.info", "params": {"path": "/m"}}),
        json!({"method": "ui.click", "params": {"id": "helpers.overlay"}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1400.0, 900.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    let listed: Vec<String> = reply(&replies, "ui.elements", 0)["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(listed, ["helpers.res./m", "helpers.res./noise1"], "from the projector upstream");
    let width = |nth: usize| {
        let info = reply(&replies, "node.info", nth);
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == "width").unwrap()["value"].clone()
    };
    // The projector's display is unknown headless: 1920 x 1080 assumed, so both grow to it.
    assert_eq!((width(0), width(1)), (json!(1920), json!(1920)));
    engine.shutdown();
}

#[test]
fn group_enter_and_dissolve_in_the_editor() {
    let dir = ScratchDir::unborn("ui-comp");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    engine.set_library(Some(dir.path().join("library")));
    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        json!({"method": "ui.click", "params": {"id": "canvas"}}),
        json!({"method": "ui.select", "params": {"paths": ["/noise1"]}}),
        json!({"method": "ui.key", "params": {"key": "G", "ctrl": true}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        // In with I, out with U.
        json!({"method": "ui.key", "params": {"key": "I"}}),
        json!({"method": "ui.state", "params": {}}),
        json!({"method": "ui.elements", "params": {"prefix": "node."}}),
        json!({"method": "ui.key", "params": {"key": "U"}}),
        json!({"method": "ui.state", "params": {}}),
        json!({"method": "ui.elements", "params": {"prefix": "port."}}),
        // The component's output feeds the level: the wire runs from its port.
        json!({"method": "node.info", "params": {"path": "/level1"}}),
        json!({"method": "ui.key", "params": {"key": "Z", "ctrl": true}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(400).collect::<String>());
    }
    let state = |n: usize| reply(&replies, "ui.state", n).clone();
    let before = state(0)["positions"]["/noise1"].clone();
    let grouped = state(1);
    assert_eq!(grouped["selection"], json!(["/group1"]), "{grouped}");
    assert_eq!(grouped["positions"]["/group1/noise1"], before, "the node kept its place inside");
    assert_eq!(state(2)["level"], "/group1");
    let inside = reply(&replies, "ui.elements", 0).to_string();
    assert!(inside.contains("node./group1/noise1") && !inside.contains("node./c\""), "{inside}");
    assert_eq!(state(3)["level"], "/");
    assert_eq!(state(3)["selection"], json!(["/group1"]), "coming out selects the component");
    let ports = reply(&replies, "ui.elements", 1).to_string();
    assert!(ports.contains("port.out./group1.0"), "{ports}");
    let level = reply(&replies, "node.info", 0);
    assert_eq!(level["inputs"][0]["from"], "/group1/noise1_out", "{level}");
    assert_eq!(state(4)["positions"]["/noise1"], before, "undo brings the node back in place");
    engine.shutdown();
}

#[test]
fn copy_and_paste_with_the_keyboard() {
    let dir = ScratchDir::unborn("ui-paste");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.select", "params": {"paths": ["/noise1", "/level1"]}}),
        // Keys go to the pane under the pointer.
        json!({"method": "ui.scroll", "params": {"x": 200, "y": 500, "dy": 0}}),
        json!({"method": "ui.key", "params": {"key": "C", "ctrl": true}}),
        json!({"method": "ui.scroll", "params": {"x": 300, "y": 600, "dy": 0}}),
        json!({"method": "ui.key", "params": {"key": "V", "ctrl": true}}),
        json!({"method": "node.info", "params": {"path": "/level2"}}),
        json!({"method": "ui.state", "params": {"positions": true}}),
        // Cut takes them away again, one undo step brings them back.
        json!({"method": "ui.key", "params": {"key": "X", "ctrl": true}}),
        json!({"method": "node.list", "params": {}}),
        json!({"method": "ui.key", "params": {"key": "Z", "ctrl": true}}),
        json!({"method": "node.list", "params": {}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    // noise1 becomes noise2, level1 level2, wired to the copy.
    let info = reply(&replies, "node.info", 0);
    assert_eq!(info["inputs"][0]["from"], "/noise2", "{info}");
    let state = reply(&replies, "ui.state", 0);
    let pos = |p: &str| {
        let v = &state["positions"][p];
        (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
    };
    let (o, c) = ((pos("/noise1"), pos("/level1")), (pos("/noise2"), pos("/level2")));
    // The copies keep the originals' arrangement, moved.
    assert!(((c.1.0 - c.0.0) - (o.1.0 - o.0.0)).abs() < 0.01, "{state}");
    assert!(((c.1.1 - c.0.1) - (o.1.1 - o.0.1)).abs() < 0.01, "{state}");
    assert_ne!(c.0, o.0, "{state}");
    assert_eq!(state["selection"], json!(["/level2", "/noise2"]), "{state}");
    let listed = |n: usize| reply(&replies, "node.list", n).to_string();
    assert!(!listed(0).contains("/level2"), "cut: {}", listed(0));
    assert!(listed(1).contains("/level2"), "undone: {}", listed(1));
    engine.shutdown();
}

#[test]
fn table_cells_show_four_significant_digits() {
    let shown = |cell: &str| crate::editor::format_cell(cell).into_owned();
    assert_eq!(shown("-0.3703629227445994"), "-0.3704");
    assert_eq!(shown("0.00012345678"), "0.0001235");
    assert_eq!(shown("1234.56789"), "1235");
    assert_eq!(shown("123456.789"), "123457");
    assert_eq!(shown("9.99996"), "10");
    assert_eq!(shown("1.23456789e-12"), "1.235e-12");
    assert_eq!(shown("-0"), "0");
    // Short numbers, whole numbers and text stay as they are.
    for same in ["0.5", "0", "0.000", "1234567", "box", "x", "nan", "inf", "", "1.5 m"] {
        assert_eq!(shown(same), same);
    }
}

/// Every file in `dir` with its bytes, for comparing a folder before and after a run.
fn folder_bytes(dir: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                out.insert(path.strip_prefix(dir).unwrap().to_path_buf(), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

/// A session that writes nothing by itself (a headless run without `--save`) leaves the
/// project folder as it found it: no project file, no layout, no state snapshot at closing.
/// `project.save` still writes the project file, and nothing else.
#[test]
fn a_run_without_autosave_leaves_the_project_folder_alone() {
    let dir = ScratchDir::unborn("ui-no-autosave");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    // The project file as it exists before the run.
    drop(Session::open(dir.path(), types.clone(), &content).unwrap());
    let before = folder_bytes(dir.path());
    assert_eq!(before.len(), 1, "{:?}", before.keys());

    let script = |save: bool| {
        let mut lines = vec![
            json!({"method": "node.set", "params": {"path": "/c", "params": {"value0": 0.75}}}),
            // A locked node makes a state snapshot due at closing.
            json!({"method": "node.lock", "params": {"path": "/noise1", "locked": true}}),
            json!({"method": "ui.options", "params": {"chan_bars": false}}),
            json!({"wait": 1.5}),
        ];
        if save {
            lines.push(json!({"method": "project.save", "params": {}}));
        }
        lines.iter().map(Json::to_string).collect::<Vec<_>>().join("\n")
    };
    let options = headless::Options { size: [800.0, 600.0], pixels_per_point: 1.0, software: true };
    for save in [false, true] {
        let session = Arc::new(Session::open(dir.path(), types.clone(), &content).unwrap());
        session.set_autosave(false);
        let engine = Engine::start(session).unwrap();
        let replies = headless::run(engine.clone(), &script(save), &options).unwrap();
        for (m, r) in &replies {
            assert_eq!(r["ok"], true, "{m}: {r}");
        }
        engine.shutdown();
        let after = folder_bytes(dir.path());
        if save {
            assert_eq!(
                after.keys().collect::<Vec<_>>(),
                before.keys().collect::<Vec<_>>(),
                "only the project file"
            );
            let text = String::from_utf8_lossy(&after[std::path::Path::new(penumbra_project::FILE_NAME)])
                .into_owned();
            assert!(text.contains("0.75"), "project.save wrote the edit: {text}");
        } else {
            assert_eq!(after, before, "byte for byte as before");
        }
    }
}

/// A project file written when `tex.shader` had four inputs opens with its wires where they
/// were, and a node shows every input up to the highest one wired or read by its shader, and
/// one more.
#[test]
fn a_shader_node_shows_the_inputs_it_reads_and_one_more() {
    let dir = ScratchDir::unborn("ui-shader-inputs");
    std::fs::create_dir_all(dir.path()).unwrap();
    let four = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return textureLoad(in0, vec2i(0), 0) \
        + textureLoad(in1, vec2i(0), 0) + textureLoad(in2, vec2i(0), 0) + textureLoad(in3, vec2i(0), 0); }";
    let five =
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return textureLoad(in5, vec2i(0), 0); }";
    let none = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(v.uv, 0.0, 1.0); }";
    for (file, text) in [("four.wgsl", four), ("five.wgsl", five), ("none.wgsl", none)] {
        std::fs::write(dir.path().join(file), text).unwrap();
    }
    let project = r#"(
        version: 2,
        nodes: {
            "/n": (kind: "tex.noise", params: {"width": 64, "height": 36}, pos: [0.0, 0.0]),
            "/four": (kind: "tex.shader", params: {"file": "four.wgsl"}, inputs: {"in0": "n", "in1": "n", "in2": "n", "in3": "n"}, pos: [200.0, 0.0]),
            "/five": (kind: "tex.shader", params: {"file": "five.wgsl"}, inputs: {"in0": "n"}, pos: [400.0, 0.0]),
            "/none": (kind: "tex.shader", params: {"file": "none.wgsl", "resolution": "custom", "width": 64, "height": 36}, pos: [600.0, 0.0]),
        },
    )"#;
    std::fs::write(dir.path().join(penumbra_project::FILE_NAME), project).unwrap();
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let session = Arc::new(Session::open(dir.path(), types, &penumbra_project::Content::default()).unwrap());
    assert_eq!(session.status(std::time::Instant::now()).file_error, None);
    let engine = Engine::start(session).unwrap();
    let mut script = Vec::new();
    for path in ["/four", "/five", "/none"] {
        script.push(json!({"method": "node.watch", "params": {"path": path}}));
    }
    script.push(json!({"wait": 2.0}));
    for path in ["/four", "/five", "/none"] {
        script.push(json!({"method": "node.info", "params": {"path": path}}));
    }
    for path in ["/four", "/five", "/none"] {
        script.push(json!({"method": "ui.elements", "params": {"prefix": format!("port.in.{path}.")}}));
    }
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    engine.shutdown();

    let names = |info: &Json| -> Vec<(String, Json)> {
        info["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| (i["name"].as_str().unwrap().to_string(), i["from"].clone()))
            .collect()
    };
    let four = names(reply(&replies, "node.info", 0));
    let wired: Vec<(String, Json)> = (0..4).map(|i| (format!("in{i}"), json!("/n"))).collect();
    assert_eq!(four[..4], wired[..], "the old file's wires: {four:?}");
    assert_eq!(four.len(), 5, "in0 to in3 wired and read, in4 free: {four:?}");
    let five = names(reply(&replies, "node.info", 1));
    assert_eq!(five.len(), 7, "in5 read though not wired, in6 free: {five:?}");
    assert_eq!(names(reply(&replies, "node.info", 2)).len(), 1, "reads nothing: in0 only");
    let ports = |n: usize| reply(&replies, "ui.elements", n)["elements"].as_array().unwrap().len();
    assert_eq!([ports(0), ports(1), ports(2)], [5, 7, 1], "the editor shows what node.info lists");
}

#[test]
fn changes_that_cannot_be_saved_are_asked_about_before_another_project_opens() {
    let dir = ScratchDir::unborn("ui-unsaved");
    let other = ScratchDir::new("ui-unsaved-other").unwrap();
    std::fs::write(other.path().join("project.ron"), "(version: 2, nodes: {})").unwrap();
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let engine = Engine::start(Arc::new(Session::open(dir.path(), types, &content).unwrap())).unwrap();
    let recent = dir.path().join("recent.json");
    penumbra_engine::projects::remember(&recent, other.path()).unwrap();
    engine.set_recent_file(Some(recent));
    // Every write of the project file fails, as on a full disk.
    std::fs::create_dir(dir.path().join(penumbra_project::TEMP_NAME)).unwrap();
    let shot = std::env::var_os("PENUMBRA_KEEP_SHOTS")
        .map_or_else(|| dir.path().to_path_buf(), std::path::PathBuf::from)
        .join("unsaved.png");
    let call = |method: &str, params: Json| json!({"method": method, "params": params}).to_string();
    let click = |id: &str| call("ui.click", json!({"id": id}));
    let wait = || json!({"wait": 1.0}).to_string();
    let script = [
        wait(),
        call("node.create", json!({"path": "/work", "kind": "chan.constant"})),
        click("button.project"),
        click("project.recent.0"),
        wait(),
        call("ui.elements", json!({"prefix": "unsaved."})),
        call("ui.screenshot", json!({"file": shot.display().to_string()})),
        click("unsaved.cancel"),
        wait(),
        call("ui.elements", json!({"prefix": "unsaved."})),
        call("node.info", json!({"path": "/work"})),
        click("button.project"),
        click("project.recent.0"),
        wait(),
        click("unsaved.discard"),
        wait(),
        call("node.list", json!({})),
    ];
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    let ids = |nth: usize| {
        let list = reply(&replies, "ui.elements", nth)["elements"].as_array().cloned().unwrap_or_default();
        list.iter().filter_map(|e| e["id"].as_str().map(str::to_string)).collect::<Vec<_>>()
    };
    assert_eq!(ids(0).len(), 3, "{:?}", ids(0));
    assert!(ids(1).is_empty(), "cancelled: {:?}", ids(1));
    reply(&replies, "node.info", 0);
    assert_eq!(reply(&replies, "node.list", 0)["nodes"], json!([]), "the other project is open");
    assert!(penumbra_engine::projects::same_dir(engine.session().dir(), other.path()));
}

/// A new project in a folder that does not exist yet: by its name alone.
#[test]
fn a_new_project_makes_its_folder() {
    let dir = ScratchDir::new("ui-new").unwrap();
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let first = dir.path().join("first");
    let engine = Engine::start(Arc::new(Session::open(&first, types, &content).unwrap())).unwrap();
    let shot = std::env::var_os("PENUMBRA_KEEP_SHOTS")
        .map_or_else(|| dir.path().to_path_buf(), std::path::PathBuf::from)
        .join("new-project.png");
    let call = |method: &str, params: Json| json!({"method": method, "params": params}).to_string();
    let click = |id: &str| call("ui.click", json!({"id": id}));
    let wait = || json!({"wait": 0.5}).to_string();
    let says = || call("ui.elements", json!({"prefix": "new.says"}));
    let script = [
        wait(),
        click("button.project"),
        click("project.new"),
        wait(),
        call("ui.type", json!({"text": "first"})),
        wait(),
        says(),
        click("new.cancel"),
        wait(),
        says(),
        click("button.project"),
        click("project.new"),
        wait(),
        call("ui.type", json!({"text": "second"})),
        wait(),
        says(),
        call("ui.screenshot", json!({"file": shot.display().to_string()})),
        call("ui.key", json!({"key": "Enter"})),
        json!({"wait": 2.0}).to_string(),
        says(),
        call("node.list", json!({})),
    ];
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    let text = |nth: usize| {
        reply(&replies, "ui.elements", nth)["elements"][0]["label"].as_str().unwrap_or_default().to_string()
    };
    assert!(text(0).ends_with("is a project already."), "{}", text(0));
    assert_eq!(text(1), "", "cancelled");
    assert!(text(2).starts_with("Makes "), "{}", text(2));
    assert_eq!(text(3), "", "closed once it opens");
    assert_eq!(reply(&replies, "node.list", 0)["nodes"], json!([]));
    let second = dir.path().join("second");
    assert!(second.join("project.ron").is_file());
    assert!(penumbra_engine::projects::same_dir(engine.session().dir(), &second));
}

#[test]
fn the_window_closes_only_with_the_changes_saved() {
    let dir = ScratchDir::unborn("ui-close-unsaved");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let engine = Engine::start(Arc::new(Session::open(dir.path(), types, &content).unwrap())).unwrap();
    let mut menu = crate::projects::ProjectMenu::default();
    let blocked = dir.path().join(penumbra_project::TEMP_NAME);
    std::fs::create_dir(&blocked).unwrap();
    assert!(menu.may_close(&engine), "nothing to lose");
    let set = penumbra_graph::Op::Set {
        param: "/c.value0".parse().unwrap(),
        value: penumbra_core::Value::Float(0.75),
    };
    let now = std::time::Instant::now();
    engine.session().edit(penumbra_project::Actor::User, &[set], None, "", now).unwrap();
    assert!(!menu.may_close(&engine));
    std::fs::remove_dir(&blocked).unwrap();
    assert!(menu.may_close(&engine));
    assert!(std::fs::read_to_string(dir.path().join("project.ron")).unwrap().contains("0.75"));
}

/// The add dialog keeps its place and size from tab to tab, also where the largest tab does not
/// fit below and beside the pointer.
#[test]
fn the_add_dialog_stays_put_from_tab_to_tab() {
    let dir = ScratchDir::unborn("ui-add-size");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let engine = Engine::start(Arc::new(Session::open(dir.path(), types, &content).unwrap())).unwrap();
    let shots = std::env::var_os("PENUMBRA_KEEP_SHOTS")
        .map_or_else(|| dir.path().to_path_buf(), std::path::PathBuf::from);
    let tabs = ["tex", "chan", "table", "geo", "out", "mapping", "simulations", "library"];
    let call = |method: &str, params: Json| json!({"method": method, "params": params}).to_string();
    let mut script =
        vec![json!({"wait": 1.0}).to_string(), call("ui.click", json!({"x": 500, "y": 700, "double": true}))];
    for tab in tabs {
        script.push(call("ui.click", json!({"id": format!("add.tab.{tab}")})));
        script.push(json!({"wait": 0.3}).to_string());
        script.push(call("ui.elements", json!({"prefix": "add.tab.tex"})));
        script.push(call("ui.elements", json!({"prefix": "add.close"})));
        let file = shots.join(format!("add-{tab}.png")).display().to_string();
        script.push(call("ui.screenshot", json!({"file": file})));
    }
    let options = headless::Options { size: [1920.0, 1000.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine, &script.join("\n"), &options).unwrap();
    let place = |nth: usize| reply(&replies, "ui.elements", nth)["elements"][0]["rect"].clone();
    let first = (place(0), place(1));
    assert!(!first.0.is_null() && !first.1.is_null(), "{first:?}");
    for (i, tab) in tabs.iter().enumerate() {
        assert_eq!((place(2 * i), place(2 * i + 1)), first, "{tab}");
    }
}

/// A press on an empty part of the add dialog stays in the dialog: it does not pick up the wire
/// of a port that lies behind it.
#[test]
fn a_port_behind_the_add_dialog_does_not_take_the_press() {
    let call = |method: &str, params: Json| json!({"method": method, "params": params}).to_string();
    let run = |script: &[String]| {
        let dir = ScratchDir::unborn("ui-add-covers");
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let content = penumbra_project::parse(PROJECT, &types).unwrap();
        let engine = Engine::start(Arc::new(Session::open(dir.path(), types, &content).unwrap())).unwrap();
        let options = headless::Options { size: [1600.0, 1000.0], pixels_per_point: 1.0, software: true };
        headless::run(engine, &script.join("\n"), &options).unwrap()
    };
    let port = "port.in./level1.0";
    let mut script = vec![
        json!({"wait": 1.0}).to_string(),
        call("ui.drag", json!({"from": {"id": "node./level1"}, "to": {"x": 600, "y": 500}})),
        call("ui.elements", json!({"prefix": port})),
    ];
    let found = run(&script);
    let rect = reply(&found, "ui.elements", 0)["elements"][0]["rect"].clone();
    let at = |i: usize| rect[i].as_f64().unwrap() + rect[i + 2].as_f64().unwrap() / 2.0;
    let (x, y) = (at(0), at(1));
    // The port ends up right of the search field, where the dialog's top row is empty.
    script.push(call("ui.click", json!({"x": x - 400.0, "y": y - 16.0, "double": true})));
    script.push(json!({"wait": 0.3}).to_string());
    script.push(call("ui.elements", json!({"prefix": "add.filter"})));
    script.push(call("ui.elements", json!({"prefix": "add.close"})));
    script.push(call("ui.drag", json!({"from": {"x": x, "y": y}, "to": {"x": x + 60.0, "y": y}})));
    script.push(call("node.info", json!({"path": "/level1"})));
    script.push(call("ui.elements", json!({"prefix": "add.close"})));
    // The same drag without the dialog in front does pull the wire off.
    script.push(call("ui.key", json!({"key": "Escape"})));
    script.push(call("ui.drag", json!({"from": {"x": x, "y": y}, "to": {"x": x - 60.0, "y": y + 90.0}})));
    script.push(call("node.info", json!({"path": "/level1"})));
    let replies = run(&script);
    let edge = |nth: usize, i: usize| {
        reply(&replies, "ui.elements", nth)["elements"][0]["rect"][i].as_f64().unwrap()
    };
    assert!(edge(1, 0) + edge(1, 2) < x - 10.0 && x + 10.0 < edge(2, 0), "the port is behind the gap");
    let source = |nth: usize| reply(&replies, "node.info", nth)["inputs"][0]["from"].clone();
    assert_eq!(source(0), "/noise1", "{}", reply(&replies, "node.info", 0));
    assert!(!edge(3, 0).is_nan(), "the dialog is still open");
    assert_ne!(source(1), "/noise1");
}

/// The details of a type show once the pointer has been on it for a while, and go with it.
#[test]
fn a_pointer_that_stays_on_a_type_shows_its_details() {
    let dir = ScratchDir::unborn("ui-add-detail");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let engine = Engine::start(Arc::new(Session::open(dir.path(), types, &content).unwrap())).unwrap();
    let call = |method: &str, params: Json| json!({"method": method, "params": params}).to_string();
    let wait = |seconds: f64| json!({"wait": seconds}).to_string();
    let detail = || call("ui.elements", json!({"prefix": "add.detail"}));
    let script = [
        wait(1.0),
        call("ui.click", json!({"x": 100, "y": 60, "double": true})),
        call("ui.click", json!({"id": "add.tab.tex"})),
        call("ui.hover", json!({"id": "add.tex.composite"})),
        wait(0.5),
        detail(),
        // The two seconds are egui's, which pass slower than the clock's where frames take long.
        json!({"wait_for": "add.detail", "timeout": 120}).to_string(),
        detail(),
        call("ui.hover", json!({"id": "add.tex.blur"})),
        wait(0.5),
        detail(),
    ];
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine, &script.join("\n"), &options).unwrap();
    let label = |nth: usize| reply(&replies, "ui.elements", nth)["elements"][0]["label"].clone();
    assert_eq!(label(0), Json::Null, "not at once");
    assert_eq!(label(1), "tex.composite");
    assert_eq!(label(2), Json::Null, "the next one waits as well");
}

/// Two blurs selected together: a drag reaches both and is one undo step, a binding too; nodes of
/// different kinds show no params.
#[test]
fn what_is_set_with_several_nodes_selected_goes_to_all() {
    let dir = ScratchDir::unborn("ui-several");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let project = r#"(
    version: 1,
    nodes: {
        "/noise1": (kind: "tex.noise", params: {"width": 160, "height": 90}),
        "/level1": (kind: "tex.level", params: {"opacity": 0.9}, inputs: {"in": "/noise1"}),
        "/level2": (kind: "tex.level", params: {"opacity": 0.4}, inputs: {"in": "/noise1"}),
        "/c": (kind: "chan.constant", params: {"value0": 0.5}),
    },
)"#;
    let content = penumbra_project::parse(project, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let shot =
        std::env::var("PENUMBRA_SHOT").unwrap_or_else(|_| dir.path().join("s.png").display().to_string());
    let info = |p: &str| json!({"method": "node.info", "params": {"path": p}});
    let script = [
        json!({"wait": 1.0}),
        json!({"method": "ui.select", "params": {"paths": ["/level1", "/level2"]}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.elements", "params": {"prefix": "param./level1.opacity.differs"}}),
        json!({"method": "ui.screenshot", "params": {"file": shot}}),
        json!({"method": "ui.drag", "params": {"from": {"id": "param./level1.opacity.1"}, "to": {"id": "param./level1.opacity.0"}}}),
        info("/level1"),
        info("/level2"),
        json!({"method": "ui.elements", "params": {"prefix": "param./level1.opacity.differs"}}),
        json!({"method": "ui.click", "params": {"id": "button.undo"}}),
        info("/level1"),
        info("/level2"),
        json!({"method": "ui.select", "params": {"paths": ["/level1", "/noise1"]}}),
        json!({"wait": 0.3}),
        json!({"method": "ui.elements", "params": {"prefix": "param."}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine, &script.join("\n"), &options).unwrap();
    let opacity = |nth: usize| {
        let info = reply(&replies, "node.info", nth);
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == "opacity").unwrap()["value"]
            .as_f64()
            .unwrap()
    };
    let elements = |nth: usize| reply(&replies, "ui.elements", nth)["elements"].as_array().unwrap().len();
    assert_eq!(elements(0), 1, "the values differ");
    assert!(opacity(0) != 0.9, "the drag changed the first");
    assert_eq!(opacity(0), opacity(1), "and the second with it");
    assert_eq!(elements(1), 0, "now they are the same");
    assert_eq!((opacity(2), opacity(3)), (0.9, 0.4), "one undo brings both back");
    assert_eq!(elements(2), 0, "no params for nodes of different kinds");
}

#[test]
fn agent_edits_show_their_drawn_icons_in_changes_and_top_bar() {
    let dir = ScratchDir::unborn("ui-agents");
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(PROJECT, &types).unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    let engine = Engine::start(session).unwrap();
    let shot = std::env::var("PENUMBRA_SHOT")
        .unwrap_or_else(|_| dir.path().join("agents.png").display().to_string());
    let now = std::time::Instant::now();
    // Seed one user edit, then edits from each known agent plus an unnamed agent.
    let set_user = penumbra_graph::Op::Set {
        param: penumbra_core::ParamPath::parse("/c.value0").unwrap(),
        value: penumbra_core::Value::Float(0.25),
    };
    engine
        .session()
        .edit(
            penumbra_project::Actor::User,
            &[set_user],
            None,
            "Set speed",
            now - std::time::Duration::from_secs(10),
        )
        .unwrap();

    let script = [
        json!({"method": "node.create", "agent": "claude-code", "params": {"path": "/a_claude", "kind": "tex.noise"}}),
        json!({"method": "node.create", "agent": "codex-mcp-client", "params": {"path": "/a_codex", "kind": "tex.level"}}),
        json!({"method": "node.create", "agent": "antigravity", "params": {"path": "/a_ag", "kind": "chan.lfo"}}),
        json!({"method": "node.create", "agent": "opencode", "params": {"path": "/a_oc", "kind": "chan.constant"}}),
        json!({"method": "node.create", "params": {"path": "/a_gen", "kind": "chan.constant"}}),
        json!({"method": "edit.begin", "agent": "codex", "params": {"label": "Edit shader"}}),
        json!({"wait": 0.3}),
        json!({"method": "history.list", "params": {"limit": 10}}),
        json!({"method": "ui.elements", "params": {"prefix": "history."}}),
        json!({"method": "ui.screenshot", "params": {"file": shot}}),
        json!({"method": "edit.end", "params": {}}),
    ];
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1200.0, 800.0], pixels_per_point: 2.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    let entries = reply(&replies, "history.list", 0)["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 6, "{entries:?}");
    let agents: Vec<Option<&str>> = entries.iter().map(|e| e.get("agent").and_then(Json::as_str)).collect();
    assert_eq!(
        agents,
        [Some("generic"), Some("open_code"), Some("antigravity"), Some("codex"), Some("claude"), None]
    );
    let rows = reply(&replies, "ui.elements", 0)["elements"].as_array().unwrap();
    assert_eq!(rows.len(), 6, "all 6 change rows rendered: {rows:?}");
    engine.shutdown();
}

/// A mapper (480 x 270) and a shapes node, for the viewer's frame.
pub(crate) fn framed_engine(name: &str) -> (ScratchDir, Arc<Engine>) {
    let dir = ScratchDir::unborn(name);
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let content = penumbra_project::parse(
        r#"(
            version: 1,
            nodes: {
                "/noise1": (kind: "tex.noise", params: {"width": 160, "height": 90}),
                "/m": (kind: "tex.mapper", params: {"fit": "stretch", "width": 480, "height": 270}, inputs: {"in": "/noise1"}),
                "/s": (kind: "tex.shapes", params: {"width": 320, "height": 180, "shapes": "window rect 0.1,0.1 0.2,0.2 repeat 2x1 0.3,0.3
door poly 0.5,0.5 0.7,0.5 0.7,0.9
"}),
            },
        )"#,
        &types,
    )
    .unwrap();
    let session = Arc::new(Session::open(dir.path(), types, &content).unwrap());
    (dir, Engine::start(session).unwrap())
}

/// Runs `script` with the right column 420 points wide.
pub(crate) fn run_framed(engine: &Arc<Engine>, script: &[Json]) -> Vec<(String, Json)> {
    let script: Vec<String> = script.iter().map(Json::to_string).collect();
    let options = headless::Options { size: [1400.0, 900.0], pixels_per_point: 1.0, software: true };
    let replies = headless::run(engine.clone(), &script.join("\n"), &options).unwrap();
    for (m, r) in &replies {
        eprintln!("{m}: {}", r.to_string().chars().take(300).collect::<String>());
    }
    replies
}

/// The element `id` in the `nth` `ui.elements` reply.
pub(crate) fn element(replies: &[(String, Json)], nth: usize, id: &str) -> Option<Json> {
    let all = reply(replies, "ui.elements", nth)["elements"].as_array().unwrap();
    all.iter().find(|e| e["id"] == id).cloned()
}

pub(crate) fn rect_of(replies: &[(String, Json)], nth: usize, id: &str) -> egui::Rect {
    let e = element(replies, nth, id).unwrap_or_else(|| panic!("no {id} in reply {nth}"));
    let [x, y, w, h] = [0, 1, 2, 3].map(|i| e["rect"][i].as_f64().unwrap() as f32);
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
}

/// In a column of 420 points the title row stays one row, whatever is selected or said leaves
/// the picture where it is, and the outputs are a dropdown.
#[test]
fn the_viewers_frame_keeps_its_places() {
    let (_dir, engine) = framed_engine("ui-frame");
    let elements = json!({"method": "ui.elements", "params": {"prefix": ""}});
    let replies = run_framed(
        &engine,
        &[
            json!({"method": "ui.select", "params": {"paths": ["/s"]}}),
            json!({"wait_for": "viewer.shape.0"}),
            elements.clone(),
            json!({"method": "ui.click", "params": {"id": "viewer.shape.0"}}),
            json!({"wait": 0.3}),
            elements.clone(),
            json!({"method": "ui.click", "params": {"id": "viewer.tool.poly"}}),
            json!({"wait": 0.3}),
            elements.clone(),
            json!({"method": "ui.click", "params": {"id": "viewer.output"}}),
            json!({"wait_for": "viewer.output.1"}),
            json!({"method": "ui.click", "params": {"id": "viewer.output.1"}}),
            json!({"wait": 0.3}),
            elements.clone(),
            // The table output has no picture to edit: it shows without the editor's parts.
            json!({"method": "ui.view", "params": {"path": "/s", "output": "table"}}),
            json!({"wait": 0.3}),
            elements,
        ],
    );
    for nth in 0..4 {
        let title = rect_of(&replies, nth, "section.viewer");
        for id in ["viewer.output", "viewer.pin", "viewer.window"] {
            let r = rect_of(&replies, nth, id);
            assert!((r.center().y - title.center().y).abs() < 4.0, "{id} {r} is in the title's row {title}");
            assert!(r.left() > title.right() && r.right() <= 1400.0, "{id} {r}");
        }
        assert_eq!(rect_of(&replies, nth, "viewer"), rect_of(&replies, 0, "viewer"), "reply {nth}");
        for id in ["viewer.tool.poly", "viewer.zoom", "viewer.pick", "viewer.delete"] {
            let r = rect_of(&replies, nth, id);
            assert!(!r.intersects(rect_of(&replies, nth, "viewer")), "{id} {r} is beside the picture");
        }
    }
    let label = |nth: usize, id: &str| element(&replies, nth, id).unwrap()["label"].clone();
    assert!(element(&replies, 0, "viewer.output.1").is_none(), "the outputs show once the list is open");
    assert_eq!(label(0, "viewer.output"), "mask");
    assert_eq!(label(3, "viewer.output"), "sdf");
    assert_eq!(label(1, "viewer.pick"), "1 window rect");
    assert!(
        element(&replies, 0, "viewer.size.w").is_none() && element(&replies, 1, "viewer.size.w").is_some()
    );
    assert!(element(&replies, 4, "viewer.tool.poly").is_none(), "no tools beside a table");
    assert!(rect_of(&replies, 4, "viewer").width() > rect_of(&replies, 0, "viewer").width());
    engine.shutdown();
}

/// The right button opens the menu when it is released within 4 points of where it went down,
/// and pans the picture beyond that.
#[test]
fn a_right_click_opens_the_menu_and_a_right_drag_pans() {
    let (_dir, engine) = framed_engine("ui-frame-menu-first");
    let elements = json!({"method": "ui.elements", "params": {"prefix": "viewer"}});
    let first = run_framed(
        &engine,
        &[
            json!({"method": "ui.select", "params": {"paths": ["/m"]}}),
            json!({"wait_for": "viewer.corner.1"}),
            elements.clone(),
        ],
    );
    engine.shutdown();
    let corner = rect_of(&first, 0, "viewer.corner.1").center();
    let (_dir, engine) = framed_engine("ui-frame-menu");
    let drag = |by: f32| {
        json!({"method": "ui.drag", "params": {"from": {"x": corner.x, "y": corner.y},
            "to": {"x": corner.x - by, "y": corner.y}, "steps": 4, "button": "right"}})
    };
    let replies = run_framed(
        &engine,
        &[
            json!({"method": "ui.select", "params": {"paths": ["/m"]}}),
            json!({"wait_for": "viewer.corner.1"}),
            drag(3.0),
            json!({"wait": 0.3}),
            elements.clone(),
            json!({"method": "ui.click", "params": {"id": "viewer.menu.grid"}}),
            json!({"wait": 0.3}),
            elements.clone(),
            json!({"method": "node.info", "params": {"path": "/m"}}),
            drag(30.0),
            json!({"wait": 0.3}),
            elements.clone(),
        ],
    );
    assert!(element(&replies, 0, "viewer.menu.reset").is_some(), "3 points are a click");
    assert_eq!(rect_of(&replies, 0, "viewer.corner.1").center(), corner, "and no pan");
    assert_eq!(element(&replies, 0, "viewer.pick").unwrap()["label"], "top right", "selected by it");
    assert!(element(&replies, 1, "viewer.menu.reset").is_none(), "closed by choosing");
    let info = reply(&replies, "node.info", 0);
    let pattern = info["params"].as_array().unwrap().iter().find(|p| p["name"] == "pattern").unwrap();
    assert_eq!(pattern["value"], true, "the menu's grid switches the param");
    assert!(element(&replies, 2, "viewer.menu.reset").is_none(), "30 points are a pan");
    let panned = rect_of(&replies, 2, "viewer.corner.1").center();
    assert!((panned.x - corner.x + 30.0).abs() < 0.5, "{corner} -> {panned}");
    engine.shutdown();
}

/// The numbers of the selected handle and of the selected shape write what a drag in the picture
/// writes, and dragging a number is one undo step.
#[test]
fn the_numbers_under_the_picture_edit_what_is_selected() {
    let (_dir, engine) = framed_engine("ui-frame-numbers");
    let typed = |id: &str, text: &str| {
        [
            json!({"method": "ui.click", "params": {"id": id}}),
            json!({"method": "ui.key", "params": {"key": "A", "ctrl": true}}),
            json!({"method": "ui.type", "params": {"text": text}}),
            json!({"method": "ui.key", "params": {"key": "Enter"}}),
            json!({"wait": 0.3}),
        ]
    };
    let elements = json!({"method": "ui.elements", "params": {"prefix": "viewer"}});
    let info = |path: &str| json!({"method": "node.info", "params": {"path": path}});
    let mut script = vec![
        json!({"method": "ui.select", "params": {"paths": ["/m"]}}),
        json!({"wait_for": "viewer.corner.0"}),
        json!({"method": "ui.click", "params": {"id": "viewer.corner.0"}}),
        json!({"wait": 0.2}),
    ];
    script.extend(typed("viewer.x", "48"));
    script.extend(typed("viewer.y", "27"));
    script.extend([info("/m"), elements.clone()]);
    script.extend([
        json!({"method": "ui.drag", "params": {"from": {"id": "viewer.x"}, "to": {"id": "viewer.y"}, "steps": 5}}),
        json!({"wait": 0.3}),
        info("/m"),
        json!({"method": "ui.click", "params": {"id": "button.undo"}}),
        json!({"wait": 0.3}),
        info("/m"),
        json!({"method": "ui.select", "params": {"paths": ["/s"]}}),
        json!({"wait_for": "viewer.shape.1"}),
        json!({"method": "ui.click", "params": {"id": "viewer.shape.0"}}),
        json!({"wait": 0.2}),
    ]);
    script.extend(typed("viewer.size.w", "96"));
    script.extend(typed("viewer.every.x", "128"));
    // The polygon through the dropdown.
    script.extend([
        json!({"method": "ui.click", "params": {"id": "viewer.pick"}}),
        json!({"wait_for": "viewer.pick.1"}),
        json!({"method": "ui.click", "params": {"id": "viewer.pick.1"}}),
        json!({"wait": 0.3}),
    ]);
    script.extend(typed("viewer.size.h", "36"));
    script.extend([info("/s"), elements]);
    let replies = run_framed(&engine, &script);
    let param = |nth: usize, name: &str| {
        let info = reply(&replies, "node.info", nth);
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["value"].clone()
    };
    assert_eq!(param(0, "corner_tl"), json!([0.1, 0.1]), "48 of 480 and 27 of 270 pixels");
    let (viewer, corner) = (rect_of(&replies, 0, "viewer"), rect_of(&replies, 0, "viewer.corner.0").center());
    let picture = viewer.shrink(crate::viewer::INSET);
    assert!(
        (corner.x - picture.left() - 0.1 * picture.width()).abs() < 1.0,
        "the handle went there: {corner}"
    );
    let dragged = param(1, "corner_tl");
    assert!(dragged[0].as_f64().unwrap() > 0.15 && dragged[1] == json!(0.1), "{dragged}");
    assert_eq!(param(2, "corner_tl"), json!([0.1, 0.1]), "the whole drag is one step");
    let text = param(3, "shapes").as_str().unwrap().to_string();
    let shapes = penumbra_ops::shapes::parse(&text).unwrap();
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
    assert!(near(shapes[0].geom.bounds(), [0.1, 0.1, 0.3, 0.2]), "{text}");
    assert!((shapes[0].repeat.unwrap().step[0] - 0.4).abs() < 1e-4, "{text}");
    assert!(near(shapes[1].geom.bounds(), [0.5, 0.5, 0.2, 0.2]), "a polygon scales with its box: {text}");
    engine.shutdown();
}
