//! Pro DJ Link end to end with simulated players (`prolink.simulate`), so no DJ gear is needed.

use std::time::Duration;

use serde_json::json;

use super::{Fixture, eventually};

fn value(f: &Fixture, path: &str, name: &str) -> Option<f64> {
    let read = f.call("chan.read", json!({"path": path}));
    read["channels"].as_array()?.iter().find(|c| c["name"] == name)?["value"].as_f64()
}

#[test]
fn simulated_players_give_tempo_beat_and_master() {
    let f = Fixture::new("prolink_in");
    // join off: the test sends nothing onto the network.
    f.call("node.create", json!({"path": "/dj", "kind": "chan.prolink_in", "params": {"join": false}}));
    f.call("prolink.simulate", json!({"players": 2, "bpm": 120, "pitch": 5}));
    f.call("node.watch", json!({"path": "/dj"}));
    eventually("the master's tempo", || value(&f, "/dj", "bpm").is_some_and(|b| (b - 126.0).abs() < 0.01));
    assert_eq!(value(&f, "/dj", "following"), Some(1.0));
    assert_eq!(value(&f, "/dj", "playing"), Some(1.0));
    assert_eq!(value(&f, "/dj", "p2_playing"), Some(1.0));
    assert_eq!(value(&f, "/dj", "p1_master"), Some(1.0));
    assert_eq!(value(&f, "/dj", "p2_master"), Some(0.0));
    assert!((value(&f, "/dj", "track_bpm").unwrap_or(0.0) - 120.0).abs() < 0.01);

    // The beat glides between packets and never goes back.
    let mut beats = Vec::new();
    for _ in 0..120 {
        beats.push(value(&f, "/dj", "beats").unwrap_or(0.0));
        std::thread::sleep(Duration::from_millis(10));
    }
    let (first, last) = (beats.first().copied().unwrap_or(0.0), beats.last().copied().unwrap_or(0.0));
    assert!(last - first > 1.5 && last - first < 3.5, "{first} to {last}");
    assert!(beats.windows(2).filter(|w| w[1] < w[0] - 0.05).count() == 0, "the beat went back: {beats:?}");
    assert!(value(&f, "/dj", "tick").is_some());
    let bar_beat = value(&f, "/dj", "bar_beat").unwrap_or(-1.0);
    assert!((0.0..=3.0).contains(&bar_beat), "{bar_beat}");

    // Far ahead: still linked, and the beat still runs.
    f.call("node.set", json!({"path": "/dj", "params": {"offset": 1500}}));
    let before = value(&f, "/dj", "beats").unwrap_or(0.0);
    eventually("the beat moved ahead", || value(&f, "/dj", "beats").is_some_and(|b| b > before + 2.0));
    for _ in 0..60 {
        assert_eq!(value(&f, "/dj", "linked"), Some(1.0));
        std::thread::sleep(Duration::from_millis(10));
    }
    f.call("node.set", json!({"path": "/dj", "params": {"offset": 0}}));

    // A player chosen by number.
    f.call("node.set", json!({"path": "/dj", "params": {"player": 2}}));
    eventually("player 2 followed", || value(&f, "/dj", "following") == Some(2.0));
    let status = f.call("prolink.status", json!({}));
    assert_eq!(status["simulated"], 2, "{status}");
    assert_eq!(status["readers"], json!(["dj"]), "{status}");

    // Stopped: nothing plays, nothing is followed.
    f.call("prolink.simulate", json!({"players": 0}));
    eventually("the players gone", || value(&f, "/dj", "playing") == Some(0.0));
    assert_eq!(value(&f, "/dj", "linked"), Some(0.0));
}

#[test]
fn injected_packets_are_read_and_garbage_is_not() {
    let f = Fixture::new("prolink_inject");
    let beat = penumbra_prolink::packet::make::beat(3, "CDJ-3000", 124.0, 0.0, 1);
    let r = f.call("prolink.inject", json!({"port": 50001, "bytes": beat, "from": "169.254.10.3"}));
    assert_eq!(r["read"], true, "{r}");
    let r = f.call("prolink.inject", json!({"port": 50001, "bytes": [1, 2, 3]}));
    assert_eq!(r["read"], false, "{r}");
    let status = f.call("prolink.status", json!({}));
    assert_eq!(status["devices"][0]["address"], "169.254.10.3", "{status}");
    assert!(f.fail("prolink.inject", json!({"port": 80, "bytes": []})).contains("port"));
    assert!(f.fail("prolink.simulate", json!({"players": 9})).contains("players"));
}
