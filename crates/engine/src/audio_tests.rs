//! Audio end to end, without a device: samples are fed into the hub as a device would send
//! them.

use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use super::{Fixture, eventually};

/// Kicks at `bpm` on the left channel, the same at half the level on the right, `seconds` long.
fn kicks(rate: u32, bpm: f64, seconds: f64) -> Vec<f32> {
    let rate_f = f64::from(rate);
    let n = (rate_f * seconds) as usize;
    let period = 60.0 / bpm;
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = i as f64 / rate_f;
        let s = (t + period - 0.2).rem_euclid(period);
        let v = (std::f64::consts::TAU * 60.0 * s).sin() * (-s * 25.0).exp() * 0.5;
        out.push(v as f32);
        out.push((v * 0.5) as f32);
    }
    out
}

fn channel(read: &Json, name: &str) -> f64 {
    read["channels"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()["value"]
        .as_f64()
        .unwrap()
}

fn error_of(f: &Fixture, path: &str) -> String {
    f.call("node.info", json!({"path": path}))["status"]["error"].as_str().unwrap_or_default().to_string()
}

#[test]
fn fed_audio_becomes_channels_and_a_tempo() {
    let f = Fixture::new("audio");
    let hub = f.engine.audio().clone();
    let rate = 48_000;
    // The stream exists before the node wants it, so no device is looked for.
    hub.feed("test", rate, 2, &[0.0; 2]).unwrap();
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/in", "kind": "audio.device_in", "params": {"device": "test"}},
            {"op": "create", "path": "/a", "kind": "chan.beat_analysis"},
            {"op": "connect", "from": "/in", "to": "/a"},
        ]}),
    );
    f.call("node.watch", json!({"path": "/a"}));
    f.call("node.watch", json!({"path": "/in"}));
    // Ten seconds of audio, fed about ten times faster than real time in 0.1 s pieces; each
    // cook takes what arrived since the last.
    let samples = kicks(rate, 120.0, 10.0);
    let piece = (rate as usize / 10) * 2;
    for chunk in samples.chunks(piece) {
        hub.feed("test", rate, 2, chunk).unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let read = loop {
        let read = f.call("chan.read", json!({"path": "/a"}));
        if (channel(&read, "bpm") - 120.0).abs() < 1.0 || Instant::now() > deadline {
            break read;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!((channel(&read, "bpm") - 120.0).abs() < 1.0, "{read}");
    let names: Vec<&str> =
        read["channels"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, penumbra_ops::audio::FEATURES);
    let spectrum = f.call("chan.read", json!({"path": "/a", "output": "spectrum", "samples": true}));
    assert_eq!(spectrum["channels"][0]["samples"].as_array().unwrap().len(), 32, "{spectrum}");

    // The input: two channels at the device rate.
    let input = f.call("chan.read", json!({"path": "/in"}));
    let names: Vec<&str> =
        input["channels"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["ch1", "ch2"], "{input}");
    assert_eq!(input["rate"], 48_000.0, "{input}");

    // One channel picked; a missing one is an error that names those there are.
    f.call("node.set", json!({"path": "/a", "params": {"channel": "ch9"}}));
    hub.feed("test", rate, 2, &samples[..9600]).unwrap();
    eventually("the missing channel to show", || error_of(&f, "/a").contains("ch1, ch2"));
    f.call("node.set", json!({"path": "/a", "params": {"channel": "ch2"}}));
    hub.feed("test", rate, 2, &samples[..9600]).unwrap();
    eventually("the error to clear", || error_of(&f, "/a").is_empty());

    let status = f.call("audio.status", json!({}));
    let stream = &status["streams"][0];
    assert_eq!((stream["key"].as_str(), stream["fed"].as_bool()), (Some("test"), Some(true)), "{status}");
    assert_eq!(status["wanted"], json!(["test"]), "{status}");
}

#[test]
fn audio_errors_are_node_errors() {
    let f = Fixture::new("audio_errors");
    // Not audio: a 60 Hz channel does not even connect.
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/lfo", "kind": "chan.lfo"},
            {"op": "create", "path": "/a", "kind": "chan.beat_analysis"},
        ]}),
    );
    let e = f.fail("node.connect", json!({"from": "/lfo", "to": "/a"}));
    assert!(e.contains("wants Audio"), "{e}");

    // Switched off.
    f.call("audio.config", json!({"enabled": false}));
    f.call(
        "node.create",
        json!({"path": "/in", "kind": "audio.device_in", "params": {"device": "nothing like it"}}),
    );
    f.call("node.watch", json!({"path": "/in"}));
    eventually("the switch to show", || error_of(&f, "/in").contains("switched off"));
    assert!(f.call("audio.status", json!({}))["streams"].as_array().unwrap().is_empty());
    // On again, a device that is not there is an error, never a crash (on a machine without
    // audio the message differs).
    f.call("audio.config", json!({"enabled": true}));
    eventually("a missing device to show", || {
        let e = error_of(&f, "/in");
        !e.is_empty() && !e.contains("switched off") && !e.contains("yet")
    });
    // Listing devices answers whatever the machine has.
    let r = f.registry.dispatch("audio.devices", &json!({}));
    assert!(r["ok"] == true || r["error"].is_string(), "{r}");
    assert!(f.fail("audio.config", json!({"enabled": 3})).contains("bad params"));
}

/// A project from before sound had a family of its own: `chan.audio_in` loads as
/// `audio.device_in`; its wire into the analysis stays, a wire into a chan node and a binding
/// to it are left out (they cannot carry sound), and everything else loads as it was.
#[test]
fn an_old_audio_in_opens_as_a_device_in() {
    let f = Fixture::new("audio-migration");
    let old = penumbra_core::scratch::ScratchDir::unborn("engine-audio-migration-old");
    std::fs::create_dir_all(old.path()).unwrap();
    let file = old.path().join(penumbra_project::FILE_NAME);
    let text = r#"(version: 2, nodes: {
        "/mic": (kind: "chan.audio_in", params: {"device": "test"}),
        "/a": (kind: "chan.beat_analysis", inputs: {"audio": "mic"}),
        "/m": (kind: "chan.math", params: {"b": 2.0}, inputs: {"a": "mic", "b": "a"}),
        "/t": (kind: "chan.lfo", binds: {"rate": "mic:ch1", "amplitude": "a:level"}),
    })"#;
    std::fs::write(&file, text).unwrap();
    let r = f.call("project.open", json!({"dir": old.path()}));
    assert_eq!(
        r["renamed"],
        json!([{"path": "/mic", "from": "chan.audio_in", "to": "audio.device_in"}]),
        "{r}"
    );
    let info = f.call("project.info", json!({}));
    assert_eq!(info["broken"], json!([]), "{info}");
    assert_eq!(f.call("node.info", json!({"path": "/mic"}))["kind"], "audio.device_in");
    let a = f.call("node.info", json!({"path": "/a"}));
    assert!(a["inputs"][0]["from"].as_str().unwrap().starts_with("/mic"), "{a}");
    let m = f.call("node.info", json!({"path": "/m"}));
    assert!(m["inputs"][0]["from"].is_null(), "the chan wire from the sound is left out: {m}");
    assert!(m["inputs"][1]["from"].as_str().unwrap().starts_with("/a"), "{m}");
    let t = f.call("node.info", json!({"path": "/t"}));
    let binds: Vec<&str> =
        t["binds"].as_array().unwrap().iter().map(|b| b["param"].as_str().unwrap()).collect();
    assert_eq!(binds, ["amplitude"], "{t}");
    // The new kind is written back.
    eventually("autosave to write the new name", || {
        std::fs::read_to_string(&file).unwrap().contains(r#""/mic": (kind: "audio.device_in""#)
    });

    // Fed, the analysis still listens to the renamed input.
    let hub = f.engine.audio().clone();
    f.call("node.watch", json!({"path": "/a"}));
    let samples = kicks(48_000, 120.0, 1.0);
    for chunk in samples.chunks(9600) {
        hub.feed("test", 48_000, 2, chunk).unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
    // `rms`, since `level` reads 0 when the last block is the quiet tail between two kicks.
    eventually("the analysis to hear it", || {
        channel(&f.call("chan.read", json!({"path": "/a"})), "rms") > 0.0
    });
    let read = f.call("chan.read", json!({"path": "/mic"}));
    assert_eq!(read["kind"], "audio", "{read}");
    assert!(read["channels"][0]["peak"].as_f64().unwrap() > 0.0, "{read}");
}

/// The oscillator through a mix, read by command: one frame's worth of samples per block.
#[test]
fn an_oscillator_is_read_by_command() {
    let f = Fixture::new("audio-osc");
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/o", "kind": "audio.oscillator", "params": {"amplitude": 0.5}},
            {"op": "create", "path": "/m", "kind": "audio.mix", "params": {"gain0": 0.5}},
            {"op": "connect", "from": "/o", "to": "/m"},
        ]}),
    );
    let read = f.call("chan.read", json!({"path": "/m"}));
    assert_eq!((read["kind"].as_str(), read["rate"].as_f64()), (Some("audio"), Some(48_000.0)), "{read}");
    assert_eq!(read["length"], 800, "{read}");
    let peak = read["channels"][0]["peak"].as_f64().unwrap();
    assert!((peak - 0.25).abs() < 0.01, "{read}");
    let kinds = f.call("node.kinds", json!({"kind": "audio.mix"}));
    assert!(kinds.to_string().contains("gain7"), "{kinds}");
}

