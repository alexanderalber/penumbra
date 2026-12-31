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
