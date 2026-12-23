//! Presses and beats as pulses of one frame, with the control channel reading between the frames.
//! The clock steps, so a test decides what comes before, between and after the reads. A
//! `chan.trail` records what a node that cooks in every frame saw.

use std::time::Duration;

use penumbra_core::Chans;
use penumbra_graph::Port;
use penumbra_osc::codec::{Arg, Message};
use serde_json::json;

use super::{Fixture, eventually};

/// `/in` of `kind` with a trail behind it, and the clock stepping.
fn recorded(name: &str, kind: &str, params: serde_json::Value) -> Fixture {
    let f = Fixture::new(name);
    f.call("node.create", json!({"path": "/in", "kind": kind, "params": params}));
    f.call(
        "node.create",
        json!({"path": "/trail", "kind": "chan.trail", "params": {"rate": 60.0, "length": 60.0}}),
    );
    f.call("node.connect", json!({"from": "/in", "to": "/trail"}));
    f.call("node.watch", json!({"path": "/trail"}));
    f
}

fn stepping(f: &Fixture) {
    f.call("cook.stepping", json!({}));
    f.call("cook.step", json!({"frames": 2}));
}

/// The last `n` frames of `channel` as the trail recorded them.
fn frames(f: &Fixture, channel: &str, n: usize) -> Vec<f64> {
    let id = f.engine.session().doc().snapshot().resolve(&"/trail".parse().unwrap()).unwrap();
    let channel = channel.to_string();
    f.engine
        .on_cook(move |st| {
            let data = st.cooker.output(Port { node: id, output: 0 }).cloned();
            let all =
                data.and_then(|d| Some(d.get::<Chans>()?.get(&channel)?.samples.clone())).unwrap_or_default();
            all[all.len().saturating_sub(n)..].to_vec()
        })
        .unwrap()
}

fn read(f: &Fixture, channel: &str) -> f64 {
    let r = f.call("chan.read", json!({"path": "/in"}));
    let channels = r["channels"].as_array().unwrap();
    channels.iter().find(|c| c["name"] == channel).and_then(|c| c["value"].as_f64()).unwrap_or(0.0)
}

/// Presses `/in` in several rhythms, with two reads before every frame.
fn every_press_is_one_pulse(f: &Fixture, channel: &str, press: &dyn Fn()) {
    stepping(f);
    let frame = || {
        // Nobody sees a pulse before the frame it belongs to, and a read takes none away.
        let now = frames(f, channel, 1).first().copied().unwrap_or(0.0);
        assert_eq!([read(f, channel), read(f, channel)], [now; 2], "a read gives what the frame gave");
        f.call("cook.step", json!({}));
    };
    frame();
    press();
    (0..4).for_each(|_| frame());
    assert_eq!(frames(f, channel, 5), [0.0, 1.0, 0.0, 0.0, 0.0], "one press, up in the next frame");

    press();
    press();
    (0..5).for_each(|_| frame());
    assert_eq!(frames(f, channel, 5), [1.0, 0.0, 1.0, 0.0, 0.0], "two presses within one frame");

    press();
    frame();
    press();
    (0..4).for_each(|_| frame());
    assert_eq!(frames(f, channel, 5), [1.0, 0.0, 1.0, 0.0, 0.0], "a press while the pulse is up");
}

#[test]
fn an_osc_trigger_gives_one_pulse_per_press() {
    let f = recorded("pulse_osc", "chan.osc_in", json!({"port": 0, "triggers": "/go"}));
    let port = super::osc_tests::osc_port(&f, 0);
    eventually("the listener read", || read(&f, "go") == 0.0);
    let hub = f.engine.osc().hub();
    let presses = || {
        hub.read(0)
            .and_then(|s| s.entries.iter().find(|e| e.address == "/go").map(|e| e.presses))
            .unwrap_or(0)
    };
    every_press_is_one_pulse(&f, "go", &|| {
        let before = presses();
        let packets = penumbra_osc::codec::packets(&[Message::new("/go", vec![Arg::Int(1)])], 1400, true);
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.send_to(&packets[0], ("127.0.0.1", port)).unwrap();
        eventually("the press to arrive", || presses() == before + 1);
    });
}

