//! The tempo by hand: keys tapped into a `chan.tap_tempo` that nothing shows, and the tapped tempo
//! after a crash in show mode.

use serde_json::json;

use super::{Fixture, eventually};

/// Channel `name` of `/t`.
fn read(r: &crate::Registry, name: &str) -> f64 {
    let read = r.dispatch("chan.read", &json!({"path": "/t"}));
    read["result"]["channels"]
        .as_array()
        .and_then(|c| c.iter().find(|c| c["name"] == name))
        .map_or(-1.0, |c| c["value"].as_f64().unwrap_or(-1.0))
}

#[test]
fn a_tapped_tempo_comes_from_a_key_and_outlasts_a_crash_in_show_mode() {
    let f = Fixture::new("tap_tempo");
    let data = f._dir.join("data");
    let show_file = data.join(crate::show::FILE);
    let kept = data.join(crate::show_values::FILE);
    f.engine.set_show_file(Some(show_file.clone()));
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/keys", "kind": "chan.keyboard_in", "params": {"keys": "space"}},
            {"op": "create", "path": "/t", "kind": "chan.tap_tempo", "params": {"bpm": 90.0}},
        ]}),
    );
    f.call("node.bind", json!({"param": "/t.tap", "from": "/keys", "channel": "key_space"}));
    eventually("the windows to pass keys on", || f.engine.keyboard().wanted());
    f.call("cook.stepping", json!({"on": true}));
    f.call("cook.step", json!({}));
    // A tap every 30 frames, let go within the frame. Nothing reads the node meanwhile.
    for _ in 0..5 {
        f.call("keyboard.press", json!({"key": "space"}));
        for _ in 0..30 {
            f.call("cook.step", json!({}));
        }
    }
    let bpm = read(&f.registry, "bpm");
    assert!((bpm - 120.0).abs() < 1e-6, "{bpm}");
    eventually("autosave", || f.file().contains("key_space"));
    f.call("show.lock", json!({}));
    f.call("cook.stepping", json!({"on": false}));
    eventually("the tempo kept", || {
        std::fs::read_to_string(&kept).is_ok_and(|text| text.contains("chan.tap_tempo"))
    });
    f.engine.shutdown();

    let types = std::sync::Arc::new(penumbra_ops::builtin_types().unwrap());
    let session =
        penumbra_project::Session::open(f._dir.path(), types, &penumbra_project::content::Content::default())
            .unwrap();
    let e = crate::Engine::start(std::sync::Arc::new(session)).unwrap();
    assert!(e.set_show_file(Some(show_file)));
    let r = crate::engine_registry(&e);
    eventually("the tapped tempo is back", || (read(&r, "bpm") - bpm).abs() < 1e-6);
    e.shutdown();
}

#[test]
fn a_press_by_command_taps_without_history() {
    let f = Fixture::new("tap_tempo_press");
    f.call("node.create", json!({"path": "/t", "kind": "chan.tap_tempo", "params": {"bpm": 90.0}}));
    f.call("node.create", json!({"path": "/b", "kind": "chan.button"}));
    eventually("autosave", || f.file().contains("chan.button"));
    let entries = || f.call("history.list", json!({}))["entries"].as_array().map_or(0, Vec::len);
    let (before, file) = (entries(), f.file());
    f.call("cook.stepping", json!({"on": true}));
    f.call("cook.step", json!({}));
    for _ in 0..4 {
        let r = f.call("chan.press", json!({"path": "/t"}));
        assert_eq!((&r["button"], &r["held"]), (&json!("tap"), &json!(false)), "{r}");
        f.call("cook.step", json!({"frames": 30}));
    }
    let bpm = read(&f.registry, "bpm");
    assert!((bpm - 120.0).abs() < 1e-6, "{bpm}");
    // Later than a pause, so the press below starts a new count and moves the beat.
    f.call("cook.step", json!({"frames": 200}));
    assert!(read(&f.registry, "bar") > 0.1);
    // Down and not let go: it counts at once.
    f.call("chan.press", json!({"path": "/t", "button": "downbeat", "down": true}));
    f.call("cook.step", json!({}));
    assert!(read(&f.registry, "bar") < 1e-6, "{}", read(&f.registry, "bar"));
    let info = f.call("node.info", json!({"path": "/t"}));
    let want = json!({"tap": {"held": false, "presses": 4}, "downbeat": {"held": true, "presses": 1}});
    assert_eq!(info["button"], want, "{info}");
    assert_eq!((entries(), f.file()), (before, file), "no history, nothing to save");

    assert!(f.fail("chan.press", json!({"path": "/t", "button": "x"})).contains("tap, downbeat"));
    assert!(f.fail("chan.press", json!({"path": "/b", "button": "tap"})).contains("one button"));
    // Show mode leaves the buttons alive.
    f.call("show.lock", json!({}));
    assert_eq!(f.call("chan.press", json!({"path": "/t"}))["presses"], 5);
}
