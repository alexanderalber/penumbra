//! MIDI end to end, with bytes injected as a device would send them (`midi.inject`), so no
//! device is needed.

use std::time::Duration;

use serde_json::json;

use super::{Fixture, eventually};

fn inject(f: &Fixture, bytes: &[u8]) {
    f.call("midi.inject", json!({"device": "Test Pads", "bytes": bytes}));
}

fn value(f: &Fixture, path: &str, name: &str) -> Option<f64> {
    let read = f.call("chan.read", json!({"path": path}));
    read["channels"].as_array()?.iter().find(|c| c["name"] == name)?["value"].as_f64()
}

#[test]
fn controls_become_channels_learn_binds_them_and_the_clock_is_a_tempo() {
    let f = Fixture::new("midi_in");
    f.call("node.create", json!({"path": "/in", "kind": "chan.midi_in", "params": {"device": "test pads"}}));
    inject(&f, &[0xB0, 7, 127, 0x99, 36, 64, 0xE0, 0, 64]);
    eventually("the controls as channels", || value(&f, "/in", "cc_1_7") == Some(1.0));
    assert_eq!(value(&f, "/in", "note_10_36"), Some(1.0));
    assert!((value(&f, "/in", "note_10_36_vel").unwrap_or(0.0) - 64.0 / 127.0).abs() < 1e-9);
    assert_eq!(value(&f, "/in", "bend_1"), Some(0.0));

    // A tap shorter than a frame shows for one frame.
    inject(&f, &[0x89, 36, 0]);
    eventually("the pad let go", || value(&f, "/in", "note_10_36") == Some(0.0));
    f.call("node.watch", json!({"path": "/in"}));
    inject(&f, &[0x99, 36, 100, 0x89, 36, 0]);
    let mut saw = false;
    for _ in 0..100 {
        saw |= value(&f, "/in", "note_10_36") == Some(1.0);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(saw, "the tap was lost");
    eventually("down again after the tap", || value(&f, "/in", "note_10_36") == Some(0.0));

    // Learn: the next control moved binds the param.
    f.call("node.create", json!({"path": "/m", "kind": "chan.math", "params": {"op": "multiply", "b": 1}}));
    f.call("osc.learn", json!({"param": "/m.b"}));
    std::thread::sleep(Duration::from_millis(50));
    inject(&f, &[0xB0, 21, 32]);
    let mut learned = json!(null);
    eventually("the learn to end", || {
        learned = f.call("osc.status", json!({}))["learned"].clone();
        learned.is_object()
    });
    assert_eq!(learned["channels"], json!(["cc_1_21"]), "{learned}");
    assert_eq!(learned["from"], "/in", "{learned}");

    // Driver timestamps keep a 125 BPM clock independent of the test thread's scheduling.
    inject(&f, &[0xFA]);
    for i in 0..60 {
        f.engine.midi().inject("Test Pads", &[0xF8], Some(i * 20_000));
    }
    eventually("the MIDI clock as channels", || {
        value(&f, "/in", "bpm").is_some_and(|bpm| (bpm - 125.0).abs() < 0.5)
    });
    let bpm = value(&f, "/in", "bpm").unwrap_or(0.0);
    assert!((bpm - 125.0).abs() < 0.5, "{bpm}");
    assert_eq!(value(&f, "/in", "playing"), Some(1.0));
    // No message says the clocks fell silent: the node still notices.
    eventually("silent clocks stop playing", || {
        value(&f, "/in", "playing") == Some(0.0) && value(&f, "/in", "clock") == Some(0.0)
    });
    // A stop does too, while the clocks go on.
    inject(&f, &[0xFA]);
    for i in 0..30 {
        f.engine.midi().inject("Test Pads", &[0xF8], Some(10_000_000 + i * 20_000));
    }
    eventually("clocks again", || value(&f, "/in", "playing") == Some(1.0));
    inject(&f, &[0xFC, 0xF8]);
    eventually("the stop heard", || value(&f, "/in", "playing") == Some(0.0));
    let status = f.call("midi.status", json!({}));
    let input = &status["inputs"][0];
    assert_eq!(
        (input["name"].as_str(), input["injected"].as_bool()),
        (Some("Test Pads"), Some(true)),
        "{status}"
    );
}

#[test]
fn a_controller_back_under_another_name_takes_over() {
    let f = Fixture::new("midi_renamed");
    let midi = f.engine.midi();
    f.call("node.create", json!({"path": "/in", "kind": "chan.midi_in", "params": {"device": "test pad"}}));
    f.call("node.watch", json!({"path": "/in"}));
    let warning = || {
        f.call("node.info", json!({"path": "/in"}))["status"]["warning"].as_str().unwrap_or("").to_string()
    };
    // Clocks at 100 BPM, then two faders.
    for i in 0..30 {
        midi.inject("Test Pad 1", &[0xF8], Some(i * 25_000));
    }
    midi.inject("Test Pad 1", &[0xB0, 7, 127, 0xB0, 8, 127], None);
    eventually("the first device", || value(&f, "/in", "cc_1_8") == Some(1.0));
    eventually("its clock", || value(&f, "/in", "bpm").is_some_and(|b| (b - 100.0).abs() < 0.5));
    midi.unplug("Test Pad 1");
    eventually("the warning", || warning().contains("Test Pad 1 is unplugged"));
    assert_eq!(value(&f, "/in", "cc_1_7"), Some(1.0));

    // The same controller under another name: what it moves counts, the rest is held, and every
    // channel stays in its place.
    midi.inject("Test Pad 2", &[0xB0, 7, 0], None);
    eventually("the fader moved on the second name", || value(&f, "/in", "cc_1_7") == Some(0.0));
    assert_eq!(value(&f, "/in", "cc_1_8"), Some(1.0));
    let read = f.call("chan.read", json!({"path": "/in"}));
    assert_eq!(
        (&read["channels"][0]["name"], &read["channels"][1]["name"]),
        (&json!("cc_1_7"), &json!("cc_1_8"))
    );
    assert!(!warning().contains("both make"), "{}", warning());
    // Its clock counts once the old one is silent.
    std::thread::sleep(Duration::from_millis(600));
    for i in 0..30 {
        midi.inject("Test Pad 2", &[0xF8], Some(i * 20_000));
    }
    eventually("the second clock", || value(&f, "/in", "bpm").is_some_and(|b| (b - 125.0).abs() < 0.5));

    // Unplugged too: the value that moved last is held, not the first device's.
    midi.unplug("Test Pad 2");
    eventually("the second warning", || warning().contains("Test Pad 2 is unplugged"));
    assert_eq!(value(&f, "/in", "cc_1_7"), Some(0.0));

    // Both there: the first is kept, with a warning.
    midi.inject("Test Pad 2", &[0xB0, 7, 64], None);
    midi.inject("Test Pad 1", &[0xB0, 7, 32], None);
    eventually("the clash", || warning().contains("Test Pad 2 and Test Pad 1 both make `cc_1_7`"));
    assert_eq!(value(&f, "/in", "cc_1_7"), Some(32.0 / 127.0));
}

#[test]
fn unplugging_a_second_controller_changes_nothing() {
    let f = Fixture::new("midi_second");
    let midi = f.engine.midi();
    f.call("node.create", json!({"path": "/in", "kind": "chan.midi_in", "params": {"device": "test pad"}}));
    f.call("node.watch", json!({"path": "/in"}));
    let warning = || {
        f.call("node.info", json!({"path": "/in"}))["status"]["warning"].as_str().unwrap_or("").to_string()
    };
    // The first controller lets a note go, then the second one holds it. The first one counts.
    midi.inject("Test Pad 1", &[0x90, 36, 100], None);
    eventually("the note held", || value(&f, "/in", "note_1_36") == Some(1.0));
    midi.inject("Test Pad 1", &[0x80, 36, 0], None);
    eventually("the note let go", || value(&f, "/in", "note_1_36") == Some(0.0));
    midi.inject("Test Pad 2", &[0x90, 36, 50, 0xB0, 9, 127], None);
    eventually("the second controller", || value(&f, "/in", "cc_1_9") == Some(1.0));
    assert_eq!(value(&f, "/in", "note_1_36"), Some(0.0));

    // Unplugged, the second one cannot let the note go any more: it must not go on now.
    midi.unplug("Test Pad 2");
    eventually("the warning", || warning().contains("Test Pad 2 is unplugged"));
    assert_eq!(value(&f, "/in", "note_1_36"), Some(0.0), "the released note came back");
    assert_eq!(value(&f, "/in", "note_1_36_vel"), Some(100.0 / 127.0));
    // What only the second one makes is held.
    assert_eq!(value(&f, "/in", "cc_1_9"), Some(1.0));
    // The first one goes too: still nothing changes.
    midi.unplug("Test Pad 1");
    eventually("both warnings", || warning().contains("Test Pad 1 is unplugged"));
    assert_eq!(value(&f, "/in", "note_1_36"), Some(0.0));

    // The second one is back and holds the note while the first one is gone: it counts.
    midi.inject("Test Pad 2", &[0x90, 36, 50], None);
    eventually("the note on the second", || value(&f, "/in", "note_1_36") == Some(1.0));
    midi.inject("Test Pad 2", &[0x80, 36, 0], None);
    eventually("and its release", || value(&f, "/in", "note_1_36") == Some(0.0));
}

#[test]
fn a_missing_device_says_which_there_are() {
    if let Some(e) = penumbra_midi::hub::list().error {
        eprintln!("skipping missing MIDI device test: {e}");
        return;
    }
    let f = Fixture::new("midi_missing");
    f.call(
        "node.create",
        json!({"path": "/in", "kind": "chan.midi_in", "params": {"device": "no such device 123"}}),
    );
    f.call("node.create", json!({"path": "/out", "kind": "out.midi", "params": {"device": ""}}));
    f.call("node.watch", json!({"path": "/in"}));
    f.call("node.watch", json!({"path": "/out"}));
    let error = |path: &str| {
        f.call("node.info", json!({"path": path}))["status"]["error"].as_str().unwrap_or("").to_string()
    };
    eventually("an error on the input", || error("/in").contains("no MIDI input"));
    eventually("an error on the output", || error("/out").contains("name the device"));
}

#[test]
fn midi_out_sends_what_changed_and_everything_when_opened_anew() {
    let f = Fixture::new("midi_out");
    f.engine.midi().capture("Test Out");
    f.call("node.create", json!({"path": "/in", "kind": "chan.midi_in", "params": {"device": "test pads"}}));
    f.call("node.create", json!({"path": "/out", "kind": "out.midi", "params": {"device": "test out"}}));
    f.call("node.connect", json!({"from": "/in", "to": "/out"}));
    f.call("node.watch", json!({"path": "/out"}));
    inject(&f, &[0xB0, 7, 127, 0x90, 36, 100]);
    let mut sent: Vec<Vec<u8>> = Vec::new();
    eventually("the controls sent back", || {
        sent.extend(f.engine.midi().captured("Test Out"));
        sent.len() >= 2
    });
    // The pad's velocity channel sends nothing; its note goes with its velocity.
    assert_eq!(sent, vec![vec![0xB0, 7, 127], vec![0x90, 36, 100]]);
    // Nothing changed: nothing more. A change: only that.
    std::thread::sleep(Duration::from_millis(200));
    inject(&f, &[0xB0, 7, 0]);
    let mut more: Vec<Vec<u8>> = Vec::new();
    eventually("the change sent", || {
        more.extend(f.engine.midi().captured("Test Out"));
        !more.is_empty()
    });
    assert_eq!(more, vec![vec![0xB0, 7, 0]]);
}

/// A note whose channel is gone from the input goes off: renamed, sent on another MIDI channel, or
/// unwired. A fader stays where it is.
#[test]
fn midi_out_lets_go_of_a_note_whose_channel_is_gone() {
    let f = Fixture::new("midi_out_gone");
    f.engine.midi().capture("Test Out");
    let channel = |name: &str| {
        f.call("node.create", json!({"path": format!("/{name}"), "kind": "chan.constant", "params": {"name0": name, "value0": 1}}));
    };
    channel("note_36");
    f.call("node.create", json!({"path": "/out", "kind": "out.midi", "params": {"device": "test out"}}));
    f.call("node.connect", json!({"from": "/note_36", "to": "/out"}));
    f.call("node.watch", json!({"path": "/out"}));
    let sent = |what: &str, want: &[[u8; 3]]| {
        let mut got: Vec<Vec<u8>> = Vec::new();
        eventually(what, || {
            got.extend(f.engine.midi().captured("Test Out"));
            got.len() >= want.len()
        });
        assert_eq!(got, want, "{what}");
    };
    sent("the note on", &[[0x90, 36, 127]]);
    f.call("node.set", json!({"path": "/note_36", "params": {"name0": "note_40"}}));
    sent("another note", &[[0x90, 40, 127], [0x90, 36, 0]]);
    f.call("node.set", json!({"path": "/out", "params": {"channel": 2}}));
    sent("the note on another MIDI channel", &[[0x91, 40, 127], [0x90, 40, 0]]);
    f.call("node.set", json!({"path": "/note_36", "params": {"name0": "cc_7"}}));
    sent("a fader for the note", &[[0xB1, 7, 127], [0x91, 40, 0]]);
    f.call("node.set", json!({"path": "/note_36", "params": {"name0": "note_50"}}));
    sent("a note for the fader, which stays", &[[0x91, 50, 127]]);
    f.call("node.disconnect", json!({"to": "/out", "input": 0}));
    sent("the wire pulled", &[[0x91, 50, 0]]);
    std::thread::sleep(Duration::from_millis(200));
    sent("nothing more", &[]);
}

/// Two nodes hold the same note: it goes off with the second one that lets go.
#[test]
fn midi_out_leaves_a_note_on_that_another_node_holds() {
    let f = Fixture::new("midi_out_shared");
    f.engine.midi().capture("Test Out");
    for n in ["1", "2"] {
        f.call("node.create", json!({"path": format!("/c{n}"), "kind": "chan.constant", "params": {"name0": "note_36", "value0": 1}}));
        f.call(
            "node.create",
            json!({"path": format!("/out{n}"), "kind": "out.midi", "params": {"device": "test out"}}),
        );
        f.call("node.connect", json!({"from": format!("/c{n}"), "to": format!("/out{n}")}));
        f.call("node.watch", json!({"path": format!("/out{n}")}));
    }
    let mut got: Vec<Vec<u8>> = Vec::new();
    eventually("both notes on", || {
        got.extend(f.engine.midi().captured("Test Out"));
        got.len() >= 2
    });
    assert_eq!(got, [[0x90, 36, 127]; 2]);
    // The next message tells that the one before was dealt with.
    let renamed = |node: &str, name: &str, want: &[[u8; 3]]| {
        f.call("node.set", json!({"path": node, "params": {"name0": name}}));
        let mut got: Vec<Vec<u8>> = Vec::new();
        eventually(name, || {
            got.extend(f.engine.midi().captured("Test Out"));
            got.len() >= want.len()
        });
        std::thread::sleep(Duration::from_millis(200));
        got.extend(f.engine.midi().captured("Test Out"));
        assert_eq!(got, want, "{name}");
    };
    renamed("/c1", "note_40", &[[0x90, 40, 127]]);
    renamed("/c2", "note_41", &[[0x90, 41, 127], [0x90, 36, 0]]);
    // A node that is deleted holds nothing up.
    renamed("/c1", "note_41", &[[0x90, 41, 127], [0x90, 40, 0]]);
    f.call("node.delete", json!({"path": "/out1"}));
    renamed("/c2", "note_42", &[[0x90, 42, 127], [0x90, 41, 0]]);
}

/// A tempo wired into an `out.midi` with `clock` is enough: start on a first beat, then clocks at
/// the tempo. The stop comes with every way the clock can end.
#[test]
fn midi_out_sends_the_clock_of_a_tempo() {
    let f = Fixture::new("midi_clock_out");
    f.engine.midi().capture("Test Drums");
    f.call("node.create", json!({"path": "/tempo", "kind": "chan.tap_tempo", "params": {"bpm": 240}}));
    f.call("node.create", json!({"path": "/out", "kind": "out.midi", "params": {"device": "test drums"}}));
    f.call("node.connect", json!({"from": "/tempo", "to": "/out"}));
    let warning = |path: &str| {
        f.call("node.info", json!({"path": path}))["status"]["warning"].as_str().unwrap_or("").to_string()
    };
    let bytes = || f.engine.midi().captured("Test Drums").concat();
    std::thread::sleep(Duration::from_millis(200));
    assert!(bytes().is_empty(), "off by default");

    // Runs until `end` made the clock stop; one start, on a clock, and one stop.
    let run = |what: &str, end: &dyn Fn()| {
        let mut got = Vec::new();
        eventually(what, || {
            got.extend(bytes());
            got.contains(&0xFA) && got.last() == Some(&0xF8)
        });
        end();
        eventually(what, || {
            got.extend(bytes());
            got.last() == Some(&0xFC)
        });
        std::thread::sleep(Duration::from_millis(150));
        got.extend(bytes());
        let count = |b: u8| got.iter().filter(|x| **x == b).count();
        assert_eq!((count(0xFA), count(0xFC), got.last()), (1, 1, Some(&0xFC)), "{what}: {got:x?}");
        assert_eq!(count(0xF8) + 2, got.len(), "{what}: {got:x?}");
        let start = got.iter().position(|b| *b == 0xFA).unwrap();
        assert_eq!(got[start + 1], 0xF8, "{what}");
    };
    let set = |params: serde_json::Value| {
        f.call("node.set", json!({"path": "/out", "params": params}));
    };
    set(json!({"clock": true}));
    run("switched off", &|| set(json!({"clock": false})));
    assert_eq!(warning("/out").matches("clock").count(), 0, "{}", warning("/out"));
    set(json!({"clock": true}));
    run("the show paused", &|| f.engine.play(false));
    f.engine.play(true);
    run("the wire pulled", &|| {
        f.call("node.disconnect", json!({"to": "/out", "input": 0}));
    });
    f.call("node.connect", json!({"from": "/tempo", "to": "/out"}));
    run("stepping", &|| {
        f.call("cook.stepping", json!({"on": true}));
    });
    f.call("cook.stepping", json!({"on": false}));
    run("the node deleted", &|| {
        f.call("node.delete", json!({"path": "/out"}));
    });
}

#[test]
fn midi_out_says_why_no_clock_goes_out() {
    let f = Fixture::new("midi_clock_why");
    f.engine.midi().capture("Test Drums");
    let chan = |name: &str, value: f64| {
        f.call("node.create", json!({"path": format!("/{name}"), "kind": "chan.constant", "params": {"name0": name, "value0": value}}));
    };
    chan("level", 1.0);
    chan("bpm", 120.0);
    for n in ["1", "2"] {
        f.call(
            "node.create",
            json!({"path": format!("/out{n}"), "kind": "out.midi", "params": {"device": "test drums"}}),
        );
        f.call("node.connect", json!({"from": "/level", "to": format!("/out{n}")}));
    }
    let warning = |path: &str| {
        f.call("node.info", json!({"path": path}))["status"]["warning"].as_str().unwrap_or("").to_string()
    };
    f.call("node.set", json!({"path": "/out1", "params": {"clock": true}}));
    eventually("no tempo", || warning("/out1").contains("needs a tempo"));
    assert!(!warning("/out1").contains("no MIDI control"), "{}", warning("/out1"));
    f.call("node.connect", json!({"from": "/bpm", "to": "/out1"}));
    let clock = || f.call("midi.status", json!({}))["outputs"][0]["clock"].clone();
    eventually("a clock from a tempo alone", || clock()["playing"] == json!(true));
    assert_eq!(warning("/out1"), "");
    f.call("node.set", json!({"path": "/out2", "params": {"clock": true}}));
    eventually("a second clock", || warning("/out2").contains("another out.midi sends the clock"));
    f.call("node.set", json!({"path": "/bpm", "params": {"value0": 100_000}}));
    eventually("a tempo out of range", || warning("/out1").contains("only from 20 to 400"));
    eventually("its stop", || clock()["playing"] == json!(false));
}

/// A node that sends no clock any more leaves its device to another one.
#[test]
fn an_idle_midi_out_gives_the_clock_away() {
    for (what, method, params) in [
        ("the wire pulled", "node.disconnect", json!({"to": "/out1", "input": 0})),
        ("no device", "node.set", json!({"path": "/out1", "params": {"device": ""}})),
        ("a device that is not there", "node.set", json!({"path": "/out1", "params": {"device": "nowhere"}})),
    ] {
        let f = Fixture::new("midi_clock_given");
        f.engine.midi().capture("Test Drums");
        f.call("node.create", json!({"path": "/tempo", "kind": "chan.tap_tempo", "params": {"bpm": 240}}));
        for path in ["/out1", "/out2"] {
            let params = json!({"device": "test drums", "clock": true});
            f.call("node.create", json!({"path": path, "kind": "out.midi", "params": params}));
        }
        let playing = || f.call("midi.status", json!({}))["outputs"][0]["clock"]["playing"] == json!(true);
        f.call("node.connect", json!({"from": "/tempo", "to": "/out1"}));
        eventually("the first clock", playing);
        f.call(method, params);
        eventually("its stop", || !playing());
        f.call("node.connect", json!({"from": "/tempo", "to": "/out2"}));
        eventually(what, playing);
    }
}