/// An oscillator into `out.audio`, through the running cook thread into a bus without a
/// device: the samples pushed are the oscillator's, gapless over many frames, a stall of the
/// cook thread included.
#[test]
fn an_oscillator_plays_through_the_engine_gaplessly() {
    let f = Fixture::new("audio_out");
    let out = f.engine.audio_out().clone();
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/osc", "kind": "audio.oscillator", "params": {"frequency": 440.0, "amplitude": 0.1}},
            {"op": "create", "path": "/out", "kind": "out.audio", "params": {"reverb": 0.0}},
            {"op": "connect", "from": "/osc", "to": "/out"},
        ]}),
    );
    eventually("the bus to get blocks", || out.pushed("").first().is_some_and(|c| c.len() > 48_000 / 4));
    // A stall of the cook thread: the frames it skipped come as one block.
    f.engine.on_cook(|_| std::thread::sleep(Duration::from_millis(60))).unwrap();
    eventually("a second of sound", || out.pushed("").first().is_some_and(|c| c.len() > 48_000));
    let pushed = out.pushed("");
    let samples = &pushed[0];
    // A steady sine of 440 Hz at 0.1 steps by at most 2 pi f A / rate per sample; a gap or an
    // overlap between blocks would jump. The first block is faded in; skip it.
    let max_step = std::f64::consts::TAU * 440.0 * 0.1 / 48_000.0;
    for (k, w) in samples.windows(2).enumerate().skip(2000) {
        let step = f64::from(w[1] - w[0]).abs();
        assert!(step <= max_step * 1.01 + 1e-6, "a jump of {step} at sample {k}");
    }
    let peak = samples.iter().skip(2000).fold(0.0f32, |m, v| m.max(v.abs()));
    assert!((f64::from(peak) - 0.1).abs() < 1e-3, "{peak}");

    let status = f.call("audio.status", json!({}));
    let bus = &status["outputs"][0];
    assert_eq!(bus["key"], "", "{status}");
    assert_eq!(bus["lanes"].as_array().unwrap().len(), 1, "{status}");
    assert_eq!(bus["offline"]["underruns"], 0, "{status}");
    assert_eq!(status["muted"], false);

    // The panic button.
    assert_eq!(f.call("audio.mute", json!({}))["muted"], true);
    assert!(out.muted());
    assert_eq!(f.call("audio.mute", json!({"mute": false}))["muted"], false);

    // Paused, the bus fades out; deleted, the device closes.
    f.call("cook.play", json!({"playing": false}));
    eventually("the pause to reach the bus", || out.bus_status("").is_some_and(|b| b.paused));
    f.call("node.delete", json!({"path": "/out"}));
    eventually("the bus to close", || out.keys().is_empty());
}

#[test]
fn node_info_and_kinds_say_when_a_param_does_nothing() {
    let f = Fixture::new("audio-applies");
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/i", "kind": "audio.instrument", "params": {"preset": "kick"}},
            {"op": "create", "path": "/c", "kind": "chan.constant"},
        ]}),
    );
    let param = |info: &Json, name: &str| {
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap().clone()
    };
    let info = f.call("node.info", json!({"path": "/i"}));
    assert_eq!(param(&info, "key")["applies"], false, "{info}");
    assert_eq!(param(&info, "key")["why"], "Does nothing with preset kick");
    assert_eq!(param(&info, "threshold")["why"], "Does something only while play is wired");
    assert!(param(&info, "decay").get("applies").is_none(), "{info}");
    f.call("node.connect", json!({"from": "/c", "to": "/i"}));
    f.call("node.set", json!({"path": "/i", "params": {"preset": "bell"}}));
    let info = f.call("node.info", json!({"path": "/i"}));
    assert!(param(&info, "key").get("applies").is_none(), "{info}");
    assert!(param(&info, "threshold").get("applies").is_none(), "{info}");
    let help = f.call("node.kinds", json!({"kind": "audio.instrument", "param": "note"}));
    assert_eq!(help["param"]["applies"], "only with preset pluck, mallet or bell", "{help}");
    let kinds = f.call("node.kinds", json!({"kind": "audio.instrument"}));
    let note = kinds["kinds"][0]["params"].as_array().unwrap().iter().find(|p| p["name"] == "note").unwrap();
    assert_eq!(note["applies"][0]["choice"]["param"], "preset", "{note}");
}