#[test]
fn a_midi_tap_gives_one_pulse_per_press() {
    let f = recorded("pulse_midi", "chan.midi_in", json!({"device": "test pads"}));
    let tap = || {
        f.call("midi.inject", json!({"device": "Test Pads", "bytes": [0x99, 36, 100, 0x89, 36, 0]}));
    };
    // The first message opens the injected device.
    tap();
    eventually("the pad's channel", || frames(&f, "note_10_36", 2) == [0.0, 0.0]);
    every_press_is_one_pulse(&f, "note_10_36", &tap);
}

#[test]
fn a_tapped_button_gives_one_pulse_per_press() {
    let f = recorded("pulse_button", "chan.button", json!({}));
    every_press_is_one_pulse(&f, "value", &|| {
        f.call("chan.press", json!({"path": "/in"}));
    });
}

#[test]
fn a_tapped_key_gives_one_pulse_per_press() {
    let f = recorded("pulse_key", "chan.keyboard_in", json!({}));
    every_press_is_one_pulse(&f, "key_1", &|| {
        f.call("keyboard.press", json!({"key": "1"}));
    });
}

#[test]
fn a_3d_mouse_button_gives_one_pulse_per_press() {
    let f = recorded("pulse_spacemouse", "chan.spacemouse_in", json!({}));
    let nav = f.engine.spacenav().clone();
    every_press_is_one_pulse(&f, "button_left", &|| {
        nav.feed(&[3, 1, 0, 0, 0, 0, 0]);
        nav.feed(&[3, 0, 0, 0, 0, 0, 0]);
    });
}

#[test]
fn a_button_let_go_and_held_again_within_a_frame_falls_in_between() {
    let f = recorded("pulse_held", "chan.button", json!({}));
    stepping(&f);
    let hold = |down: bool| {
        f.call("chan.press", json!({"path": "/in", "down": down}));
    };
    hold(true);
    f.call("cook.step", json!({"frames": 2}));
    hold(false);
    hold(true);
    f.call("cook.step", json!({"frames": 3}));
    assert_eq!(frames(&f, "value", 5), [1.0, 1.0, 0.0, 1.0, 1.0]);
    hold(false);
    f.call("cook.step", json!({}));
    assert_eq!(frames(&f, "value", 1), [0.0]);
}

#[test]
fn a_node_unlocked_after_a_while_plays_no_old_presses() {
    let f = recorded("pulse_locked", "chan.button", json!({}));
    stepping(&f);
    for _ in 0..4 {
        f.call("chan.press", json!({"path": "/in"}));
    }
    f.call("cook.step", json!({}));
    assert_eq!(frames(&f, "value", 1), [1.0], "the first of four");
    f.call("node.lock", json!({"path": "/in", "locked": true}));
    f.call("cook.step", json!({"frames": 5}));
    f.call("node.lock", json!({"path": "/in", "locked": false}));
    f.call("cook.step", json!({"frames": 6}));
    assert_eq!(frames(&f, "value", 6), [0.0; 6]);
}

/// Every frame in which `beats` passes a whole number has `tick` at 1, and no other.
fn every_beat_ticks(f: &Fixture, clock: &dyn Fn()) {
    f.call("cook.stepping", json!({}));
    // Five beats, with a read right before each frame.
    let mut last = read(f, "beats");
    let mut passed = 0;
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while passed < 5 && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
        clock();
        read(f, "tick");
        f.call("cook.step", json!({}));
        let (beats, tick) = (frames(f, "beats", 1)[0], frames(f, "tick", 1)[0]);
        let began = beats.floor() > last.floor();
        assert_eq!(tick, if began { 1.0 } else { 0.0 }, "{last} to {beats}");
        passed += usize::from(began);
        last = beats;
    }
    assert_eq!(passed, 5, "the beat stands at {last}");
}

#[test]
fn a_read_takes_no_beat_from_the_players() {
    let f = recorded("pulse_prolink", "chan.prolink_in", json!({"join": false}));
    f.call("prolink.simulate", json!({"players": 1, "bpm": 170}));
    eventually("the beat to run", || frames(&f, "linked", 1) == [1.0] && frames(&f, "beats", 1)[0] > 0.0);
    every_beat_ticks(&f, &|| ());
}

