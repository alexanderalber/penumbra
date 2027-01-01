//! A tracker on a surface the project itself projects on, in a simulated loop: moving content, the
//! wall with a note on it, a camera that sees the wall late, from the side and with grain, the
//! library's `camera_to_surface`, `tex.blob_track` in `mode` capture, and its channel `light` back
//! to the content. All of it nodes on the software adapter, frame by frame.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use super::{Fixture, warp};

/// The surface's picture, and its aspect.
const W: f64 = 320.0;
const H: f64 = 180.0;
/// Frames from the content's change to the camera's picture of it: 133 ms at 60 frames a second,
/// a little over what was measured on a projector and a camera.
const LAG: usize = 8;
/// Where the camera sees the surface's corners (top left, top right, bottom right, bottom left).
const SEEN: [[f64; 2]; 4] = [[0.18, 0.12], [0.86, 0.05], [0.93, 0.9], [0.1, 0.8]];
const CORNERS: [&str; 4] = ["corner_tl", "corner_tr", "corner_br", "corner_bl"];

/// What the wall sends back of the light, and the camera's grain.
const WALL: &str = "// in0: the light, in1: the wall's paint and what is on it\n\
    @fragment fn main(v: PnVertex) -> @location(0) vec4f {\n\
        let light = textureSampleLevel(in0, pn_clamp, v.uv, 0.0).rgb + vec3f(0.02);\n\
        return vec4f(light * textureSampleLevel(in1, pn_clamp, v.uv, 0.0).rgb, 1.0);\n\
    }\n";
const GRAIN: &str = "// in0: what the lens sees\n\
    @fragment fn main(v: PnVertex) -> @location(0) vec4f {\n\
        let p = v.pos.xy + vec2f(fract(pn_time.seconds * 7.31) * 513.0, fract(pn_time.seconds * 3.17) * 911.0);\n\
        let g = fract(sin(dot(p, vec2f(12.9898, 78.233))) * 43758.5453) - 0.5;\n\
        return vec4f(max(textureSampleLevel(in0, pn_clamp, v.uv, 0.0).rgb + vec3f(0.05 * g), vec3f(0.0)), 1.0);\n\
    }\n";

struct Loop {
    f: Fixture,
}

/// A note: its centre and sides as shares of the surface's picture, its angle.
#[derive(Clone, Copy)]
struct Note {
    at: [f64; 2],
    size: [f64; 2],
    angle: f64,
}

const GONE: Note = Note { at: [-9.0, -9.0], size: [0.1, 0.1], angle: 0.0 };