/// `audio.play`: an instrument with nothing wired plays one note through `out.audio` from the
/// next block on; paused, the press is dropped and says so; hostile args are errors.
#[test]
fn audio_play_presses_an_instrument() {
    let f = Fixture::new("audio_play");
    let out = f.engine.audio_out().clone();
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/i", "kind": "audio.instrument", "params": {"decay": 0.02}},
            // Dry: the test listens for the end of each note.
            {"op": "create", "path": "/out", "kind": "out.audio", "params": {"reverb": 0.0}},
            {"op": "connect", "from": "/i", "to": "/out"},
            {"op": "create", "path": "/o", "kind": "audio.oscillator"},
        ]}),
    );
    let len = || out.pushed("").first().map_or(0, Vec::len);
    eventually("the bus to get blocks", || len() > 48_000 / 10);
    let before = len();
    assert!(out.pushed("")[0].iter().all(|s| *s == 0.0), "silent before the press");
    let r = f.call("audio.play", json!({"path": "/i"}));
    assert_eq!((r["played"].as_bool(), r["lane"].as_u64()), (Some(true), Some(0)), "{r}");
    eventually("the note", || out.pushed("")[0].iter().skip(before).any(|s| *s != 0.0));
    let start = out.pushed("")[0].iter().position(|s| *s != 0.0).unwrap_or(0);
    assert!(start >= before.saturating_sub(800), "the note starts after the press: {start} < {before}");
    // Another lane and a lane far out of range are fine.
    assert_eq!(f.call("audio.play", json!({"path": "/i", "lane": 3}))["played"], true);
    assert_eq!(f.call("audio.play", json!({"path": "/i", "lane": 1_000_000_000_u64}))["played"], true);
    // Let the notes die away (a short pluck rings about 0.1 s).
    std::thread::sleep(Duration::from_millis(600));

    // Paused: nothing is heard, and the press does not sound later.
    f.call("cook.play", json!({"playing": false}));
    let r = f.call("audio.play", json!({"path": "/i"}));
    assert_eq!(r["played"], false, "{r}");
    assert!(r["message"].as_str().unwrap_or_default().contains("paused"), "{r}");
    let resumed = len();
    f.call("cook.play", json!({"playing": true}));
    eventually("half a second after resuming", || len() > resumed + 24_000);
    let after = &out.pushed("")[0][resumed..];
    assert!(after.iter().all(|s| *s == 0.0), "a press while paused is dropped");

    // Wrong kind, no node, hostile args.
    assert!(f.fail("audio.play", json!({"path": "/o"})).contains("not an audio.instrument"));
    assert!(f.fail("audio.play", json!({"path": "/nope"})).contains("no node"));
    f.fail("audio.play", json!({}));
    f.fail("audio.play", json!({"path": "/i", "lane": -1}));
    f.fail("audio.play", json!({"path": "/i", "lane": 1e300}));
    f.fail("audio.play", json!({"path": "/i", "lane": "x", "extra": 1}));
}

/// `audio.file` through `out.audio`: the file is heard, `audio.file_info` says what it is,
/// `audio.play` starts it over (a one-shot with loop off), hostile args are errors.
#[test]
fn an_audio_file_plays_and_restarts_on_a_press() {
    use penumbra_audio::file::{WavFormat, wav_bytes};
    let f = Fixture::new("audio_file");
    let out = f.engine.audio_out().clone();
    let dir = std::env::temp_dir().join(format!("penumbra-engine-audio-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 0.2 s of a 440 Hz tone at 44.1 kHz.
    let tone: Vec<f64> =
        (0..8820).map(|i| 0.5 * (i as f64 * std::f64::consts::TAU * 440.0 / 44_100.0).sin()).collect();
    let path = dir.join("tone.wav");
    std::fs::write(&path, wav_bytes(44_100, 1, WavFormat::Pcm16, &tone)).unwrap();
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/s", "kind": "audio.file",
             "params": {"file": path.to_string_lossy(), "loop": false}},
            {"op": "create", "path": "/out", "kind": "out.audio", "params": {"reverb": 0.0}},
            {"op": "connect", "from": "/s", "to": "/out"},
            {"op": "create", "path": "/o", "kind": "audio.oscillator"},
        ]}),
    );
    let len = || out.pushed("").first().map_or(0, Vec::len);
    eventually("the tone", || out.pushed("").first().is_some_and(|b| b.iter().any(|s| *s != 0.0)));
    let info = f.call("audio.file_info", json!({"path": "/s"}));
    assert_eq!((info["codec"].as_str(), info["rate"].as_u64()), (Some("pcm_s16le"), Some(44_100)), "{info}");
    assert_eq!((info["channels"].as_u64(), info["in_memory"].as_bool()), (Some(1), Some(true)), "{info}");
    assert!((info["duration"].as_f64().unwrap_or(0.0) - 0.2).abs() < 1e-9, "{info}");
    // Played once: silent after its 0.2 s.
    eventually("the end of the tone", || len() > 48_000 / 2);
    let quiet = len();
    std::thread::sleep(Duration::from_millis(100));
    assert!(out.pushed("")[0][quiet..].iter().all(|s| *s == 0.0), "played once");
    let r = f.call("audio.play", json!({"path": "/s"}));
    assert_eq!(r["played"], true, "{r}");
    eventually("the tone again", || out.pushed("")[0].iter().skip(quiet).any(|s| *s != 0.0));
    assert_eq!(f.call("audio.file_info", json!({"path": "/s"}))["restarts"], 1);
    // A seek into the tone after its end plays its last part again, without a restart.
    eventually("the end of the tone again", || {
        f.call("audio.file_info", json!({"path": "/s"}))["position"].as_f64().is_some_and(|p| p >= 0.2)
    });
    std::thread::sleep(Duration::from_millis(100));
    let quiet = len();
    let r = f.call("audio.seek", json!({"path": "/s", "seconds": 0.1}));
    assert_eq!(r["seconds"], 0.1, "{r}");
    eventually("the tone after the seek", || out.pushed("")[0].iter().skip(quiet).any(|s| *s != 0.0));
    assert_eq!(f.call("audio.file_info", json!({"path": "/s"}))["restarts"], 1);
    assert!(f.fail("audio.seek", json!({"path": "/o", "seconds": 1.0})).contains("for audio.file nodes"));
    assert!(f.fail("audio.seek", json!({"path": "/s", "seconds": -1.0})).contains("0 or more"));
    f.fail("audio.seek", json!({"path": "/s"}));
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/k", "kind": "chan.constant"},
            {"op": "bind", "param": "/s.position", "from": "/k", "channel": "chan1"},
        ]}),
    );
    assert!(f.fail("audio.seek", json!({"path": "/s", "seconds": 0.0})).contains("bound"));
    let info = f.call("node.info", json!({"path": "/s"}));
    let speed = info["params"].as_array().unwrap().iter().find(|p| p["name"] == "speed").unwrap().clone();
    assert_eq!(speed["why"], "Does nothing while position is bound", "{info}");

    assert!(f.fail("audio.file_info", json!({"path": "/o"})).contains("not an audio.file"));
    assert!(f.fail("audio.play", json!({"path": "/o"})).contains("not an audio.instrument or audio.file"));
    f.fail("audio.file_info", json!({}));
    f.fail("audio.file_info", json!({"path": "/s", "extra": 1}));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `chan.beat_grid` on an `audio.file`: `beats.analyze` finds the beats (waiting by default),