#[test]
fn a_read_takes_no_beat_from_a_midi_clock() {
    let f = recorded("pulse_midi_clock", "chan.midi_in", json!({"device": "test pads"}));
    let send = |byte: u8| {
        f.call("midi.inject", json!({"device": "Test Pads", "bytes": [byte]}));
    };
    send(0xFA);
    eventually("the clock to run", || {
        send(0xF8);
        frames(&f, "playing", 1) == [1.0] && frames(&f, "beats", 1)[0] > 0.0
    });
    every_beat_ticks(&f, &|| send(0xF8));
}

/// Steps until a frame has `tick` at 1; `clock` runs before each.
fn until_a_beat_ticks(f: &Fixture, clock: &dyn Fn()) {
    f.call("cook.stepping", json!({}));
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
        clock();
        f.call("cook.step", json!({}));
        if frames(f, "tick", 1) == [1.0] {
            return;
        }
    }
    panic!("no beat ticked");
}

#[test]
fn a_tick_falls_although_the_midi_clock_stopped_before_a_read() {
    let f = recorded("pulse_midi_stop", "chan.midi_in", json!({"device": "test pads"}));
    let send = |byte: u8| {
        f.call("midi.inject", json!({"device": "Test Pads", "bytes": [byte]}));
    };
    send(0xFA);
    eventually("the clock to run", || {
        send(0xF8);
        frames(&f, "playing", 1) == [1.0]
    });
    until_a_beat_ticks(&f, &|| send(0xF8));
    send(0xFC);
    assert_eq!(read(&f, "playing"), 0.0, "the read sees the stop");
    f.call("cook.step", json!({}));
    assert_eq!(frames(&f, "tick", 2), [1.0, 0.0]);
}

#[test]
fn a_read_after_a_change_of_player_gives_no_tick_of_the_old_one() {
    let f = recorded("pulse_prolink_player", "chan.prolink_in", json!({"join": false, "player": 1}));
    f.call("prolink.simulate", json!({"players": 2, "bpm": 170}));
    eventually("the beat to run", || frames(&f, "linked", 1) == [1.0] && frames(&f, "beats", 1)[0] > 0.0);
    until_a_beat_ticks(&f, &|| ());
    assert_eq!(read(&f, "tick"), 1.0, "the same player: what the frame gave");
    f.call("node.set", json!({"path": "/in", "params": {"player": 2}}));
    assert_eq!([read(&f, "following"), read(&f, "tick")], [2.0, 0.0]);
}

#[test]
fn a_read_takes_no_sound_from_the_frames() {
    let f = Fixture::new("pulse_audio");
    let hub = f.engine.audio().clone();
    hub.feed("test", 48_000, 1, &[0.0; 480]).unwrap();
    f.call("node.create", json!({"path": "/in", "kind": "audio.device_in", "params": {"device": "test"}}));
    f.call("node.watch", json!({"path": "/in"}));
    let id = f.engine.session().doc().snapshot().resolve(&"/in".parse().unwrap()).unwrap();
    let block = || {
        f.engine
            .on_cook(move |st| {
                let data = st.cooker.output(Port { node: id, output: 0 }).cloned();
                data.and_then(|d| d.get::<Chans>().map(|c| c.channels()[0].samples.clone()))
                    .unwrap_or_default()
            })
            .unwrap()
    };
    eventually("the input read", || {
        hub.feed("test", 48_000, 1, &[0.0; 480]).unwrap();
        !block().is_empty()
    });
    f.call("cook.stepping", json!({}));
    f.call("cook.step", json!({}));
    let mut heard = Vec::new();
    let mut fed = Vec::new();
    for i in 1..=6u8 {
        for part in 0..2u8 {
            let samples = vec![f32::from(i * 2 + part) / 64.0; 100];
            hub.feed("test", 48_000, 1, &samples).unwrap();
            fed.extend(samples.iter().map(|s| f64::from(*s)));
            f.registry.dispatch("chan.read", &json!({"path": "/in"}));
        }
        f.call("cook.step", json!({}));
        heard.extend(block());
    }
    assert_eq!(heard.len(), fed.len());
    assert!(heard == fed, "the frames heard the sound in order");
}