impl Loop {
    /// The loop with the tracker in `mode`, run until its first result. `None` without the software
    /// adapter.
    fn new(name: &str, mode: &str) -> Option<Loop> {
        let f = Fixture::new(name);
        f.engine.set_shipped_library(Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library")));
        f.engine.attach_gpu(warp()?).unwrap();
        std::fs::create_dir_all(f._dir.path()).unwrap();
        for (file, code) in [("wall.wgsl", WALL), ("grain.wgsl", GRAIN)] {
            std::fs::write(f._dir.join(file), code).unwrap();
        }
        f.call("cook.stepping", json!({"on": true}));
        let l = Loop { f };
        // Content: hard bright and dark clouds that move.
        l.create(
            "/clouds",
            "tex.noise",
            json!({"width": W, "height": H, "frequency": 4.0, "speed": 1.5, "amplitude": 2.0}),
        );
        l.create("/even", "tex.constant", json!({"width": W, "height": H, "color": [0.7, 0.7, 0.7, 1.0]}));
        l.create("/content", "tex.switch", json!({}));
        l.wire("/clouds", "out", "/content", "in0");
        l.wire("/even", "out", "/content", "in1");
        // The wall, unevenly painted, with a note.
        l.create("/note", "tex.primitive", json!({"width": W, "height": H, "fill": [0.8, 0.12, 0.05, 1.0], "background": [0.75, 0.75, 0.7, 1.0]}));
        l.put(GONE);
        l.create("/wall", "tex.shader", json!({"file": "wall.wgsl"}));
        l.wire("/content", "out", "/wall", "in0");
        l.wire("/note", "out", "/wall", "in1");
        // The camera: late, from the side, with grain.
        l.create("/late", "tex.cache", json!({"length": LAG + 1, "index": LAG}));
        l.wire("/wall", "out", "/late", "in");
        l.create("/lens", "tex.mapper", json!({"width": 640, "height": 360, "fit": "stretch"}));
        l.wire("/late", "out", "/lens", "in");
        let upright = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        for ((name, seen), own) in CORNERS.iter().zip(SEEN).zip(upright) {
            l.set("/lens", json!({*name: [seen[0] - own[0], seen[1] - own[1]]}));
        }
        l.create("/camera", "tex.shader", json!({"file": "grain.wgsl"}));
        l.wire("/lens", "out", "/camera", "in0");
        // Back into the surface's coordinates, and the tracker.
        l.f.call("comp.load", json!({"file": "camera_to_surface", "path": "/flat"}));
        l.set("/flat", json!({"width": W, "height": H}));
        for (name, seen) in CORNERS.iter().zip(SEEN) {
            l.set("/flat", json!({*name: seen}));
        }
        l.wire("/camera", "out", "/flat", "camera");
        l.create("/tracker", "tex.blob_track", json!({"mode": mode, "adapt": 0.0, "wait": 0.2}));
        l.wire("/flat", "out", "/tracker", "in");
        // The even light on request. A camera breaks the loop in the room, a frame's delay here.
        l.create("/light", "chan.feedback", json!({}));
        l.wire("/tracker", "chans", "/light", "previous");
        l.f.call("node.bind", json!({"param": "/content.index", "from": "/light", "channel": "light"}));
        l.f.call("node.watch", json!({"path": "/tracker"}));
        let started = Instant::now();
        // Shaders compile in the background; then the cache fills.
        let shaders = ["/wall", "/camera", "/flat/flat"];
        let mut quiet = 0;
        while quiet < LAG + 4 {
            assert!(started.elapsed() < Duration::from_secs(120), "the loop does not start");
            l.step(1);
            let info = |p: &str| l.f.call("node.info", json!({"path": p}))["status"].clone();
            let ready = shaders.iter().chain(&["/tracker"]).all(|s| {
                let s = info(s);
                assert!(s["error"].is_null(), "{s}");
                s["has_output"] == true && s["job"]["state"] != "running" && s["job"]["state"] != "queued"
            });
            quiet = if ready { quiet + 1 } else { 0 };
            if !ready {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Some(l)
    }

    fn create(&self, path: &str, kind: &str, params: Json) {
        self.f.call("node.create", json!({"path": path, "kind": kind, "params": params}));
    }

    fn wire(&self, from: &str, output: &str, to: &str, input: &str) {
        self.f.call("node.connect", json!({"from": from, "output": output, "to": to, "input": input}));
    }

    fn set(&self, path: &str, params: Json) {
        self.f.call("node.set", json!({"path": path, "params": params}));
    }

    fn step(&self, frames: u32) {
        self.f.call("cook.step", json!({"frames": frames}));
    }

    fn put(&self, n: Note) {
        // The primitive counts its sides in heights of the picture.
        let size = [n.size[0] * W / H, n.size[1]];
        self.set("/note", json!({"center": n.at, "size": size, "rotate": n.angle}));
    }

    /// The blobs as rows of name and value.
    fn blobs(&self) -> Vec<serde_json::Map<String, Json>> {
        let t = self.f.call("table.read", json!({"path": "/tracker", "output": "blobs"}));
        let rows = t["rows"].as_array().unwrap();
        let names: Vec<&str> = rows[0].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect();
        rows[1..]
            .iter()
            .map(|r| {
                let cells = r.as_array().unwrap().iter();
                names
                    .iter()
                    .zip(cells)
                    .map(|(n, c)| (n.to_string(), json!(c.as_str().unwrap().parse::<f64>().unwrap())))
                    .collect()
            })
            .collect()
    }

    /// Steps until the capture going on is over; the frames its light was on.
    fn finish(&self) -> usize {
        let light = || {
            let info = self.f.call("chan.read", json!({"path": "/tracker", "output": "chans"}));
            channel(&info, "light")
        };
        let mut lit = 0;
        for _ in 0..240 {
            self.step(1);
            if light() > 0.5 {
                lit += 1;
            } else if lit > 0 {
                // The picture is read back within the frame here; one more to be sure.
                self.step(1);
                return lit;
            }
        }
        panic!("the light went on for {lit} frames and never off");
    }

    fn capture(&self) -> usize {
        self.f.call("blob_track.capture", json!({"path": "/tracker"}));
        self.finish()
    }

    /// The one blob there is, checked against `n`: a hundredth of the picture and 3 degrees.
    fn is_note(&self, n: Note) -> f64 {
        let blobs = self.blobs();
        assert_eq!(blobs.len(), 1, "{blobs:?}");
        let b = |k: &str| blobs[0][k].as_f64().unwrap();
        assert!((b("x") - n.at[0]).abs() < 0.01 && (b("y") - n.at[1]).abs() < 0.01, "{blobs:?}");
        let off = [b("rect_width") - n.size[0], b("rect_height") - n.size[1]];
        assert!(off.iter().all(|v| v.abs() < 0.015), "{off:?} {blobs:?}");
        assert!((b("angle") - n.angle).abs() < 3.0, "{blobs:?}");
        b("id")
    }
}

/// The value of channel `name` in the reply of `chan.read`.
fn channel(reply: &Json, name: &str) -> f64 {
    let all = reply["channels"].as_array().unwrap();
    let c = all.iter().find(|c| c["name"] == name).unwrap_or_else(|| panic!("no {name}: {reply}"));
    c["value"].as_f64().or_else(|| c["samples"][0].as_f64()).unwrap()
}

#[test]
fn a_note_on_the_projected_wall_is_found_under_the_even_light_and_the_content_is_not() {
    let Some(l) = Loop::new("tracking_loop", "live") else { return };
    // The control: a tracker that looks all the time takes the content for blobs. When depends on the
    // clouds, so on how many frames the start took. Counted in frames: on a busy machine the software
    // GPU may take seconds for a few of them.
    let fooled = (0..100).any(|_| {
        l.step(6);
        !l.blobs().is_empty()
    });
    assert!(fooled, "the simulated content fools a live tracker");

    l.set("/tracker", json!({"mode": "capture"}));
    l.step(1);
    assert!(l.blobs().is_empty(), "nothing captured yet");
    l.f.call("blob_track.learn", json!({"path": "/tracker"}));
    let lit = l.finish();
    // The light stays on for `wait` (12 frames) and two of the camera's pictures.
    assert!((12..=15).contains(&lit), "{lit}");
    // Content alone: no blob in a second of it, and none in a look at the empty wall.
    for _ in 0..12 {
        l.step(5);
        assert!(l.blobs().is_empty());
    }
    l.capture();
    assert!(l.blobs().is_empty(), "{:?}", l.blobs());

    // A note is found by the next capture, not before, in the surface's coordinates.
    let note = Note { at: [0.3, 0.62], size: [0.16, 0.12], angle: 25.0 };
    l.put(note);
    l.step(30);
    assert!(l.blobs().is_empty(), "held between captures");
    l.capture();
    let id = l.is_note(note);

    // It stays as captured while the content moves and the note goes.
    let held = l.blobs();
    l.put(GONE);
    for _ in 0..12 {
        l.step(5);
        assert_eq!(l.blobs(), held);
    }
    // The captured picture is looked at again when a param changes.
    l.set("/tracker", json!({"threshold": 1.0}));
    l.step(2);
    assert!(l.blobs().is_empty());
    l.set("/tracker", json!({"threshold": 0.1}));
    l.step(2);
    assert_eq!(l.is_note(note), id);
    // Another analysis size keeps the background that was learned.
    let moved = Note { at: [0.34, 0.6], angle: 60.0, ..note };
    l.put(moved);
    l.set("/tracker", json!({"size": 260}));
    l.capture();
    assert_eq!(l.is_note(moved), id, "the same note, moved a little and turned");
    // Put away: the next capture says so.
    l.put(GONE);
    l.capture();
    assert!(l.blobs().is_empty());
    let info = l.f.call("node.info", json!({"path": "/tracker"}));
    assert!(info["status"]["warning"].is_null(), "{info}");
}

#[test]
fn captures_start_by_a_channel_and_by_the_clock_and_wait_for_the_light() {
    let Some(l) = Loop::new("tracking_triggers", "capture") else { return };
    l.f.call("blob_track.learn", json!({"path": "/tracker"}));
    l.finish();
    let note = Note { at: [0.6, 0.4], size: [0.12, 0.2], angle: -15.0 };
    l.put(note);
    // A channel that rises, once however long it stays up.
    l.create("/go", "chan.constant", json!({"value0": 0.0}));
    l.f.call("node.bind", json!({"param": "/tracker.trigger", "from": "/go"}));
    l.step(3);
    l.set("/go", json!({"value0": 1.0}));
    l.finish();
    l.is_note(note);
    let first = l.blobs();
    l.put(Note { at: [0.5, 0.5], ..note });
    l.step(60);
    assert_eq!(l.blobs(), first, "the trigger only counts when it rises");

    // By the clock.
    let note = Note { at: [0.45, 0.5], ..note };
    l.put(note);
    l.set("/tracker", json!({"every": 1.0}));
    l.finish();
    l.is_note(note);
    l.put(GONE);
    l.finish();
    assert!(l.blobs().is_empty());
    l.set("/tracker", json!({"every": 0.0}));
    l.step(30);

    // A `wait` shorter than the camera's lag looks at the content: the param matters.
    l.set("/tracker", json!({"wait": 0.0}));
    // How often depends on the clouds at that moment, so on how many frames the start took.
    let fooled = (0..40).any(|_| {
        l.step(20);
        l.capture();
        !l.blobs().is_empty()
    });
    assert!(fooled, "a picture from before the light was on shows the content");
    // `blob_track.capture` says what is wrong with a tracker that looks all the time.
    l.set("/tracker", json!({"mode": "live"}));
    assert!(l.f.fail("blob_track.capture", json!({"path": "/tracker"})).contains("capture"));
}