/// `beats.status` and `beats.grid` report them, the node's channels read them, `beats.cancel`
/// has nothing left to stop; files that are not there and nodes of other kinds are errors.
#[test]
fn beats_of_a_sound_file_through_the_commands() {
    use penumbra_audio::file::{WavFormat, wav_bytes};
    let f = Fixture::new("beat_grid");
    let dir = std::env::temp_dir().join(format!("penumbra-engine-beat-grid-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 12 s of clicks at 120 beats per minute.
    let rate = 44_100usize;
    let mut clicks = vec![0.0f64; 12 * rate];
    for beat in 0..24 {
        for i in 0..400 {
            clicks[beat * rate / 2 + i] = 0.6 * (-(i as f64) / 60.0).exp() * (i as f64 * 0.35).sin();
        }
    }
    let path = dir.join("clicks.wav");
    std::fs::write(&path, wav_bytes(44_100, 1, WavFormat::Float32, &clicks)).unwrap();
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/s", "kind": "audio.file", "params": {"file": path.to_string_lossy()}},
            {"op": "create", "path": "/g", "kind": "chan.beat_grid"},
            {"op": "connect", "from": "/s", "to": "/g"},
            {"op": "create", "path": "/o", "kind": "audio.oscillator"},
        ]}),
    );
    let r = f.call("beats.analyze", json!({"path": "/g"}));
    assert_eq!((r["complete"].as_bool(), r["running"].as_bool()), (Some(true), Some(false)), "{r}");
    assert!((20..=26).contains(&r["beats"].as_u64().unwrap_or(0)), "{r}");
    assert!((r["bpm"].as_f64().unwrap_or(0.0) - 120.0).abs() < 2.0, "{r}");
    let status = f.call("beats.status", json!({}));
    assert_eq!(status["analyses"].as_array().map(Vec::len), Some(1), "{status}");
    assert_eq!(f.call("beats.status", json!({"path": "/s"}))["beats"], r["beats"]);
    let grid = f.call("beats.grid", json!({"path": "/s", "from": 0.9, "to": 2.1}));
    let beats: Vec<f64> = grid["beats"].as_array().unwrap().iter().filter_map(Json::as_f64).collect();
    assert_eq!(beats.len(), 3, "{grid}");
    assert!(beats.iter().zip([1.0, 1.5, 2.0]).all(|(b, w)| (b - w).abs() < 0.03), "{grid}");
    // The sections are found before beats.analyze answers: the clicks are one section.
    let x = &r["sections"];
    assert_eq!((x["ready"].as_bool(), x["running"].as_bool()), (Some(true), Some(false)), "{r}");
    assert!(x["sections"].as_u64().unwrap_or(0) >= 1 && x["tracks"].as_u64() == Some(1), "{r}");
    assert_eq!(r["bus"]["ready"].as_bool(), Some(true), "{r}");
    let list = grid["sections"].as_array().unwrap();
    assert!(!list.is_empty() && list[0]["letter"] == "A", "{grid}");
    assert!(list[0]["start"].as_f64().unwrap() <= 2.1 && list[0]["end"].as_f64().unwrap() >= 0.9, "{grid}");
    // The character comes with the bus: the first section's change is 0, its role a word.
    let roles = ["intro", "break", "build", "drop", "outro", "main"];
    assert!(list[0]["role"].as_str().is_some_and(|r| roles.contains(&r)), "{grid}");
    assert_eq!(list[0]["change"].as_f64(), Some(0.0), "{grid}");
    for k in ["energy", "bass", "density", "kick", "jump"] {
        assert!(list[0][k].as_f64().is_some(), "{k}: {grid}");
    }
    let outside = f.call("beats.grid", json!({"path": "/s", "from": 100.0}));
    assert_eq!(outside["sections"].as_array().map(Vec::len), Some(0), "{outside}");

    f.call("node.watch", json!({"path": "/g"}));
    eventually("the grid's channels", || {
        let read = f.call("chan.read", json!({"path": "/g"}));
        channel(&read, "ready") == 1.0
            && (channel(&read, "bpm") - 120.0).abs() < 2.0
            && channel(&read, "sections_ready") == 1.0
    });
    let r = f.call("beats.cancel", json!({"file": path.to_string_lossy()}));
    assert_eq!(r["cancelled"], false, "{r}");

    assert!(f.fail("beats.analyze", json!({"path": "/o"})).contains("not an audio.file"));
    assert!(f.fail("beats.analyze", json!({"file": "nothing.wav"})).contains("not a file"));
    assert!(f.fail("beats.grid", json!({"file": "nothing.wav"})).contains("no beat analysis"));
    f.fail("beats.analyze", json!({}));
    f.fail("beats.analyze", json!({"path": "/s", "file": "x.wav"}));
    f.fail("beats.status", json!({"path": "/s", "extra": 1}));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `beats.cues` writes a `chan.sequence`'s steps from the sections of the example track and binds
/// its clock to the grid's seconds, as one history entry that one undo takes back; before the
/// sections, at a node of another kind, at no node and with arguments it does not know it is an
/// error and changes nothing.
#[test]
fn beats_cues_writes_a_cue_list_as_one_edit() {
    let f = Fixture::new("beat_cues");
    let music = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/beat-grid/music.wav");
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/p", "kind": "audio.file", "params": {"file": music.to_string_lossy()}},
            {"op": "create", "path": "/g", "kind": "chan.beat_grid"},
            {"op": "connect", "from": "/p", "to": "/g"},
            {"op": "create", "path": "/seq", "kind": "chan.sequence", "params": {"steps": "x 5", "lead_in": 2.0}},
            {"op": "create", "path": "/n", "kind": "chan.constant"},
        ]}),
    );
    let cues = |extra: Json| {
        let mut a = json!({"path": "/g", "sequence": "/seq"});
        if let (Some(o), Some(x)) = (a.as_object_mut(), extra.as_object()) {
            o.extend(x.clone());
        }
        a
    };
    // No analysis yet, or one still running: no sections.
    let e = f.fail("beats.cues", cues(json!({})));
    assert!(e.contains("no beat analysis"), "{e}");
    f.call("beats.analyze", json!({"path": "/g", "wait": false}));
    let e = f.fail("beats.cues", cues(json!({})));
    assert!(e.contains("sections") || e.contains("no beat analysis"), "{e}");
    let status = f.call("beats.analyze", json!({"path": "/g"}));
    let sections = status["sections"]["sections"].as_u64().unwrap();
    assert!(sections >= 2, "{status}");

    for (args, says) in [
        (json!({"path": "/g", "sequence": "/nothing"}), "no node at /nothing"),
        (json!({"path": "/g", "sequence": "/n"}), "not a chan.sequence"),
        (json!({"path": "/seq", "sequence": "/seq"}), "not a chan.beat_grid"),
        (json!({"path": "/p", "sequence": "/seq"}), "not a chan.beat_grid"),
        (cues(json!({"level": "bar"})), "level"),
        (cues(json!({"pieces": "colour"})), "pieces"),
        (cues(json!({"transition": "flash"})), "transition"),
        (cues(json!({"extra": 1})), "extra"),
        (json!({"sequence": "/seq"}), "path"),
    ] {
        let e = f.fail("beats.cues", args.clone());
        assert!(e.contains(says), "{args}: {e}");
    }
    let before = f.call("node.info", json!({"path": "/seq"}));
    let param = |info: &Json, name: &str| {
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["value"].clone()
    };
    assert_eq!(param(&before, "steps"), "x 5");

    let r = f.call("beats.cues", cues(json!({})));
    assert_eq!(r["history"], "new", "{r}");
    assert_eq!(r["steps"].as_u64(), Some(sections), "{r}");
    let info = f.call("node.info", json!({"path": "/seq"}));
    let steps = param(&info, "steps");
    assert!(steps.as_str().unwrap().starts_with("# One step per section of music.wav"), "{steps}");
    assert_eq!(param(&info, "lead_in"), 0.0);
    assert_eq!(param(&info, "names"), r["names"]);
    assert_eq!(info["binds"], json!([{"param": "clock", "from": "/g:seconds"}]), "{info}");
    // The cue list plays the music's sections: the show's step is the grid's section.
    f.call("node.watch", json!({"path": "/seq"}));
    eventually("the show at the grid's section", || {
        let g = f.call("chan.read", json!({"path": "/g"}));
        let s = f.call("chan.read", json!({"path": "/seq"}));
        channel(&g, "sections_ready") == 1.0 && channel(&s, "step") == channel(&g, "section_index")
    });
    // One undo takes all of it back.
    f.call("history.undo", json!({}));
    let undone = f.call("node.info", json!({"path": "/seq"}));
    assert_eq!(param(&undone, "steps"), "x 5");
    assert_eq!(param(&undone, "lead_in"), 2.0);
    assert_eq!(undone["binds"], json!([]), "{undone}");
    // Per track, by letter, cut.
    let r = f.call("beats.cues", cues(json!({"level": "track", "pieces": "letter", "transition": "cut"})));
    assert_eq!(r["steps"].as_u64(), status["sections"]["tracks"].as_u64(), "{r}");
    assert_eq!(r["names"], "A");
}

/// A show whose `clock` follows the music (`beats.cues`) comes back where the music was after a
/// crash restart in show mode: `audio.file` keeps its playhead, the grid's `seconds` follow it,
/// and the cue list stands at the section the music is in, not at its first step.
#[test]
fn a_cue_list_on_the_music_comes_back_with_the_music_after_a_crash_restart() {
    let f = Fixture::new("beat_cues_restart");
    let data = f._dir.join("data");
    let show_file = data.join(crate::show::FILE);
    let kept = data.join(crate::show_values::FILE);
    f.engine.set_show_file(Some(show_file.clone()));
    let music = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/beat-grid/music.wav");
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/p", "kind": "audio.file", "params": {"file": music.to_string_lossy()}},
            {"op": "create", "path": "/g", "kind": "chan.beat_grid"},
            {"op": "connect", "from": "/p", "to": "/g"},
            {"op": "create", "path": "/seq", "kind": "chan.sequence"},
        ]}),
    );
    f.call("beats.analyze", json!({"path": "/g"}));
    f.call("beats.cues", json!({"path": "/g", "sequence": "/seq"}));
    f.call("node.watch", json!({"path": "/seq"}));
    let read =
        |r: &crate::Registry, path: &str| r.dispatch("chan.read", &json!({"path": path}))["result"].clone();
    eventually("the music playing", || {
        f.registry.dispatch("audio.file_info", &json!({"path": "/p"}))["ok"] == true
    });
    // Into the breakdown, the third section, 30.98 to 46.46 s. Near its start: the music plays on
    // while a busy machine reads the beats again after the restart.
    f.call("audio.seek", json!({"path": "/p", "seconds": 31.5}));
    eventually("the show in the breakdown", || channel(&read(&f.registry, "/seq"), "step") == 2.0);
    eventually("autosave", || f.file().contains("g:seconds"));
    f.call("show.lock", json!({}));
    let kept_at = || -> f64 {
        let k: Json = std::fs::read_to_string(&kept)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let place: Json = k["places"]["/p"]["place"]
            .as_str()
            .and_then(|p| serde_json::from_str(p).ok())
            .unwrap_or_default();
        place["seconds"].as_f64().or_else(|| k["places"]["/p"]["place"]["seconds"].as_f64()).unwrap_or(-1.0)
    };
    eventually("the playhead kept", || kept_at() >= 31.5);
    let at = kept_at();
    assert!(at < 45.0, "{at}");
    // The clock-driven show keeps no place of its own: the music is its place.
    let text = std::fs::read_to_string(&kept).unwrap();
    assert!(!text.contains("\"/seq\""), "{text}");
    f.engine.shutdown();

    let types = std::sync::Arc::new(penumbra_ops::builtin_types().unwrap());
    let session =
        penumbra_project::Session::open(f._dir.path(), types, &penumbra_project::content::Content::default())
            .unwrap();
    let e = crate::Engine::start(std::sync::Arc::new(session)).unwrap();
    assert!(e.set_show_file(Some(show_file.clone())));
    let r = crate::engine_registry(&e);
    r.dispatch("node.watch", &json!({"path": "/seq"}));
    let position = || r.dispatch("audio.file_info", &json!({"path": "/p"}))["result"]["position"].as_f64();
    eventually("the music where it was", || position().is_some_and(|p| p >= at && p < at + 5.0));
    eventually("the show at the music's section", || {
        let (s, g) = (read(&r, "/seq"), read(&r, "/g"));
        s["channels"].is_array() && channel(&s, "step") == 2.0 && channel(&g, "section_index") == 2.0
    });
    e.shutdown();
}

/// `beats.arrange` on the example track: a table with a row per section, a step per row on the
/// grid's seconds, readers beside the table, and the elements' presence and warmth bound to
/// them, all as one undoable edit.
#[test]
fn beats_arrange_writes_a_table_read_live_as_one_edit() {
    let f = Fixture::new("beat_arrange");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let music = root.join("examples/beat-grid/music.wav");
    f.engine.set_shipped_library(Some(root.join("library")));
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/p", "kind": "audio.file", "params": {"file": music.to_string_lossy()}},
            {"op": "create", "path": "/g", "kind": "chan.beat_grid"},
            {"op": "connect", "from": "/p", "to": "/g"},
            {"op": "create", "path": "/n", "kind": "chan.constant"},
        ]}),
    );
    for (file, path) in [
        ("stage_synthwave", "/stage"),
        ("floor_blocks", "/blocks"),
        ("floor_mountains", "/mountains"),
        ("sky_galaxy", "/galaxy"),
    ] {
        f.call("comp.load", json!({"file": file, "path": path}));
    }
    let args = |extra: Json| {
        let mut a = json!({
            "path": "/g",
            "table": "/arrangement",
            "sequence": "/cues",
            "slots": {"floor": ["/blocks", "/mountains"], "sky": ["/galaxy"]},
            "stage": "/stage",
            "intensity": "/stage.dim",
        });
        if let (Some(o), Some(x)) = (a.as_object_mut(), extra.as_object()) {
            o.extend(x.clone());
        }
        a
    };
    let e = f.fail("beats.arrange", args(json!({})));
    assert!(e.contains("no beat analysis"), "{e}");
    let status = f.call("beats.analyze", json!({"path": "/g"}));
    assert_eq!(status["bus"]["ready"], true, "{status}");
    for (extra, says) in [
        (json!({"path": "/p"}), "not a chan.beat_grid"),
        (json!({"table": "/n"}), "not a table.text"),
        (json!({"sequence": "/n"}), "not a chan.sequence"),
        (json!({"slots": {"floor": ["/n"]}}), "no param presence"),
        (json!({"slots": {"floor": ["/blocks", "/blocks"]}}), "twice"),
        (json!({"slots": {}}), "no elements"),
        (json!({"slots": {"floor": [{"path": "/blocks", "weight": 0.0}]}}), "weight is a number above 0"),
        (json!({"slots": {"floor": [{"path": "/blocks", "stages": ["/galaxy"]}]}}), "not one of the stages"),
        (
            json!({"slots": {"floor": ["/blocks", {"path": "/mountains", "instead_of": "/n"}]}}),
            "not an element of a slot",
        ),
        (
            json!({"slots": {"floor": [{"path": "/blocks", "instead_of": "/galaxy"}], "sky": ["/galaxy"]}}),
            "only stand-ins",
        ),
        (json!({"stage": "/n"}), "no param warmth"),
        (json!({"intensity": "/stage.nope"}), "no param nope"),
        (json!({"fade_min": -1.0}), "fade_min"),
        (json!({"stage_fade": 31.0}), "stage_fade"),
        (json!({"dwell": 1001}), "dwell"),
        (json!({"dwell": -1}), "dwell"),
        (json!({"dwell": 2.5}), "dwell"),
        (json!({"gaps": {"break": 1.5}}), "gaps.break"),
        (json!({"gaps": {"wide": 1.0}}), "wide"),
        (json!({"switch": "/stage.dim"}), "switch picks between stages"),
        (json!({"stage": ["/stage", "/n"]}), "no param warmth"),
        (json!({"extra": 1}), "extra"),
        (json!({"apart": [["/n", "/blocks"]]}), "not an element of a slot"),
        (json!({"apart": [["/blocks", "/mountains"]]}), "of one slot"),
        (json!({"split_bars": 0}), "split_bars"),
        (json!({"split_bars": 2.5}), "split_bars"),
        (json!({"stage_gap": -1.0}), "stage_gap"),
    ] {
        let e = f.fail("beats.arrange", args(extra.clone()));
        assert!(e.contains(says), "{extra}: {e}");
    }
    let r = f.call("beats.arrange", args(json!({})));
    assert_eq!(r["history"], "new", "{r}");
    // The first section is the opening: one row with the sky alone, one that brings the floor.
    assert_eq!(r["rows"], 5, "{r}");
    assert_eq!(r["created"].as_array().map(Vec::len), Some(12), "{r}");
    assert_eq!(
        r["bound"],
        json!([
            "/blocks.presence",
            "/mountains.presence",
            "/galaxy.presence",
            "/stage.warmth",
            "/galaxy.warmth",
            "/stage.camera",
            "/stage.gap",
            "/stage.dim"
        ]),
        "{r}"
    );
    let param = |info: &Json, name: &str| {
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["value"].clone()
    };
    let table = param(&f.call("node.info", json!({"path": "/arrangement"})), "text");
    let lines: Vec<&str> = table.as_str().unwrap().lines().collect();
    assert_eq!(
        lines[0],
        "start,end,role,change,blocks,mountains,galaxy,warmth,intensity,camera,stage,gaps,flight,pattern,see_through",
        "{table}"
    );
    assert_eq!(lines.len(), 6, "{table}");
    assert!(lines[1].starts_with("0,") && lines[1].contains(",intro,0,0,0,1,0,0.3"), "{table}");
    assert!(lines[2].contains(",intro,0,0.4,0,1,0,0.3"), "{table}");
    let cues = f.call("node.info", json!({"path": "/cues"}));
    assert_eq!(cues["binds"], json!([{"param": "clock", "from": "/g:seconds"}]), "{cues}");
    assert_eq!(param(&cues, "names"), "row");
    let places = f.call("node.info", json!({"path": "/blocks/places"}));
    assert!(
        places["binds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["param"] == "presence" && b["from"] == "/arrangement_mix:blocks"),
        "{places}"
    );
    let palette = f.call("node.info", json!({"path": "/stage/palette"}));
    assert_eq!(palette["binds"], json!([{"param": "cross", "from": "/arrangement_mix:warmth"}]), "{palette}");
    // The camera preset jumps half way through a fade; the stage glides to it.
    let preset = f.call("node.info", json!({"path": "/stage/preset"}));
    assert_eq!(preset["binds"], json!([{"param": "row", "from": "/arrangement_pick:camera"}]), "{preset}");
    // The floor's gaps follow the rows, through the gaps' memory.
    let lane = f.call("node.info", json!({"path": "/stage/gap_memory"}));
    assert!(
        lane["binds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["param"] == "gap" && b["from"] == "/arrangement_mix:gaps"),
        "{lane}"
    );
    // The readers give a channel per number column, the role left out, all at the row the
    // show stands at.
    f.call("node.watch", json!({"path": "/arrangement_mix"}));
    eventually("the arrangement channels", || {
        let m = f.call("chan.read", json!({"path": "/arrangement_mix"}));
        let names: Vec<String> = m["channels"]
            .as_array()
            .map(|c| c.iter().filter_map(|c| c["name"].as_str().map(String::from)).collect())
            .unwrap_or_default();
        names
            == [
                "start",
                "end",
                "change",
                "blocks",
                "mountains",
                "galaxy",
                "warmth",
                "intensity",
                "camera",
                "stage",
                "gaps",
                "flight",
                "pattern",
                "see_through",
            ]
            && (0.0..=1.0).contains(&channel(&m, "galaxy"))
    });
    // The picking reader gives whole preset numbers, a row's own.
    f.call("node.watch", json!({"path": "/arrangement_pick"}));
    eventually("a whole camera preset", || {
        let m = f.call("chan.read", json!({"path": "/arrangement_pick"}));
        let has = |n: &str| m["channels"].as_array().is_some_and(|c| c.iter().any(|c| c["name"] == n));
        has("camera") && has("stage") && {
            let c = channel(&m, "camera");
            c.fract() == 0.0 && (0.0..6.0).contains(&c) && channel(&m, "stage") == 0.0
        }
    });
    // Again, with a weight: nothing new is created, the table is written again.
    let weighted = json!({"opening": false, "fade_min": 0.5, "stage_fade": 6.0, "dwell": 2, "gaps": {"build": 0.5, "break": 0.0}, "slots": {"floor": ["/blocks", {"path": "/mountains", "weight": 3, "stages": ["/stage"]}], "sky": ["/galaxy"]}});
    let again = f.call("beats.arrange", args(weighted));
    assert_eq!(again["created"], json!([]), "{again}");
    assert_eq!(again["rows"], 4, "{again}");
    // One undo takes the second run back, another the first.
    f.call("history.undo", json!({}));
    f.call("history.undo", json!({}));
    assert!(f.fail("node.info", json!({"path": "/cues"})).contains("no node"));
    let places = f.call("node.info", json!({"path": "/blocks/places"}));
    assert!(!places["binds"].as_array().unwrap().iter().any(|b| b["param"] == "presence"), "{places}");

    // Three stages: a blending switch fades, a cutting one jumps, a cross takes only two; each
    // list of params takes the same column.
    f.call("comp.load", json!({"file": "stage_tunnel", "path": "/tunnel"}));
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/stages", "kind": "tex.switch", "params": {"blend": true}},
            {"op": "create", "path": "/lanes", "kind": "tex.switch"},
            {"op": "create", "path": "/cross", "kind": "tex.cross"},
        ]}),
    );
    let three = json!({"stage": ["/stage", "/tunnel", "/galaxy"]});
    let mut crossed = three.clone();
    crossed["switch"] = json!("/cross.cross");
    let e = f.fail("beats.arrange", args(crossed));
    assert!(e.contains("a tex.cross fades between two stages"), "{e}");
    let mut listed = three;
    listed["switch"] = json!(["/stages.index", "/lanes.index"]);
    listed["intensity"] = json!(["/stage.dim", "/tunnel.dim"]);
    let r = f.call("beats.arrange", args(listed));
    let bound = r["bound"].as_array().unwrap();
    for b in [
        "/stages.index",
        "/lanes.index",
        "/stage.dim",
        "/tunnel.dim",
        "/tunnel.camera",
        "/tunnel.see_through",
    ] {
        assert!(bound.iter().any(|x| x == b), "{b}: {r}");
    }
    // Only the tunnel has walls to see through.
    assert!(!bound.iter().any(|x| x == "/stage.see_through"), "{r}");
    let from = |path: &str| f.call("node.info", json!({"path": path}))["binds"].clone();
    let walls = from("/tunnel/controls");
    let want = json!({"param": "value14", "from": "/arrangement_mix:see_through"});
    assert!(walls.as_array().unwrap().contains(&want), "{walls}");
    assert_eq!(from("/stages"), json!([{"param": "index", "from": "/arrangement_mix:stage"}]));
    assert_eq!(from("/lanes"), json!([{"param": "index", "from": "/arrangement_pick:stage"}]));

    // The glider's flight is an index: it follows `_pick`, and its style glides from there.
    f.call("comp.load", json!({"file": "mid_glider", "path": "/glider"}));
    let mut flying = args(json!({}));
    flying["slots"]["mid"] = json!(["/glider"]);
    let r = f.call("beats.arrange", flying);
    assert!(r["bound"].as_array().unwrap().iter().any(|x| x == "/glider.flight"), "{r}");
    assert_eq!(from("/glider/style"), json!([{"param": "row", "from": "/arrangement_pick:flight"}]));

    // The traps come with the glider: a column of their own, bound to their presence.
    f.call("comp.load", json!({"file": "mid_traps", "path": "/traps"}));
    let mut trapped = args(json!({}));
    trapped["slots"]["mid"] = json!(["/glider", {"path": "/traps", "with": "/n"}]);
    let e = f.fail("beats.arrange", trapped.clone());
    assert!(e.contains("with /n is not an element of a slot"), "{e}");
    trapped["slots"]["mid"] = json!(["/glider", {"path": "/traps", "with": "/glider"}]);
    let r = f.call("beats.arrange", trapped);
    assert!(r["bound"].as_array().unwrap().iter().any(|x| x == "/traps.presence"), "{r}");
    assert!(r["columns"].as_array().unwrap().iter().any(|x| x == "traps"), "{r}");
    assert_eq!(from("/traps/controls"), json!([{"param": "value0", "from": "/arrangement_mix:traps"}]));

    // The rings come now and then by themselves: an extra, lively, calm or steady.
    f.call("comp.load", json!({"file": "mid_rings", "path": "/rings"}));
    let mut ringed = args(json!({}));
    ringed["slots"]["mid"] = json!(["/glider", {"path": "/rings", "extra": "loud"}]);
    let e = f.fail("beats.arrange", ringed.clone());
    assert!(e.contains("extra is lively, calm or steady"), "{e}");
    ringed["slots"]["mid"] = json!(["/glider", {"path": "/rings", "extra": "lively"}]);
    let r = f.call("beats.arrange", ringed);
    assert!(r["bound"].as_array().unwrap().iter().any(|x| x == "/rings.presence"), "{r}");
    assert!(r["columns"].as_array().unwrap().iter().any(|x| x == "rings"), "{r}");
    let rings = from("/rings/controls");
    for (param, column) in [("value0", "rings"), ("value1", "warmth")] {
        let want = json!({"param": param, "from": format!("/arrangement_mix:{column}")});
        assert!(rings.as_array().unwrap().contains(&want), "{rings}");
    }
    // The megastructure is a steady one, beside the rings.
    f.call("comp.load", json!({"file": "outside_megastructure", "path": "/structure"}));
    let mut steady = args(json!({}));
    steady["slots"]["mid"] = json!(["/glider", {"path": "/rings", "extra": "lively"}]);
    steady["slots"]["sky"] = json!(["/galaxy", {"path": "/structure", "extra": "steady"}]);
    let r = f.call("beats.arrange", steady);
    assert!(r["bound"].as_array().unwrap().iter().any(|x| x == "/structure.presence"), "{r}");
    assert!(r["columns"].as_array().unwrap().iter().any(|x| x == "structure"), "{r}");
    let structure = from("/structure/controls");
    for (param, column) in [("value0", "structure"), ("value1", "warmth")] {
        let want = json!({"param": param, "from": format!("/arrangement_mix:{column}")});
        assert!(structure.as_array().unwrap().contains(&want), "{structure}");
    }

    // The mountains as the floor's base: on wherever the blocks are, with their presence.
    let mut based = args(json!({}));
    based["slots"]["floor"] =
        json!([{"path": "/blocks", "base": true}, {"path": "/mountains", "base": true}]);
    let e = f.fail("beats.arrange", based.clone());
    assert!(e.contains("two bases") && e.contains("`blocks`") && e.contains("`mountains`"), "{e}");
    based["slots"]["floor"] = json!(["/blocks", {"path": "/mountains", "base": true}]);
    let r = f.call("beats.arrange", based);
    assert!(r["bound"].as_array().unwrap().iter().any(|x| x == "/mountains.presence"), "{r}");
    let table = param(&f.call("node.info", json!({"path": "/arrangement"})), "text");
    let lines: Vec<&str> = table.as_str().unwrap().lines().collect();
    let head: Vec<&str> = lines[0].split(',').collect();
    let col = |name: &str| head.iter().position(|h| *h == name).unwrap();
    let (blocks, mountains) = (col("blocks"), col("mountains"));
    let mut on = 0;
    for line in &lines[1..] {
        let cells: Vec<&str> = line.split(',').collect();
        assert_eq!(cells[mountains], cells[blocks], "{table}");
        on += usize::from(cells[mountains] != "0");
    }
    assert!(on >= 3, "{table}");

    // The mountains and the galaxy kept apart: the galaxy is on in every row, so the blocks show
    // wherever the mountains would, and the sky stays as it is.
    f.call("beats.arrange", args(json!({})));
    let free = param(&f.call("node.info", json!({"path": "/arrangement"})), "text");
    f.call("beats.arrange", args(json!({"apart": [["/mountains", "/galaxy"]]})));
    let kept = param(&f.call("node.info", json!({"path": "/arrangement"})), "text");
    let rows = |t: &Json| -> Vec<Vec<String>> {
        t.as_str().unwrap().lines().map(|l| l.split(',').map(str::to_string).collect()).collect()
    };
    let (free, kept) = (rows(&free), rows(&kept));
    let col = |name: &str| free[0].iter().position(|h| h == name).unwrap();
    let (blocks, mountains, galaxy) = (col("blocks"), col("mountains"), col("galaxy"));
    assert!(free[1..].iter().any(|r| r[mountains] != "0"), "{free:?}");
    assert_eq!(free.len(), kept.len());
    for (a, b) in free[1..].iter().zip(&kept[1..]) {
        assert_eq!(b[mountains], "0", "{kept:?}");
        assert_eq!(a[galaxy], b[galaxy]);
        if a[mountains] != "0" && a[galaxy] != "0" {
            assert_eq!(b[blocks], a[mountains], "{kept:?}");
        } else {
            assert_eq!(a, b);
        }
    }

    // The room's lights: the pattern jumps through `_pick`, colour and brightness fade with `_mix`.
    f.call("comp.load", json!({"file": "room_lights", "path": "/room"}));
    let mut lit = args(json!({"lights": "/n"}));
    let e = f.fail("beats.arrange", lit.clone());
    assert!(e.contains("no param pattern"), "{e}");
    lit["lights"] = json!(["/room"]);
    let r = f.call("beats.arrange", lit);
    let bound = r["bound"].as_array().unwrap();
    for b in ["/room.pattern", "/room.warmth", "/room.intensity"] {
        assert!(bound.iter().any(|x| x == b), "{b}: {r}");
    }
    assert_eq!(from("/room/style"), json!([{"param": "row", "from": "/arrangement_pick:pattern"}]));
    let controls = from("/room/controls");
    for (param, column) in [("value0", "warmth"), ("value1", "intensity")] {
        let want = json!({"param": param, "from": format!("/arrangement_mix:{column}")});
        assert!(controls.as_array().unwrap().contains(&want), "{controls}");
    }
    // The options for a single song: more rows, and the reply says which breaks it found.
    let plain = f.call("beats.arrange", args(json!({"opening": false})));
    assert!(plain.get("breaks").is_none(), "{plain}");
    let cut = f.call(
        "beats.arrange",
        args(json!({"opening": false, "split_bars": 2, "find_break": true, "stage_gap": 0.0})),
    );
    assert!(cut["rows"].as_u64() > plain["rows"].as_u64(), "{cut}");
    assert_eq!(cut["breaks"], json!([[30.98, 44.52]]), "{cut}");
}

/// `under` keeps the arrangement's nodes in a component. A project that has them at the top level
/// moves them there: the table stays cell for cell, wires leave through an output of the component,
/// and every binding still reads. All of it is one edit, and a rerun finds the nodes there.
#[test]
fn beats_arrange_under_a_component_moves_the_nodes_and_keeps_the_table() {
    let f = Fixture::new("beat_arrange_under");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let music = root.join("examples/beat-grid/music.wav");
    f.engine.set_shipped_library(Some(root.join("library")));
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/p", "kind": "audio.file", "params": {"file": music.to_string_lossy()}},
            {"op": "create", "path": "/g", "kind": "chan.beat_grid"},
            {"op": "connect", "from": "/p", "to": "/g"},
            {"op": "create", "path": "/stage_index", "kind": "chan.math"},
        ]}),
    );
    for (file, path) in
        [("stage_synthwave", "/stage"), ("floor_blocks", "/blocks"), ("sky_galaxy", "/galaxy")]
    {
        f.call("comp.load", json!({"file": file, "path": path}));
    }
    f.call("comp.collapse", json!({"paths": ["/blocks"], "name": "floor_slot"}));
    f.call("beats.analyze", json!({"path": "/g"}));
    let args = |extra: Json| {
        let mut a = json!({
            "path": "/g",
            "slots": {"floor": ["/floor_slot/blocks"], "sky": ["/galaxy"]},
            "stage": "/stage",
        });
        if let (Some(o), Some(x)) = (a.as_object_mut(), extra.as_object()) {
            o.extend(x.clone());
        }
        a
    };
    let text_of = |path: &str| {
        let info = f.call("node.info", json!({"path": path}));
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == "text").unwrap()["value"].clone()
    };
    let e = f.fail("beats.arrange", args(json!({})));
    assert!(e.contains("give table and sequence"), "{e}");
    for (extra, says) in [
        (json!({"under": "/"}), "not the root"),
        (json!({"under": "/stage/nope/deeper"}), "no node at"),
        (json!({"under": "/g"}), "not a component"),
        (json!({"under": "/here", "table": "/g"}), "not a table.text"),
    ] {
        let e = f.fail("beats.arrange", args(extra.clone()));
        assert!(e.contains(says), "{extra}: {e}");
    }

    // At the top level first, with a wire out of the mix.
    let flat = json!({"table": "/arrangement", "sequence": "/cues"});
    f.call("beats.arrange", args(flat.clone()));
    f.call("node.connect", json!({"from": "/arrangement_mix", "to": "/stage_index", "input": 0}));
    let table = text_of("/arrangement");

    // Now under the table's own name: it becomes the component.
    let moved = json!({"table": "/arrangement", "sequence": "/cues", "under": "/arrangement"});
    let r = f.call("beats.arrange", args(moved.clone()));
    assert_eq!(r["table"], "/arrangement/table", "{r}");
    assert_eq!(r["sequence"], "/arrangement/cues", "{r}");
    assert_eq!(r["channels"], "/arrangement/table_mix", "{r}");
    assert_eq!(r["moved"]["/arrangement"], "/arrangement/table", "{r}");
    assert_eq!(r["moved"]["/arrangement_pick"], "/arrangement/table_pick", "{r}");
    assert_eq!(text_of("/arrangement/table"), table);
    assert!(f.fail("node.info", json!({"path": "/cues"})).contains("no node"));
    assert!(f.fail("node.info", json!({"path": "/arrangement_mix"})).contains("no node"));
    let comp = f.call("node.info", json!({"path": "/arrangement"}));
    assert_eq!(comp["kind"], "comp.base", "{comp}");
    let inner = f.call("node.info", json!({"path": "/floor_slot/blocks/places"}));
    assert!(
        inner["binds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["param"] == "presence" && b["from"] == "/arrangement/table_mix:blocks"),
        "{inner}"
    );
    // The wire that left now runs through the component's output.
    let math = f.call("node.info", json!({"path": "/stage_index"}));
    assert_eq!(math["inputs"][0]["from"], "/arrangement/table_mix_out", "{math}");
    // The readers still read, from inside the component.
    f.call("node.watch", json!({"path": "/arrangement/table_mix"}));
    eventually("the arrangement channels inside the component", || {
        let m = f.call("chan.read", json!({"path": "/arrangement/table_mix"}));
        m["channels"].as_array().is_some_and(|c| c.iter().any(|c| c["name"] == "galaxy"))
            && (0.0..=1.0).contains(&channel(&m, "galaxy"))
    });

    // A rerun with the same arguments, and one with `under` alone: nothing new, nothing moved.
    for extra in [moved, json!({"under": "/arrangement"})] {
        let r = f.call("beats.arrange", args(extra));
        assert_eq!(r["created"], json!([]), "{r}");
        assert!(r.get("moved").is_none(), "{r}");
        assert_eq!(text_of("/arrangement/table"), table);
    }
    // The reruns changed nothing, so one undo takes back the move.
    f.call("history.undo", json!({}));
    assert_eq!(text_of("/arrangement"), table);
    f.call("node.info", json!({"path": "/cues"}));

    // A component of that name beside nodes outside it is a clear error.
    f.call("node.create", json!({"path": "/show", "kind": "comp.base"}));
    let e = f
        .fail("beats.arrange", args(json!({"table": "/arrangement", "sequence": "/cues", "under": "/show"})));
    assert!(e.contains("exists already") && e.contains("outside"), "{e}");

    // A new project: under alone makes the component and everything in it.
    let r = f.call("beats.arrange", args(json!({"under": "/fresh"})));
    assert_eq!(r["table"], "/fresh/table", "{r}");
    assert_eq!(r["created"].as_array().map(Vec::len), Some(13), "{r}");
    assert_eq!(text_of("/fresh/table"), table);
    // One undo takes the component with it.
    f.call("history.undo", json!({}));
    assert!(f.fail("node.info", json!({"path": "/fresh"})).contains("no node"));
}

/// The traps' corridor is computed twice, by the traps and by the glider that threads it: both
/// shaders hold the same code between the markers, so the glider flies where the beams leave room.
#[test]
fn the_traps_and_the_glider_share_one_corridor() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    let block = |file: &str| {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let start = text.find("// corridor begin").unwrap();
        let end = text.find("// corridor end").unwrap();
        // The first line names the other file.
        let body = &text[start..end];
        body.split_once('\n').unwrap().1.to_string()
    };
    let traps = block("mid_traps/traps.wgsl");
    assert!(traps.contains("fn corridor("), "{traps}");
    assert_eq!(traps, block("mid_glider/steer.wgsl"));
}
